//! Model and reasoning choices shared by dispatch, the person, and the brain.
use crate::{ApiError, AppState, model_catalog, providers};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tendly_domain::{EndpointProfile, ProviderKind};

#[derive(Serialize)]
pub(crate) struct Choice {
    id: String,
    name: String,
    codex_fast: bool,
    /// The endpoint says nothing of Fast for this model (model_catalog.rs).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_fast_unstated: bool,
    efforts: Vec<String>,
}

/// What an endpoint says of Fast for one model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FastTier {
    Offered,
    /// It says nothing: the person may ask, and the endpoint decides.
    Unstated,
    No,
}

/// What a Codex API endpoint says of Fast for each of its models, by the name
/// the client runs them under.
#[derive(Clone, Debug)]
pub(crate) struct EndpointFast {
    models: std::collections::HashMap<String, FastTier>,
    others: FastTier,
}

impl EndpointFast {
    #[cfg(test)]
    pub(crate) fn fixture(models: &[(&str, FastTier)], others: FastTier) -> Self {
        let models = models.iter().map(|(id, tier)| ((*id).into(), *tier));
        Self {
            models: models.collect(),
            others,
        }
    }

    pub(crate) fn of(&self, model: Option<&str>) -> FastTier {
        model
            .and_then(|model| self.models.get(model))
            .copied()
            .unwrap_or(self.others)
    }
}

#[derive(Serialize)]
pub(crate) struct Options {
    models: Vec<Choice>,
    default_model: Option<String>,
    efforts: Vec<String>,
    fetched_at: Option<DateTime<Utc>>,
    catalog_error: Option<String>,
    /// The same for a model the list does not name, the default included.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_fast_unstated: bool,
}

impl Options {
    pub(crate) fn available_efforts(&self) -> Vec<&'static str> {
        providers::EFFORT_LEVELS
            .into_iter()
            .filter(|level| {
                self.efforts_for(None).iter().any(|effort| effort == level)
                    || self
                        .models
                        .iter()
                        .any(|model| model.efforts.iter().any(|effort| effort == level))
            })
            .collect()
    }

    pub(crate) fn fast(&self, model: Option<&str>) -> FastTier {
        let tier = |offered, unstated| match (offered, unstated) {
            (true, _) => FastTier::Offered,
            (_, true) => FastTier::Unstated,
            _ => FastTier::No,
        };
        model
            .or(self.default_model.as_deref())
            .and_then(|id| self.models.iter().find(|choice| choice.id == id))
            .map_or_else(
                || tier(false, self.codex_fast_unstated),
                |choice| tier(choice.codex_fast, choice.codex_fast_unstated),
            )
    }

    /// For a running client, which goes by the names the aliases stand for.
    pub(crate) fn endpoint_fast(&self, profile: &EndpointProfile) -> EndpointFast {
        EndpointFast {
            models: self
                .models
                .iter()
                .map(|choice| {
                    let runs = profile.model_aliases.get(&choice.id).unwrap_or(&choice.id);
                    (runs.clone(), self.fast(Some(&choice.id)))
                })
                .collect(),
            others: self.fast(Some("")),
        }
    }

    fn efforts_for(&self, model: Option<&str>) -> &[String] {
        model
            .or(self.default_model.as_deref())
            .and_then(|model| self.models.iter().find(|choice| choice.id == model))
            .map_or(&self.efforts, |choice| &choice.efforts)
    }
}

pub(crate) async fn options(state: &AppState, profile: &EndpointProfile) -> Options {
    let (catalog, catalog_error) = match model_catalog::discover_cached(state, profile).await {
        Ok(catalog) => (Some(catalog), None),
        Err(error) => (None, Some(error.message)),
    };
    choices(state, profile, catalog, catalog_error)
}

/// The same from the list last read, without asking the endpoint: before one
/// was read, nothing is known of any model.
pub(crate) fn known_options(state: &AppState, profile: &EndpointProfile) -> Options {
    choices(state, profile, model_catalog::cached(state, profile), None)
}

