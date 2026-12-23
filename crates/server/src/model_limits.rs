//! How much context each model takes: the window the user set for a model,
//! and the published one (price_list.rs) as a fallback for showing it.
//!
//! Only a window the user set reaches a client. A published window can be one
//! the account has not been given (a 1M beta, say), so pushing it would make
//! the client overrun what it actually has. Claude Code gets the user's window
//! through `CLAUDE_CODE_MAX_CONTEXT_TOKENS`, set as an environment value that
//! follows the main model (environment.rs), Codex through
//! `model_context_window` (adapters/codex.rs).
//!
//! A window can also be set for one endpoint's model: it wins over the
//! model's own setting for sessions on that endpoint, and never exceeds the
//! window the model itself has. For Claude Code such a window can also be
//! where it compacts (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`), only when asked.
//! Nothing is set by default: an endpoint with no window keeps what it had.
use crate::{ApiError, AppState, Result};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tendly_domain::{EndpointProfile, ProviderKind};
use uuid::Uuid;

pub const MAX_CONTEXT_VARIABLE: &str = "CLAUDE_CODE_MAX_CONTEXT_TOKENS";
/// The variable Claude Code reads the window it compacts at from.
pub const AUTO_COMPACT_VARIABLE: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";

/// Smaller than any model worth running; larger than any that exists.
const FEWEST: u64 = 1_000;
const MOST: u64 = 100_000_000;
const MOST_MODELS: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelLimits {
    /// By model ID, as the client sends it, lowercased.
    #[serde(default)]
    pub models: BTreeMap<String, Limit>,
    /// By endpoint profile, then model ID lowercased: windows for that
    /// endpoint alone. Kept apart from `models`: `PUT /api/models/limits`
    /// replaces those and leaves these as they are.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub endpoints: BTreeMap<Uuid, BTreeMap<String, EndpointLimit>>,
}

/// One endpoint's window for one model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointLimit {
    pub context_window: u64,
    /// Claude Code compacts at this window (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`).
    #[serde(default)]
    pub auto_compact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    pub context_window: u64,
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join("model-limits.json")
}

fn key(model: &str) -> String {
    model.trim().to_ascii_lowercase()
}

