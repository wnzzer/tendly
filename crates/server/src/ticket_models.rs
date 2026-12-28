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
    /// Codex does not know this model, and would leave Fast out of its requests.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_fast_unknown: bool,
    efforts: Vec<String>,
}

/// What an endpoint says of Fast for one model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FastTier {
    Offered,
    /// It says nothing: the person may ask, and the endpoint decides.
    Unstated,
    No,
    /// Codex does not know the model, so it would not be sent.
    Unknown,
    /// The endpoint's list could not be read, or has not been yet.
    Unread,
}

impl FastTier {
    pub(crate) fn allowed(self) -> bool {
        matches!(self, Self::Offered | Self::Unstated)
    }

    /// Known to be without Fast, and not merely unread.
    pub(crate) fn denied(self) -> bool {
        matches!(self, Self::No | Self::Unknown)
    }

    pub(crate) fn refusal(self) -> &'static str {
        match self {
            Self::Unknown => UNKNOWN_MODEL,
            Self::Unread => {
                "The endpoint's model list could not be read, so Fast would not be sent. Choose Standard, or try again."
            }
            _ => "This endpoint and model do not advertise Codex Fast. Choose Standard.",
        }
    }
}

pub(crate) const UNKNOWN_MODEL: &str =
    "Codex does not know this model, so Fast would not be sent. Choose Standard.";

/// What the endpoint's whole list says of the model it is asked for as `runs`.
/// None is the client's own default.
fn stated(catalog: Option<&model_catalog::ModelCatalog>, runs: Option<&str>) -> FastTier {
    let Some(catalog) = catalog else {
        return FastTier::Unread;
    };
    let row = runs.and_then(|runs| catalog.models.iter().find(|row| row.id == runs));
    match row {
        Some(row) if row.codex_fast => FastTier::Offered,
        Some(row) if !row.codex_fast_unstated => FastTier::No,
        _ => FastTier::Unstated,
    }
}

/// `stated`, when Codex would send Fast for the model it runs as `runs`.
fn sendable(
    stated: FastTier,
    codex: Option<&model_catalog::ModelCatalog>,
    runs: Option<&str>,
) -> FastTier {
    // With no model named Codex runs its own default, which it knows.
    let (Some(codex), Some(runs)) = (codex.filter(|_| stated != FastTier::No), runs) else {
        return stated;
    };
    match model_catalog::known_to_codex(&codex.models, |row| Some(&row.id), runs) {
        Some(row) if row.codex_fast => stated,
        Some(_) => FastTier::No,
        None => FastTier::Unknown,
    }
}

/// What a Codex API endpoint says of Fast, by the names the client runs its
/// models under. Always the list as last read, so a refreshed one counts at
/// once; reading it is for the caller ([`crate::model_catalog::discover_cached`]).
#[derive(Clone)]
pub(crate) struct EndpointFast {
    catalogs: std::sync::Arc<model_catalog::Revalidating<model_catalog::ModelCatalog>>,
    key: String,
}

impl EndpointFast {
    pub(crate) fn new(state: &AppState, profile: &EndpointProfile) -> Self {
        Self {
            catalogs: state.model_catalog.clone(),
            key: model_catalog::cache_key(state, profile),
        }
    }

    pub(crate) fn unread(&self) -> bool {
        self.catalogs.peek(&self.key).is_none()
    }

    pub(crate) fn of(&self, model: Option<&str>) -> FastTier {
        stated(self.catalogs.peek(&self.key).as_ref(), model)
    }

    #[cfg(test)]
    pub(crate) fn fixture(rows: Option<serde_json::Value>) -> Self {
        let endpoint = Self {
            catalogs: model_catalog::catalog_cache(),
            key: "fixture".into(),
        };
        if let Some(rows) = rows {
            endpoint.list(rows);
        }
        endpoint
    }