fn choices(
    state: &AppState,
    profile: &EndpointProfile,
    catalog: Option<model_catalog::ModelCatalog>,
    catalog_error: Option<String>,
) -> Options {
    let levels = |levels: &[&str]| {
        levels
            .iter()
            .map(|level| (*level).to_owned())
            .collect::<Vec<_>>()
    };
    let fallback = match (profile.provider, profile.native_config.is_none()) {
        (ProviderKind::ClaudeCode, _) | (ProviderKind::Codex | ProviderKind::Gemini, true) => {
            levels(&providers::EFFORT_LEVELS)
        }
        (ProviderKind::Pi, true) => levels(&["low", "medium", "high"]),
        _ => Vec::new(),
    };
    let entries = catalog
        .as_ref()
        .map_or(&[][..], |catalog| catalog.models.as_slice());
    let default_model = profile.model.clone().or_else(|| {
        entries
            .iter()
            .find(|entry| entry.is_default)
            .map(|entry| entry.id.clone())
    });
    let mut ids = if profile.models.is_empty() {
        entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>()
    } else {
        profile.models.clone()
    };
    // The profile's selected model is also available to a session.
    if let Some(model) = &profile.model
        && !ids.contains(model)
    {
        ids.push(model.clone());
    }
    let api = model_catalog::codex_api(state, profile);
    let key = crate::endpoint_health::Key::new(state, profile);
    let models = ids
        .into_iter()
        .filter(|id| {
            let model = profile.model_aliases.get(id).unwrap_or(id);
            state.endpoint_health.reason(key, Some(model))
                != Some(crate::endpoint_usability::Reason::ModelUnavailable)
        })
        .map(|id| {
            let entry = entries.iter().find(|entry| entry.id == id);
            let runs = profile.model_aliases.get(&id).unwrap_or(&id);
            let listed = entries.iter().find(|entry| entry.id == *runs);
            Choice {
                codex_fast: profile.provider == ProviderKind::Codex
                    && listed.is_some_and(|e| e.codex_fast),
                codex_fast_unstated: api && listed.is_none_or(|e| e.codex_fast_unstated),
                name: entry.map_or_else(|| id.clone(), |entry| entry.name.clone()),
                efforts: entry
                    .filter(|entry| entry.reports_efforts)
                    .map_or_else(|| fallback.clone(), |entry| entry.efforts.clone()),
                id,
            }
        })
        .collect();
    Options {
        models,
        default_model,
        efforts: fallback,
        fetched_at: catalog.as_ref().map(|catalog| catalog.fetched_at),
        catalog_error,
        codex_fast_unstated: api,
    }
}

pub(crate) async fn validate(
    state: &AppState,
    profile: &EndpointProfile,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(), ApiError> {
    providers::validate_effort(effort)?;
    if let Some(model) = model {
        let options = options(state, profile).await;
        if let Some(reason) = crate::endpoint_usability::health_reason(state, profile, Some(model))
        {
            return Err(ApiError::bad(format!(
                "Endpoint {}: {}.",
                profile.name,
                reason.text()
            )));
        }
        if !options.models.iter().any(|choice| choice.id == model) {
            let available = options
                .models
                .iter()
                .map(|choice| choice.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(ApiError::bad(format!(
                "Model {model:?} is unavailable on {}. Available models: {}{}",
                profile.name,
                if available.is_empty() {
                    "(none)"
                } else {
                    &available
                },
                options
                    .catalog_error
                    .as_deref()
                    .map_or_else(String::new, |error| format!(". {error}")),
            )));
        }
    }
    Ok(())
}

pub(crate) async fn launch_effort(
    state: &AppState,
    profile: &EndpointProfile,
    model: Option<&str>,
    effort: Option<String>,
) -> Option<String> {
    let effort = effort?;
    // An empty ladder means this model has no reasoning control.
    (!options(state, profile).await.efforts_for(model).is_empty()).then_some(effort)
}

/// Validate new requests against this endpoint. A same-endpoint restart
/// retains the choice and the new client checks it again before dispatch.
pub(crate) async fn speed(
    state: &AppState,
    profile: &EndpointProfile,
    model: Option<&str>,
    requested: Option<bool>,
    previous: bool,
) -> Result<bool, ApiError> {
    if requested == Some(true)
        && (profile.provider != ProviderKind::Codex
            || options(state, profile).await.fast(model) == FastTier::No)
    {
        return Err(ApiError::bad(
            "This endpoint and model do not advertise Codex Fast. Choose Standard.",
        ));
    }
    Ok(requested.unwrap_or(previous))
}
