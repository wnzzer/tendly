//! The session's next choice and what was actually sent on the last turn.
//! Codex does not report the billed tier in TurnStartResponse.
use super::*;
use crate::ticket_models::{EndpointFast, FastTier};
use std::sync::{Arc, Mutex};

pub(crate) type SharedSpeed = Arc<Mutex<Speed>>;

#[derive(Default, Clone, serde::Serialize)]
pub(crate) struct Speed {
    pub fast: bool,
    /// Snapshotted under the operations lock, before the message enters the
    /// adapter queue. An edit after submission belongs to the next turn.
    #[serde(skip)]
    pub queued: Option<bool>,
    pub supported: Option<bool>,
    /// Fast may be asked for, though the endpoint does not say it has it.
    pub unstated: bool,
    /// Codex drops Fast from the requests of a model it does not know.
    pub unknown_model: bool,
    pub sent_fast: Option<bool>,
    pub failed: bool,
    /// What a session's own API endpoint says; none for an account's session,
    /// where the client's list is the endpoint's.
    #[serde(skip)]
    pub endpoint: Option<EndpointFast>,
    /// That was asked of it in this run, and not only remembered.
    #[serde(skip)]
    pub endpoint_asked: bool,
    #[serde(skip)]
    pub client: Option<Client>,
}

/// What the running client makes of its current model.
#[derive(Default, Clone)]
pub(crate) struct Client {
    model: Option<String>,
    /// Its list names this very model, with Fast.
    offers: bool,
    /// Its requests for this model would carry the tier.
    sends: bool,
    unknown: bool,
}

impl Speed {
    pub(crate) fn set_endpoint(&mut self, endpoint: EndpointFast) {
        self.endpoint = Some(endpoint);
        self.settle();
    }

    /// Both have a say: the client whether the tier is sent at all, and the
    /// endpoint whether it has ruled it out.
    fn settle(&mut self) {
        let Some(client) = &self.client else { return };
        let tier = self
            .endpoint
            .as_ref()
            .map(|endpoint| endpoint.of(client.model.as_deref()));
        let supported = match tier {
            None => client.offers,
            Some(tier) => client.sends && tier != FastTier::No,
        };
        self.supported = Some(supported);
        self.unstated = supported && tier == Some(FastTier::Unstated);
        self.unknown_model = client.unknown && tier.is_some_and(|tier| tier != FastTier::No);
    }
}

/// The row Codex takes a model's metadata from: the longest listed name it
/// starts with, else the same without one leading `namespace/`. A model that
/// matches none is run, but a tier asked for it is silently left out of the
/// request (seen in 0.179, `find_model_from_candidates`).
fn known_as<'a>(models: &'a [Value], model: &str) -> Option<&'a Value> {
    let longest = |model: &str| {
        models
            .iter()
            .filter_map(|row| Some((row["id"].as_str()?, row)))
            .filter(|(id, _)| model.starts_with(id))
            .max_by_key(|(id, _)| id.len())
            .map(|(_, row)| row)
    };
    longest(model).or_else(|| {
        let (namespace, name) = model.split_once('/')?;
        let plain = !namespace.is_empty()
            && namespace
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        (plain && !name.contains('/')).then(|| longest(name))?
    })
}

impl Codex {
    pub(super) fn update_speed_support(&self) {
        let model = self.selected_model();
        let models = self.models.as_deref().unwrap_or_default();
        let known = model.as_deref().and_then(|model| known_as(models, model));
        let fast = |row: &Value| self.per_turn_speed && row["codex_fast"] == true;
        let mut speed = self.speed.lock().expect("Codex speed");
        speed.client = Some(Client {
            offers: known.is_some_and(|row| row["id"].as_str() == model.as_deref() && fast(row)),
            sends: known.is_some_and(fast),
            unknown: self.per_turn_speed
                && !models.is_empty()
                && model.is_some()
                && known.is_none(),
            model,
        });
        speed.settle();
    }

    pub(super) fn turn_speed(&mut self, turn: usize, params: &mut Map<String, Value>) {
        let requested = self.core.turns[turn].extra.fast;
        let mut speed = self.speed.lock().expect("Codex speed");
        let fast = requested && speed.supported == Some(true);
        speed.sent_fast = Some(fast);
        speed.failed = false;
        let unknown_model = speed.unknown_model;
        drop(speed);
        if self.per_turn_speed {
            params.insert(
                "serviceTierForTurn".into(),
                json!(if fast { "priority" } else { "default" }),
            );
        } else {
            // Older clients may silently ignore unknown fields. Clear any
            // inherited tier with the original thread override instead.
            params.insert("serviceTier".into(), Value::Null);
        }
        if requested && !fast {
            self.core.error(if unknown_model {
                "Codex does not know this model and leaves Fast out of its requests. This turn uses Standard."
            } else {
                "Fast is unavailable for this Codex client or model. This turn uses Standard."
            });
        }
    }

    /// `said` is the client's account of the failure, looked at and not shown:
    /// it may quote the endpoint.
    pub(super) fn failed_speed(&mut self, said: &str) {
        let said = said.to_ascii_lowercase();
        let refused = said.contains("service_tier") || said.contains("service tier");
        let mut speed = self.speed.lock().expect("Codex speed");
        if speed.sent_fast == Some(true) && !speed.failed {
            speed.failed = true;
            self.core.error(if refused {
                "The endpoint refused Fast. Choose Standard, then send the message again."
            } else {
                "The Codex Fast request failed. Check access or choose Standard before retrying."
            });
        }
    }
}

// 0.167 is the verified app-server protocol. A model catalog alone cannot
// prove that an older binary understands the per-turn field.
pub(super) fn per_turn_speed(result: &Value) -> bool {
    let Some(version) = result["userAgent"]
        .as_str()
        .and_then(|agent| agent.split_whitespace().next())
        .and_then(|client| client.rsplit_once('/').map(|(_, version)| version))
    else {
        return false;
    };
    let mut numbers = version.split('.').map(|n| n.parse::<u32>());
    matches!((numbers.next(), numbers.next()), (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= (0,167))
}