pub fn load(state_dir: &Path) -> ModelLimits {
    std::fs::read(path(state_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The window for `model` on the endpoint `endpoint`: that endpoint's own,
/// else the one set for the model. This is what a session there uses.
pub fn window_for(state_dir: &Path, endpoint: Option<Uuid>, model: &str) -> Option<u64> {
    configured_window(state_dir, endpoint, model).map(|value| value.tokens)
}

/// The windows set for one endpoint, by model.
pub fn endpoint_windows(state_dir: &Path, endpoint: Uuid) -> BTreeMap<String, EndpointLimit> {
    load(state_dir)
        .endpoints
        .remove(&endpoint)
        .unwrap_or_default()
}

fn valid_model(model: &str) -> Result<String> {
    let model = key(model);
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        return Err(ApiError::bad("Invalid model ID"));
    }
    Ok(model)
}

fn valid_window(window: u64) -> Result<()> {
    if !(FEWEST..=MOST).contains(&window) {
        return Err(ApiError::bad(
            "A context window is between 1,000 and 100,000,000 tokens",
        ));
    }
    Ok(())
}

fn validate(limits: ModelLimits) -> Result<ModelLimits> {
    if limits.models.len() > MOST_MODELS {
        return Err(ApiError::bad("Too many model limits"));
    }
    let mut clean = ModelLimits::default();
    for (model, limit) in limits.models {
        let model = valid_model(&model)?;
        valid_window(limit.context_window)?;
        clean.models.insert(model, limit);
    }
    Ok(clean)
}

/// The window `model` itself has on this endpoint: what its catalog reported
/// when last read, else the published one. None when neither is known.
pub fn own_window(state: &AppState, profile: &EndpointProfile, model: &str) -> Option<u64> {
    let resolved = profile
        .model_aliases
        .get(model)
        .map_or(model, String::as_str);
    crate::model_catalog::cached(state, profile)
        .and_then(|catalog| {
            catalog
                .models
                .into_iter()
                .find(|entry| entry.id.eq_ignore_ascii_case(resolved))
        })
        .and_then(|entry| entry.context_window.or(entry.published_context))
        .or_else(|| {
            crate::price_list::list()
                .lookup(resolved)
                .and_then(|price| price.context_window)
        })
}

/// The model a session on this endpoint runs, for its window: the one its
/// configuration names, else (a host configuration names none) the default
/// its catalog reported when last read. None when neither is known.
pub fn launch_model(state: &AppState, session: &tendly_domain::Session) -> Option<String> {
    session
        .endpoint_snapshot
        .as_ref()
        .and_then(|profile| {
            crate::providers::resolve_model(profile).or_else(|| {
                // Pi selects the first offered model on a generated provider.
                (profile.provider == ProviderKind::Pi
                    && (profile.endpoint_url.is_some() || profile.secret_ref.is_some()))
                .then(|| profile.models.first().cloned())
                .flatten()
            })
        })
        .or_else(|| {
            let profile = state
                .store
                .get_endpoint_profile(session.endpoint_profile_id?)
                .ok()??;
            crate::model_catalog::cached(state, &profile)?
                .models
                .into_iter()
                .find(|entry| entry.is_default)
                .map(|entry| entry.id)
        })
}

/// The key under which an endpoint's `context_windows` holds the window of
/// "the endpoint's default model".
pub const DEFAULT_KEY: &str = "default";

/// Check one endpoint's windows: real model IDs, sane sizes, none above the
/// model's own window, and compaction only for a client that does it.
pub fn validate_endpoint(
    state: &AppState,
    profile: &EndpointProfile,
    windows: BTreeMap<String, EndpointLimit>,
) -> Result<BTreeMap<String, EndpointLimit>> {
    if windows.len() > MOST_MODELS {
        return Err(ApiError::bad("Too many model limits"));
    }
    let mut clean = BTreeMap::new();
    for (model, limit) in windows {
        let id = valid_model(&model)?;
        valid_window(limit.context_window)?;
        if let Some(own) = own_window(state, profile, model.trim())
            && limit.context_window > own
        {
            return Err(ApiError::bad(format!(
                "{} has a context window of {own} tokens; a window for it cannot be larger",
                model.trim()
            )));
        }
        if limit.auto_compact && profile.provider != ProviderKind::ClaudeCode {
            return Err(ApiError::bad(
                "Compacting at the window is for Claude Code endpoints only",
            ));
        }
        clean.insert(id, limit);
    }
    Ok(clean)
}

/// Replace one endpoint's windows with `windows`, already validated.
pub fn save_endpoint(
    state_dir: &Path,
    endpoint: Uuid,
    windows: BTreeMap<String, EndpointLimit>,
) -> Result<()> {
    update(state_dir, |limits| {
        if windows.is_empty() {
            limits.endpoints.remove(&endpoint);
        } else {
            limits.endpoints.insert(endpoint, windows);
        }
    })
}

/// Read, change and write the file under one lock.
fn update(state_dir: &Path, change: impl FnOnce(&mut ModelLimits)) -> Result<()> {
    let _guard = WRITE.lock().expect("model limits lock");
    let mut limits = load(state_dir);
    change(&mut limits);
    write(state_dir, &limits)
}

static WRITE: Mutex<()> = Mutex::new(());

#[cfg(test)]
fn save(state_dir: &Path, limits: &ModelLimits) -> Result<()> {
    let _guard = WRITE.lock().expect("model limits lock");
    write(state_dir, limits)
}

fn write(state_dir: &Path, limits: &ModelLimits) -> Result<()> {
    let target = path(state_dir);
    let temporary = target.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(limits).map_err(ApiError::internal)?;
    std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, &target))
        .map_err(ApiError::internal)
}

/// A context window and where it came from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Sourced {
    pub tokens: u64,
    /// `endpoint` (set for this endpoint's model), `model` (set for the model
    /// on every endpoint), `environment` (an endpoint or session variable),
    /// `host_settings` (the host configuration's `settings.json`), or
    /// `published`.
    pub source: &'static str,
}

