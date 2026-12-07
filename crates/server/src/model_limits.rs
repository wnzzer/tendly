//! How much context each model takes: the window the user set for a model,
//! and the published one (price_list.rs) as a fallback for showing it.
//!
//! Only a window the user set reaches a client. A published window can be one
//! the account has not been given (a 1M beta, say), so pushing it would make
//! the client overrun what it actually has. Claude Code gets the user's window
//! through `CLAUDE_CODE_MAX_CONTEXT_TOKENS`, set as an environment value that
//! follows the main model (environment.rs), Codex through
//! `model_context_window` (providers.rs).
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
    let limits = load(state_dir);
    let model = key(model);
    endpoint
        .and_then(|id| limits.endpoints.get(&id))
        .and_then(|models| models.get(&model))
        .map(|limit| limit.context_window)
        .or_else(|| limits.models.get(&model).map(|limit| limit.context_window))
}

/// The window Claude Code should compact at on this endpoint's `model`,
/// when the person asked for that; otherwise nothing is injected.
pub fn auto_compact_window(state_dir: &Path, endpoint: Uuid, model: &str) -> Option<u64> {
    load(state_dir)
        .endpoints
        .get(&endpoint)
        .and_then(|models| models.get(&key(model)))
        .filter(|limit| limit.auto_compact)
        .map(|limit| limit.context_window)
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
        .and_then(crate::providers::resolve_model)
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

#[derive(Debug, Serialize, PartialEq)]
pub struct Context {
    pub model: String,
    /// The window to show: the user's, else the published one.
    pub context_window: Option<u64>,
    /// `yours` or `published`; absent when neither is known.
    pub source: Option<&'static str>,
    /// The published window, shown beside the user's as a reference.
    pub published: Option<u64>,
    pub max_output: Option<u64>,
}

pub fn context(state_dir: &Path, endpoint: Option<Uuid>, model: &str) -> Context {
    let listed = crate::price_list::list().lookup(model);
    let published = listed.and_then(|price| price.context_window);
    let yours = window_for(state_dir, endpoint, model);
    Context {
        model: model.to_owned(),
        context_window: yours.or(published),
        source: yours.map(|_| "yours").or(published.map(|_| "published")),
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
}

async fn get_context(
    State(state): State<AppState>,
    Query(query): Query<ContextQuery>,
) -> Result<Json<Context>> {
    let model = query.model.trim();
    if model.is_empty() || model.len() > 200 {
        return Err(ApiError::bad("Name a model"));
    }
    Ok(Json(context(&state.state_dir, query.endpoint, model)))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointWindows {
    pub models: BTreeMap<String, EndpointLimit>,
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
    profile(&state, id).await?;
    Ok(Json(EndpointWindows {
        models: endpoint_windows(&state.state_dir, id),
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
    Ok(Json(EndpointWindows { models: clean }))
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
        assert_eq!(context(&dir, None, gateway).context_window, None, "unknown");
        let published = context(&dir, None, "gpt-5.5");
        assert_eq!(published.source, Some("published"));
        assert!(published.context_window.is_some());

        save(
            &dir,
            &validate(limits(&[(gateway, 32_768), ("GPT-5.5", 272_000)])).unwrap(),
        )
        .unwrap();
        let yours = context(&dir, None, gateway);
        assert_eq!(
            (yours.context_window, yours.source),
            (Some(32_768), Some("yours"))
        );
        let both = context(&dir, None, "gpt-5.5");
        assert_eq!(both.context_window, Some(272_000), "case does not matter");
        assert_eq!(
            both.published, published.context_window,
            "the published one stays visible"
        );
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
        assert_eq!(auto_compact_window(&dir, endpoint, "claude-x"), None);
        assert_eq!(
            context(&dir, Some(endpoint), "claude-x").source,
            Some("yours")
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
            auto_compact_window(&dir, endpoint, "claude-x"),
            Some(150_000)
        );
        // Replacing the per-model limits leaves an endpoint's own alone.
        update(&dir, |limits| limits.models.clear()).unwrap();
        assert_eq!(window_for(&dir, Some(endpoint), "claude-x"), Some(150_000));
        assert_eq!(window_for(&dir, Some(other), "claude-x"), None);
        save_endpoint(&dir, endpoint, BTreeMap::new()).unwrap();
        assert!(endpoint_windows(&dir, endpoint).is_empty());
        assert_eq!(auto_compact_window(&dir, endpoint, "claude-x"), None);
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