    /// The endpoint's list is read again, and is `rows` now.
    #[cfg(test)]
    pub(crate) fn list(&self, rows: serde_json::Value) {
        let list = model_catalog::endpoint_models(rows, "fixture".into()).unwrap();
        let read = self.catalogs.begin();
        self.catalogs.store(self.key.clone(), read, list);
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
    /// The endpoint's list could not be read: Fast would not be sent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    codex_fast_unread: bool,
    /// A Codex endpoint with an address or key of its own; the next three
    /// are what Fast is judged by there.
    #[serde(skip)]
    api: bool,
    /// All it lists, whichever of them a session's menu offers.
    #[serde(skip)]
    catalog: Option<model_catalog::ModelCatalog>,
    /// What Codex knows by itself.
    #[serde(skip)]
    codex: Option<model_catalog::ModelCatalog>,
    #[serde(skip)]
    aliases: std::collections::BTreeMap<String, String>,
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

    /// Fast for a model as it is chosen, an alias for the one it stands for.
    pub(crate) fn fast(&self, model: Option<&str>) -> FastTier {
        let id = model.or(self.default_model.as_deref());
        if self.api {
            let runs = id.map(|id| self.aliases.get(id).map_or(id, String::as_str));
            return self.fast_as(runs);
        }
        let offered = id.and_then(|id| self.models.iter().find(|choice| choice.id == id));
        if offered.is_some_and(|choice| choice.codex_fast) {
            FastTier::Offered
        } else {
            FastTier::No
        }
    }

    /// Fast for the model an API endpoint is asked for by its own name.
    pub(crate) fn fast_as(&self, runs: Option<&str>) -> FastTier {
        sendable(
            stated(self.catalog.as_ref(), runs),
            self.codex.as_ref(),
            runs,
        )
    }

    fn efforts_for(&self, model: Option<&str>) -> &[String] {
        model
            .or(self.default_model.as_deref())
            .and_then(|model| self.models.iter().find(|choice| choice.id == model))
            .map_or(&self.efforts, |choice| &choice.efforts)
    }
}

pub(crate) async fn options(state: &AppState, profile: &EndpointProfile) -> Options {
    let codex = async {
        if model_catalog::codex_api(state, profile) {
            model_catalog::codex_list(state, profile).await
        } else {
            None
        }
    };
    let (catalog, codex) = tokio::join!(model_catalog::discover_cached(state, profile), codex);
    let (catalog, catalog_error) = match catalog {
        Ok(catalog) => (Some(catalog), None),
        Err(error) => (None, Some(error.message)),
    };
    choices(state, profile, catalog, catalog_error, codex)
}

fn choices(
    state: &AppState,
    profile: &EndpointProfile,
    catalog: Option<model_catalog::ModelCatalog>,
    catalog_error: Option<String>,
    codex: Option<model_catalog::ModelCatalog>,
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
            let tier = if api {
                sendable(
                    stated(catalog.as_ref(), Some(runs)),
                    codex.as_ref(),
                    Some(runs),
                )
            } else if profile.provider == ProviderKind::Codex
                && entries.iter().any(|e| e.id == *runs && e.codex_fast)
            {
                FastTier::Offered
            } else {
                FastTier::No
            };
            Choice {
                codex_fast: tier == FastTier::Offered,
                codex_fast_unstated: tier == FastTier::Unstated,
                codex_fast_unknown: tier == FastTier::Unknown,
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
        codex_fast_unstated: api && catalog.is_some(),
        codex_fast_unread: api && catalog.is_none(),
        api,
        catalog,
        codex,
        aliases: profile.model_aliases.clone().into_iter().collect(),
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

/// Fast for a ticket on this endpoint: what is `requested` for it, else what it
/// had. Asking for it where it would not be sent is refused; a choice kept from
/// another model is dropped where an API endpoint is known to be without it.
pub(crate) async fn speed(
    state: &AppState,
    profile: &EndpointProfile,
    model: Option<&str>,
    requested: Option<bool>,
    previous: bool,
) -> Result<bool, ApiError> {
    if requested == Some(true) {
        let tier = if profile.provider == ProviderKind::Codex {
            options(state, profile).await.fast(model)
        } else {
            FastTier::No
        };
        if !tier.allowed() {
            return Err(ApiError::bad(tier.refusal()));
        }
    }
    if requested.is_none() && previous && model_catalog::codex_api(state, profile) {
        return Ok(!options(state, profile).await.fast(model).denied());
    }
    Ok(requested.unwrap_or(previous))
}