/// The variables Claude Code reads a context limit from, when set to a plain
/// number in an endpoint's or a session's environment.
const LIMIT_VARIABLES: [&str; 2] = [AUTO_COMPACT_VARIABLE, MAX_CONTEXT_VARIABLE];

/// The smallest limit a Claude Code environment sets by a plain number.
pub fn environment_window(environment: &tendly_domain::EnvironmentOverrides) -> Option<u64> {
    LIMIT_VARIABLES
        .iter()
        .filter_map(|key| match environment.get(*key) {
            Some(tendly_domain::EnvironmentValue::Literal { value }) => value
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|tokens| *tokens > 0),
            _ => None,
        })
        .min()
}

/// `CLAUDE_CODE_AUTO_COMPACT_WINDOW` from the `env` of a host Claude
/// configuration's `settings.json`. Only that one key is read; nothing else
/// in the file is kept or returned.
pub fn host_settings_window(config_dir: &Path) -> Option<u64> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(config_dir.join("settings.json"))
        .ok()?
        .take(1024 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    match value.get("env")?.get(AUTO_COMPACT_VARIABLE)? {
        serde_json::Value::String(text) => text.trim().parse::<u64>().ok(),
        serde_json::Value::Number(number) => number.as_u64(),
        _ => None,
    }
    .filter(|tokens| *tokens > 0)
}

/// The limit an endpoint's own setup puts on Claude Code's context: its (or
/// the session's) environment, else its host configuration's settings.
pub fn setup_window(
    profile: Option<&EndpointProfile>,
    environment: Option<&tendly_domain::EnvironmentOverrides>,
) -> Option<Sourced> {
    let profile = profile.filter(|profile| profile.provider == ProviderKind::ClaudeCode)?;
    // The persisted session map is already merged. An unset or deleted
    // value must not bring the endpoint's old value back into the meter.
    let variables =
        environment_window(environment.unwrap_or(&profile.environment)).map(|tokens| Sourced {
            tokens,
            source: "environment",
        });
    let host = profile
        .native_config
        .as_ref()
        .and_then(|native| host_settings_window(Path::new(&native.config_dir)))
        .map(|tokens| Sourced {
            tokens,
            source: "host_settings",
        });
    [variables, host]
        .into_iter()
        .flatten()
        .min_by_key(|window| window.tokens)
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Context {
    pub model: String,
    /// The window in force: the smallest of the one set for the endpoint or
    /// model, the one its environment sets, and the published one.
    pub context_window: Option<u64>,
    /// Where `context_window` came from (see `Sourced`); absent when nothing
    /// is known.
    pub source: Option<&'static str>,
    /// The window set for the endpoint's model or for the model.
    pub configured: Option<Sourced>,
    /// The limit its environment or host settings set.
    pub environment: Option<Sourced>,
    /// The published window, shown beside the others as a reference.
    pub published: Option<u64>,
    pub max_output: Option<u64>,
}

/// The window set for `model`: this endpoint's own, else the model's.
pub fn configured_window(state_dir: &Path, endpoint: Option<Uuid>, model: &str) -> Option<Sourced> {
    load(state_dir).window(endpoint, Some(model)).configured
}

/// The values read together for one launch. Only explicit settings reach
/// clients, never a published size or a value inferred from usage.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LaunchWindow {
    pub configured: Option<Sourced>,
    pub compact: Option<u64>,
}

impl ModelLimits {
    fn window(&self, endpoint: Option<Uuid>, model: Option<&str>) -> LaunchWindow {
        self.window_with_fallback(endpoint, model, None)
    }

