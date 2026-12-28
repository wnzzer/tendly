//! The session's next choice and what was actually sent on the last turn.
//! Codex does not report the billed tier in TurnStartResponse.
use super::*;
use crate::ticket_models::{EndpointFast, FastTier};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(crate) type SharedSpeed = Arc<Mutex<Speed>>;

/// Reads the endpoint's model list, for a Fast turn that has none to go by.
pub(crate) type Ask = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// How long a Fast turn waits for that list before it runs as Standard.
const ASK_LIMIT: Duration = Duration::from_secs(15);

#[derive(Default, Clone, serde::Serialize)]
pub(crate) struct Speed {
    pub fast: bool,
    /// Snapshotted under the operations lock, before the message enters the
    /// adapter queue. An edit after submission belongs to the next turn.
    #[serde(skip)]
    pub queued: Option<bool>,
    /// Whether the next turn would carry Fast; none until the client answers.
    pub supported: Option<bool>,
    /// Fast may be asked for, though the endpoint does not say it has it.
    pub unstated: bool,
    /// Codex drops Fast from the requests of a model it does not know.
    pub unknown_model: bool,
    /// The endpoint's model list could not be read.
    pub unread: bool,
    pub sent_fast: Option<bool>,
    pub failed: bool,
    /// The list of a session's own API endpoint; none for an account's
    /// session, where the client's list is the endpoint's.
    #[serde(skip)]
    pub endpoint: Option<EndpointFast>,
    /// When that was last asked for in this run without an answer.
    #[serde(skip)]
    pub asked_at: Option<Instant>,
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
    /// It takes a tier per turn, and has said which models it knows.
    listed: bool,
    unknown: bool,
}

/// Why a turn Fast was chosen for ran as Standard, as its event records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unsent {
    UnknownModel,
    ClientModel,
    EndpointNoFast,
    Unread,
    Client,
}

impl Unsent {
    pub(crate) fn why(self) -> &'static str {
        match self {
            Self::UnknownModel => "Codex does not know this model, so Fast was not sent.",
            Self::ClientModel => "Codex has no Fast for this model, so Fast was not sent.",
            Self::EndpointNoFast => {
                "The endpoint does not offer Fast for this model, so Fast was not sent."
            }
            Self::Unread => "The endpoint's model list could not be read, so Fast was not sent.",
            Self::Client => "Fast is unavailable for this Codex client or model.",
        }
    }
}

impl Speed {
    pub(crate) fn set_endpoint(&mut self, endpoint: EndpointFast) {
        self.endpoint = Some(endpoint);
        self.settle();
    }

    /// The one decision whether Fast goes out, made of what is known now: the
    /// client says whether the tier is sent at all, the endpoint's list as it
    /// was last read whether the endpoint is without it. None until the
    /// client has answered.
    pub(crate) fn settle(&mut self) -> Option<Result<(), Unsent>> {
        let client = self.client.as_ref()?;
        let tier = self
            .endpoint
            .as_ref()
            .map(|endpoint| endpoint.of(client.model.as_deref()));
        let verdict = match tier {
            None if client.offers => Ok(()),
            None => Err(Unsent::Client),
            Some(FastTier::No) => Err(Unsent::EndpointNoFast),
            Some(_) if client.unknown => Err(Unsent::UnknownModel),
            Some(_) if !client.listed => Err(Unsent::Client),
            Some(_) if !client.sends => Err(Unsent::ClientModel),
            Some(tier) if tier.allowed() => Ok(()),
            Some(_) => Err(Unsent::Unread),
        };
        self.supported = Some(verdict.is_ok());
        self.unstated = verdict.is_ok() && tier == Some(FastTier::Unstated);
        self.unknown_model = verdict == Err(Unsent::UnknownModel);
        self.unread = verdict == Err(Unsent::Unread);
        Some(verdict)
    }
}

impl Codex {
    pub(super) fn update_speed_support(&self) {
        let model = self.selected_model();
        let models = self.models.as_deref().unwrap_or_default();
        let known = model.as_deref().and_then(|model| {
            crate::model_catalog::known_to_codex(models, |row| row["id"].as_str(), model)
        });
        let fast = |row: &Value| self.per_turn_speed && row["codex_fast"] == true;
        let mut speed = self.speed.lock().expect("Codex speed");
        speed.client = Some(Client {
            offers: known.is_some_and(|row| row["id"].as_str() == model.as_deref() && fast(row)),
            sends: known.is_some_and(fast),
            listed: self.per_turn_speed && !models.is_empty(),
            unknown: self.per_turn_speed
                && !models.is_empty()
                && model.is_some()
                && known.is_none(),
            model,
        });
        speed.settle();
    }

    /// Whether this turn has to wait for the endpoint's list: it asked for
    /// Fast, and nothing but the list is missing. Read once a turn, outside
    /// any lock; the turn goes on when it is there or the wait is over.
    pub(super) fn waits_for_endpoint(&mut self, turn: usize) -> bool {
        if !self.core.turns[turn].extra.fast {
            return false;
        }
        let verdict = self.speed.lock().expect("Codex speed").settle();
        if verdict != Some(Err(Unsent::Unread)) {
            return false;
        }
        if let Some((asked, waiting)) = self.asking
            && asked == turn
        {
            return waiting;
        }
        let Some(ask) = self.ask.clone() else {
            return false;
        };
        self.asking = Some((turn, true));
        let inputs = self.core.inputs.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(ASK_LIMIT, ask()).await;
            let _ = inputs.send(crate::native_chat::Input::Speed(turn));
        });
        true
    }

    pub(super) fn endpoint_answered(&mut self, turn: usize) {
        if self.asking == Some((turn, true)) {
            self.asking = Some((turn, false));
            if let Some((turn, content)) = self.awaiting_models.take() {
                self.start_turn(turn, content);
            }
        }
    }

    pub(super) fn turn_speed(&mut self, turn: usize, params: &mut Map<String, Value>) {
        let requested = self.core.turns[turn].extra.fast;
        let mut speed = self.speed.lock().expect("Codex speed");
        let verdict = speed.settle().unwrap_or(Err(Unsent::Client));
        let fast = requested && verdict.is_ok();
        speed.sent_fast = Some(fast);
        speed.failed = false;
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
        if requested && let Err(reason) = verdict {
            // The reason outlives this client with the event it is in.
            let mut record = json!({"sent": "standard", "reason": reason});
            if let Some(model) = self.selected_model().filter(|model| model.len() <= 200) {
                record["model"] = json!(model);
            }
            if let Some(version) = &self.version {
                record["client"] = json!(version);
            }
            self.core.emit(json!({
                "type": "error",
                "message": format!("{} This turn uses Standard.", reason.why()),
                "codex_speed": record,
            }));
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

/// The version a client names itself by, as in `tendly/0.179.0 (Mac OS …)`.
pub(super) fn client_version(result: &Value) -> Option<&str> {
    result["userAgent"]
        .as_str()
        .and_then(|agent| agent.split_whitespace().next())
        .and_then(|client| client.rsplit_once('/').map(|(_, version)| version))
        .filter(|version| version.len() <= 64)
}

// 0.167 is the verified app-server protocol. A model catalog alone cannot
// prove that an older binary understands the per-turn field.
pub(super) fn per_turn_speed(result: &Value) -> bool {
    let Some(version) = client_version(result) else {
        return false;
    };
    let mut numbers = version.split('.').map(|n| n.parse::<u32>());
    matches!((numbers.next(), numbers.next()), (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= (0,167))
}
