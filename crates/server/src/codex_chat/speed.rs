//! The session's next choice and what was actually sent on the last turn.
//! Codex does not report the billed tier in TurnStartResponse.
use super::*;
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
    pub sent_fast: Option<bool>,
    pub failed: bool,
}

impl Codex {
    pub(super) fn update_speed_support(&self) {
        let model = self.selected_model();
        let supported = self.per_turn_speed
            && self
                .models
                .iter()
                .flatten()
                .any(|row| row["id"].as_str() == model.as_deref() && row["codex_fast"] == true);
        self.speed.lock().expect("Codex speed").supported = Some(supported);
    }

    pub(super) fn turn_speed(&mut self, turn: usize, params: &mut Map<String, Value>) {
        let requested = self.core.turns[turn].extra.fast;
        let mut speed = self.speed.lock().expect("Codex speed");
        let fast = requested && speed.supported == Some(true);
        speed.sent_fast = Some(fast);
        speed.failed = false;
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
            self.core.error(
                "Fast is unavailable for this Codex client or model. This turn uses Standard.",
            );
        }
    }

    pub(super) fn failed_speed(&mut self) {
        let mut speed = self.speed.lock().expect("Codex speed");
        if speed.sent_fast == Some(true) && !speed.failed {
            speed.failed = true;
            self.core.error(
                "The Codex Fast request failed. Check access or choose Standard before retrying.",
            );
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