    fn window_with_fallback(
        &self,
        endpoint: Option<Uuid>,
        model: Option<&str>,
        fallback: Option<&str>,
    ) -> LaunchWindow {
        let id = model.map(key);
        let own = endpoint
            .and_then(|endpoint| self.endpoints.get(&endpoint))
            .and_then(|windows| {
                windows
                    .get(id.as_deref().unwrap_or(DEFAULT_KEY))
                    .or_else(|| windows.get(&key(fallback?)))
            });
        LaunchWindow {
            configured: own
                .map(|limit| Sourced {
                    tokens: limit.context_window,
                    source: "endpoint",
                })
                .or_else(|| {
                    self.models.get(id.as_ref()?).map(|limit| Sourced {
                        tokens: limit.context_window,
                        source: "model",
                    })
                }),
            compact: own
                .filter(|limit| limit.auto_compact)
                .map(|limit| limit.context_window),
        }
    }
}

pub fn launch_window(state: &AppState, session: &tendly_domain::Session) -> LaunchWindow {
    let model = launch_model(state, session);
    // A cached catalog can name the client's default. Prefer a specific
    // entry for it, then the endpoint's "default" entry. A session that
    // chose a model can fall back to its alias, never to "default".
    let fallback = match session.provider {
        ProviderKind::Codex | ProviderKind::ClaudeCode => Some(
            session
                .endpoint_snapshot
                .as_ref()
                .and_then(|p| p.model.as_deref())
                .unwrap_or(DEFAULT_KEY),
        ),
        _ => None,
    };
    let mut window = load(&state.state_dir).window_with_fallback(
        session.endpoint_profile_id,
        model.as_deref(),
        fallback,
    );
    if session.provider != ProviderKind::ClaudeCode {
        window.compact = None;
    }
    window
}

/// What a session on `profile` (with `environment`, when it is one) has for
/// `model`, and why.
pub fn context(
    state_dir: &Path,
    endpoint: Option<Uuid>,
    profile: Option<&EndpointProfile>,
    environment: Option<&tendly_domain::EnvironmentOverrides>,
    model: &str,
) -> Context {
    context_with_window(
        configured_window(state_dir, endpoint, model),
        profile,
        environment,
        model,
    )
}

fn context_with_window(
    configured: Option<Sourced>,
    profile: Option<&EndpointProfile>,
    environment: Option<&tendly_domain::EnvironmentOverrides>,
    model: &str,
) -> Context {
    let listed = crate::price_list::list().lookup(model);
    let published = listed.and_then(|price| price.context_window);
    let setup = setup_window(profile, environment);
    let effective = [
        configured,
        setup,
        published.map(|tokens| Sourced {
            tokens,
            source: "published",
        }),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|window| window.tokens);
    Context {
        model: model.to_owned(),
        context_window: effective.map(|window| window.tokens),
        source: effective.map(|window| window.source),
        configured,
        environment: setup,
        published,
        max_output: listed.and_then(|price| price.max_output),
    }
}

async fn get_limits(State(state): State<AppState>) -> Json<ModelLimits> {
    Json(load(&state.state_dir))
}

/// Replace every limit the user set by model. One endpoint's windows are
/// its own (`/api/endpoint-profiles/{id}/context-windows`) and stay.
async fn put_limits(
    State(state): State<AppState>,
    Json(input): Json<ModelLimits>,
) -> Result<Json<ModelLimits>> {
    let clean = validate(ModelLimits {
        models: input.models,
        endpoints: BTreeMap::new(),
    })?;
    let state_dir = state.state_dir.clone();
    let models = clean.models.clone();
    tokio::task::spawn_blocking(move || update(&state_dir, |limits| limits.models = models))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(clean))
}

#[derive(Deserialize)]
struct ContextQuery {
    model: String,
    /// The endpoint the session runs on, whose own window wins.
    #[serde(default)]
    endpoint: Option<Uuid>,
    /// The session itself: its endpoint as it started, and its environment.
    #[serde(default)]
    session: Option<Uuid>,
}

