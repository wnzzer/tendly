//! Evidence about the connection a saved endpoint actually uses. A catalog
//! request is an independent check from a model turn, even on the same gateway.
use crate::AppState;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tendly_domain::EndpointProfile;
use uuid::Uuid;

const FAILURE_WINDOW: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Key {
    id: Uuid,
    connection: [u8; 32],
}

impl Key {
    pub(crate) fn new(state: &AppState, profile: &EndpointProfile) -> Self {
        let secret = profile.secret_ref.as_deref().and_then(|reference| {
            crate::secrets::resolve_reference(&state.state_dir, reference).ok()
        });
        Self::with_secret(profile, secret.as_deref())
    }

    pub(crate) fn with_secret(profile: &EndpointProfile, secret: Option<&str>) -> Self {
        Self {
            id: profile.id,
            connection: Sha256::digest(
                json!([
                    profile.provider,
                    profile.endpoint_url,
                    profile.proxy_url,
                    profile.secret_ref,
                    secret,
                    profile.key_header,
                    profile.api,
                    profile.native_config,
                    profile.environment,
                ])
                .to_string(),
            )
            .into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnFailure {
    Account,
    Model,
}

pub(crate) fn auth_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "authentication_error",
        "permission_error",
        "invalid_api_key",
        "invalid api key",
        "invalid x-api-key",
        "missing api key",
        "api key is invalid",
        "invalid access token",
        "invalid bearer token",
        "expired token",
        "token has expired",
        "invalid credentials",
        "authentication failed",
        "failed to authenticate",
        "authentication required",
        "not authenticated",
        "unauthorized",
        "disabled organization",
        "organization has been disabled",
        "organization is disabled",
        "account has been disabled",
        "account is disabled",
    ]
    .iter()
    .any(|phrase| message.contains(phrase))
}

pub(crate) fn turn_failure(message: &str) -> Option<TurnFailure> {
    let lower = message.to_ascii_lowercase();
    // Reserve authentication status for a provider diagnostic, not an
    // arbitrary mention of a number in a tool or client error.
    let http_status = |code: &str| {
        lower.starts_with(&format!("{code}:"))
            || lower.contains(&format!("http {code}"))
            || lower.contains(&format!("api error: {code}"))
            || lower.contains(&format!("status code: {code}"))
    };
    if [
        "model_not_found",
        "unknown provider for model",
        "no provider for model",
        "no available channel",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
        || (http_status("400") && lower.contains("select channel:") && lower.contains("model"))
    {
        Some(TurnFailure::Model)
    } else if http_status("401") || http_status("403") || auth_error(message) {
        Some(TurnFailure::Account)
    } else {
        None
    }
}

#[derive(Default, Clone)]
pub(crate) struct Health(Arc<Mutex<HashMap<Key, Evidence>>>);

#[derive(Default)]
struct Evidence {
    retried_at: Option<Instant>,
    catalog: Option<(Instant, bool)>,
    account_rejected: bool,
    models_rejected: HashSet<Option<String>>,
    preceding_failure: Option<(TurnFailure, Option<String>, Instant)>,
}

impl Health {
    pub(crate) fn catalog(&self, key: Key, started: Instant, rejected: bool) {
        let mut entries = self.0.lock().expect("endpoint health");
        let entry = entries.entry(key).or_default();
        if entry
            .catalog
            .is_none_or(|(previous, _)| started >= previous)
        {
            entry.catalog = Some((started, rejected));
        }
    }

    pub(crate) fn turn(
        &self,
        key: Key,
        model: Option<&str>,
        started: Instant,
        completed: bool,
        failure: Option<TurnFailure>,
    ) {
        let mut entries = self.0.lock().expect("endpoint health");
        let entry = entries.entry(key).or_default();
        if entry.retried_at.is_some_and(|retry| started < retry) {
            return;
        }
        let now = Instant::now();
        let model = model.map(str::to_owned);
        let preceding = entry.preceding_failure.take();
        if completed {
            entry.account_rejected = false;
            entry.models_rejected.remove(&model);
        } else if let Some(failure) = failure {
            let model = (failure == TurnFailure::Model).then_some(model).flatten();
            if preceding.is_some_and(|(kind, previous_model, at)| {
                kind == failure
                    && previous_model == model
                    && now.duration_since(at) <= FAILURE_WINDOW
            }) {
                match failure {
                    TurnFailure::Account => entry.account_rejected = true,
                    TurnFailure::Model => {
                        entry.models_rejected.insert(model.clone());
                    }
                }
            }
            entry.preceding_failure = Some((failure, model, now));
        }
    }

    pub(crate) fn reason(
        &self,
        key: Key,
        model: Option<&str>,
    ) -> Option<crate::endpoint_usability::Reason> {
        use crate::endpoint_usability::Reason;
        let entries = self.0.lock().expect("endpoint health");
        let entry = entries.get(&key)?;
        if entry.catalog.is_some_and(|(_, rejected)| rejected) {
            Some(Reason::CatalogAuthRejected)
        } else if entry.account_rejected {
            Some(Reason::TurnAuthRejected)
        } else if entry.models_rejected.contains(&model.map(str::to_owned)) {
            Some(Reason::ModelUnavailable)
        } else {
            None
        }
    }

    pub(crate) fn retry_turns(&self, key: Key) {
        let mut entries = self.0.lock().expect("endpoint health");
        let entry = entries.entry(key).or_default();
        entry.retried_at = Some(Instant::now());
        entry.account_rejected = false;
        entry.models_rejected.clear();
        entry.preceding_failure = None;
    }

    pub(crate) fn has_rejection(&self, key: Key) -> bool {
        self.0
            .lock()
            .expect("endpoint health")
            .get(&key)
            .is_some_and(|entry| {
                entry.catalog.is_some_and(|(_, rejected)| rejected)
                    || entry.account_rejected
                    || !entry.models_rejected.is_empty()
            })
    }
}