async fn get_context(
    State(state): State<AppState>,
    Query(query): Query<ContextQuery>,
) -> Result<Json<Context>> {
    let model = query.model.trim();
    if model.is_empty() || model.len() > 200 {
        return Err(ApiError::bad("Name a model"));
    }
    let session = match query.session {
        Some(id) => crate::db(&state, move |s| s.get_session(id)).await?,
        None => None,
    };
    let endpoint = session
        .as_ref()
        .map_or(query.endpoint, |session| session.endpoint_profile_id);
    let profile = match (&session, endpoint) {
        (Some(session), _) if session.endpoint_snapshot.is_some() => {
            session.endpoint_snapshot.clone()
        }
        (_, Some(id)) => crate::db(&state, move |s| s.get_endpoint_profile(id)).await?,
        _ => None,
    };
    // Codex and Claude take one window per process. An endpoint edit is
    // pending until restart, even if the pane is opened after the edit.
    let launched = session
        .as_ref()
        .filter(|s| matches!(s.provider, ProviderKind::Codex | ProviderKind::ClaudeCode))
        .and_then(|s| state.chats.get(s.id))
        .filter(|runtime| runtime.running())
        .and_then(|runtime| runtime.launch_window());
    let state_dir = state.state_dir.clone();
    let model = model.to_owned();
    let answer = tokio::task::spawn_blocking(move || {
        let environment = session.as_ref().map(|session| &session.environment);
        match launched {
            Some(window) => {
                context_with_window(window.configured, profile.as_ref(), environment, &model)
            }
            None => context(&state_dir, endpoint, profile.as_ref(), environment, &model),
        }
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(answer))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointWindows {
    pub models: BTreeMap<String, EndpointLimit>,
    /// Read only: `CLAUDE_CODE_AUTO_COMPACT_WINDOW` in a host Claude
    /// configuration's `settings.json`, the one key read from that file.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub host_settings: Option<u64>,
}

/// The host-settings limit of a Claude host configuration, if it sets one.
pub fn host_window(profile: &EndpointProfile) -> Option<u64> {
    profile
        .native_config
        .as_ref()
        .filter(|_| profile.provider == ProviderKind::ClaudeCode)
        .and_then(|native| host_settings_window(Path::new(&native.config_dir)))
}

async fn profile(state: &AppState, id: Uuid) -> Result<EndpointProfile> {
    crate::db(state, move |s| s.get_endpoint_profile(id))
        .await?
        .ok_or_else(|| ApiError::missing("Profile"))
}

async fn get_endpoint_windows(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> Result<Json<EndpointWindows>> {
    let profile = profile(&state, id).await?;
    Ok(Json(EndpointWindows {
        models: endpoint_windows(&state.state_dir, id),
        host_settings: host_window(&profile),
    }))
}

/// Replace one endpoint's windows; an empty set removes them all.
async fn put_endpoint_windows(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
    Json(input): Json<EndpointWindows>,
) -> Result<Json<EndpointWindows>> {
    let profile = profile(&state, id).await?;
    let clean = validate_endpoint(&state, &profile, input.models)?;
    let state_dir = state.state_dir.clone();
    let saved = clean.clone();
    tokio::task::spawn_blocking(move || save_endpoint(&state_dir, id, saved))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(EndpointWindows {
        models: clean,
        host_settings: host_window(&profile),
    }))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/models/limits", get(get_limits).put(put_limits))
        .route("/api/models/context", get(get_context))
        .route(
            "/api/endpoint-profiles/{id}/context-windows",
            get(get_endpoint_windows).put(put_endpoint_windows),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!("tendly-limits-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn limits(entries: &[(&str, u64)]) -> ModelLimits {
        ModelLimits {
            endpoints: BTreeMap::new(),
            models: entries
                .iter()
                .map(|(model, window)| {
                    (
                        (*model).to_owned(),
                        Limit {
                            context_window: *window,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn a_window_the_user_set_wins_and_the_published_one_is_the_fallback() {
        let dir = directory();
        let gateway = "claude-fable-5-dd-lacol-b9-5.3newq";
        assert_eq!(
            context(&dir, None, None, None, gateway).context_window,
            None,
            "unknown"
        );
        let published = context(&dir, None, None, None, "gpt-5.5");
        assert_eq!(published.source, Some("published"));
        assert!(published.context_window.is_some());

        save(
            &dir,
            &validate(limits(&[(gateway, 32_768), ("GPT-5.5", 272_000)])).unwrap(),
        )
        .unwrap();
        let yours = context(&dir, None, None, None, gateway);
        assert_eq!(
            (yours.context_window, yours.source),
            (Some(32_768), Some("model"))
        );
        let both = context(&dir, None, None, None, "gpt-5.5");
        assert_eq!(both.context_window, Some(272_000), "case does not matter");
        assert_eq!(
            both.published, published.context_window,
            "the published one stays visible"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lookup_without_a_model_uses_only_this_endpoints_default() {
        let dir = directory();
        let endpoint = Uuid::new_v4();
        assert_eq!(
            load(&dir).window(Some(endpoint), None),
            LaunchWindow::default()
        );
        let entry = |window| EndpointLimit {
            context_window: window,
            auto_compact: true,
        };
        save_endpoint(
            &dir,
            endpoint,
            [
                ("default".into(), entry(150_000)),
                ("opus".into(), entry(90_000)),
            ]
            .into(),
        )
        .unwrap();
        let limits = load(&dir);
        assert_eq!(limits.window(Some(endpoint), None).compact, Some(150_000));
        assert_eq!(
            limits.window(Some(endpoint), Some("Opus")).compact,
            Some(90_000)
        );
        assert_eq!(
            limits.window(Some(endpoint), Some("haiku")),
            LaunchWindow::default()
        );
        assert_eq!(
            limits.window(Some(Uuid::new_v4()), None),
            LaunchWindow::default()
        );
        assert_eq!(limits.window(None, None), LaunchWindow::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_endpoints_window_wins_for_that_endpoint_alone_and_compaction_is_opt_in() {
        let dir = directory();
        let (endpoint, other) = (Uuid::new_v4(), Uuid::new_v4());
        save(&dir, &validate(limits(&[("claude-x", 200_000)])).unwrap()).unwrap();
        save_endpoint(
            &dir,
            endpoint,
            [(
                "claude-x".to_owned(),
                EndpointLimit {
                    context_window: 150_000,
                    auto_compact: false,
                },
            )]
            .into(),
        )
        .unwrap();
        assert_eq!(window_for(&dir, Some(endpoint), "Claude-X"), Some(150_000));
        assert_eq!(window_for(&dir, Some(other), "claude-x"), Some(200_000));
        assert_eq!(window_for(&dir, None, "claude-x"), Some(200_000));
        assert_eq!(
            load(&dir).window(Some(endpoint), Some("claude-x")).compact,
            None
        );
        assert_eq!(
            context(&dir, Some(endpoint), None, None, "claude-x").source,
            Some("endpoint")
        );

        save_endpoint(
            &dir,
            endpoint,
            [(
                "claude-x".to_owned(),
                EndpointLimit {
                    context_window: 150_000,
                    auto_compact: true,
                },
            )]
            .into(),
        )
        .unwrap();
        assert_eq!(
            load(&dir).window(Some(endpoint), Some("claude-x")).compact,
            Some(150_000)
        );
        // Replacing the per-model limits leaves an endpoint's own alone.
        update(&dir, |limits| limits.models.clear()).unwrap();
        assert_eq!(window_for(&dir, Some(endpoint), "claude-x"), Some(150_000));
        assert_eq!(window_for(&dir, Some(other), "claude-x"), None);
        save_endpoint(&dir, endpoint, BTreeMap::new()).unwrap();
        assert!(endpoint_windows(&dir, endpoint).is_empty());
        assert_eq!(
            load(&dir).window(Some(endpoint), Some("claude-x")).compact,
            None
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn claude(
        environment: tendly_domain::EnvironmentOverrides,
        host: Option<&Path>,
    ) -> EndpointProfile {
        EndpointProfile {
            environment,
            id: Uuid::new_v4(),
            name: "claude code max".into(),
            provider: ProviderKind::ClaudeCode,
            endpoint_url: None,
            model: None,
            permission_mode: "native".into(),
            secret_ref: None,
            proxy_url: None,
            effort: None,
            effort_default: false,
            model_aliases: Default::default(),
            models: Vec::new(),
            api: None,
            key_header: None,
            native_config: host.map(|dir| tendly_domain::NativeConfigReference {
                source_id: "claude-default".into(),
                config_dir: dir.to_string_lossy().into_owned(),
                config_env: None,
            }),
            disabled: None,
            created_at: chrono::Utc::now(),
        }
    }

    fn literal(key: &str, value: &str) -> tendly_domain::EnvironmentOverrides {
        [(
            key.to_owned(),
            tendly_domain::EnvironmentValue::Literal {
                value: value.into(),
            },
        )]
        .into()
    }

    #[test]
    fn the_window_in_force_is_the_smallest_of_the_setting_the_environment_and_the_published_one() {
        let dir = directory();
        let model = "claude-3-7-sonnet"; // published at 200k
        // Nothing set: the published window.
        let plain = claude(Default::default(), None);
        let answer = context(&dir, Some(plain.id), Some(&plain), None, model);
        assert_eq!(
            (answer.context_window, answer.source),
            (Some(200_000), Some("published"))
        );

        // An endpoint variable below it wins, and says so.
        let set = claude(literal(AUTO_COMPACT_VARIABLE, "150000"), None);
        let answer = context(&dir, Some(set.id), Some(&set), None, model);
        assert_eq!(
            (answer.context_window, answer.source),
            (Some(150_000), Some("environment"))
        );
        // A session's own environment is what it runs with.
        let session = literal(AUTO_COMPACT_VARIABLE, "120000");
        let answer = context(&dir, Some(set.id), Some(&set), Some(&session), model);
        assert_eq!(answer.context_window, Some(120_000));
        // One above the published window does not raise it.
        let high = claude(literal(AUTO_COMPACT_VARIABLE, "400000"), None);
        let answer = context(&dir, Some(high.id), Some(&high), None, model);
        assert_eq!(
            (answer.context_window, answer.source),
            (Some(200_000), Some("published"))
        );
        assert_eq!(answer.environment.unwrap().tokens, 400_000);

        // A host configuration's settings.json: only its one key is read.
        let host = dir.join("host-claude");
        std::fs::create_dir_all(&host).unwrap();
        std::fs::write(
            host.join("settings.json"),
            r#"{"env":{"CLAUDE_CODE_AUTO_COMPACT_WINDOW":"100000","ANTHROPIC_API_KEY":"synthetic"},"model":"x"}"#,
        )
        .unwrap();
        let native = claude(Default::default(), Some(&host));
        let answer = context(&dir, Some(native.id), Some(&native), None, model);
        assert_eq!(
            (answer.context_window, answer.source),
            (Some(100_000), Some("host_settings"))
        );
        assert!(
            !serde_json::to_string(&answer)
                .unwrap()
                .contains("synthetic")
        );
        assert_eq!(host_window(&native), Some(100_000));

        // An endpoint window smaller still wins over both.
        save_endpoint(
            &dir,
            native.id,
            [(
                model.to_owned(),
                EndpointLimit {
                    context_window: 90_000,
                    auto_compact: false,
                },
            )]
            .into(),
        )
        .unwrap();
        let answer = context(&dir, Some(native.id), Some(&native), None, model);
        assert_eq!(
            (answer.context_window, answer.source),
            (Some(90_000), Some("endpoint"))
        );

        // Another client's variables mean nothing here, and a broken file nothing at all.
        let mut codex = claude(literal(AUTO_COMPACT_VARIABLE, "1000"), None);
        codex.provider = ProviderKind::Codex;
        assert_eq!(setup_window(Some(&codex), None), None);
        std::fs::write(host.join("settings.json"), "{not json").unwrap();
        assert_eq!(host_settings_window(&host), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_limit_must_be_a_sane_window_for_a_real_model_id() {
        assert!(validate(limits(&[("m", 999)])).is_err());
        assert!(validate(limits(&[("m", 200_000_000)])).is_err());
        assert!(validate(limits(&[(" ", 32_000)])).is_err());
        assert!(validate(limits(&[("m\u{0}", 32_000)])).is_err());
        assert!(
            validate(limits(&[("M", 32_000)]))
                .unwrap()
                .models
                .contains_key("m")
        );
    }
}
