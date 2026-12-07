//! How much context each model takes: the window the user set for a model,
//! and the published one (price_list.rs) as a fallback for showing it.
//!
//! Only a window the user set reaches a client. A published window can be one
//! the account has not been given (a 1M beta, say), so pushing it would make
//! the client overrun what it actually has. Claude Code gets the user's window
//! through `CLAUDE_CODE_MAX_CONTEXT_TOKENS`, set as an environment value that
//! follows the main model (environment.rs), Codex through
//! `model_context_window` (providers.rs).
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

/// Smaller than any model worth running; larger than any that exists.
const FEWEST: u64 = 1_000;
const MOST: u64 = 100_000_000;
const MOST_MODELS: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelLimits {
    /// By model ID, as the client sends it, lowercased.
    #[serde(default)]
    pub models: BTreeMap<String, Limit>,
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

/// Claude Code's auto-compact window variable: it makes the session compact
/// at that size instead of at the model's own window (400k of a 1M model).
/// Unlike `CLAUDE_CODE_MAX_CONTEXT_TOKENS`, which only states a window, it
/// enforces. Claude Code reads it as a size of at least 100k, "400k" or
/// "400000", and it also raises a smaller window to the number given.
pub const AUTO_COMPACT_ENV: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
/// The cap Claude Code sessions get unless their environment says otherwise.
pub const DEFAULT_CLAUDE_CAP: u64 = 400_000;

/// The auto-compact window to give a Claude Code session on `model`: the
/// endpoint's cap, else the default, unless the model's window (the user's or
/// the published one) is known and already within it, since the variable
/// would raise it.
pub fn claude_cap(state_dir: &Path, model: Option<&str>, cap: Option<u64>) -> Option<u64> {
    // 0 is the endpoint saying "no limit": Claude Code keeps its own window.
    let cap = cap.unwrap_or(DEFAULT_CLAUDE_CAP);
    if cap == 0 {
        return None;
    }
    let window = model.and_then(|model| context(state_dir, model).context_window);
    match window {
        Some(window) if window <= cap => None,
        _ => Some(cap),
    }
}

/// Give a Claude Code launch its cap. The session's own environment (its
/// endpoint's) decides first: a value there sets the window, an unset there
/// turns the cap off.
pub fn apply_claude_cap(
    spec: &mut tendly_runtime::SpawnSpec,
    state_dir: &Path,
    model: Option<&str>,
    cap: Option<u64>,
) {
    if spec.env.contains_key(AUTO_COMPACT_ENV)
        || spec.env_remove.iter().any(|k| k == AUTO_COMPACT_ENV)
    {
        return;
    }
    if let Some(window) = claude_cap(state_dir, model, cap) {
        spec.env.insert(AUTO_COMPACT_ENV.into(), window.to_string());
    }
}

/// The window the user set for `model`, if any.
pub fn context_override(state_dir: &Path, model: &str) -> Option<u64> {
    load(state_dir)
        .models
        .get(&key(model))
        .map(|limit| limit.context_window)
}

fn validate(limits: ModelLimits) -> Result<ModelLimits> {
    if limits.models.len() > MOST_MODELS {
        return Err(ApiError::bad("Too many model limits"));
    }
    let mut clean = ModelLimits::default();
    for (model, limit) in limits.models {
        let model = key(&model);
        if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
            return Err(ApiError::bad("Invalid model ID"));
        }
        if !(FEWEST..=MOST).contains(&limit.context_window) {
            return Err(ApiError::bad(
                "A context window is between 1,000 and 100,000,000 tokens",
            ));
        }
        clean.models.insert(model, limit);
    }
    Ok(clean)
}

fn save(state_dir: &Path, limits: &ModelLimits) -> Result<()> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE.lock().expect("model limits lock");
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

pub fn context(state_dir: &Path, model: &str) -> Context {
    let listed = crate::price_list::list().lookup(model);
    let published = listed.and_then(|price| price.context_window);
    let yours = context_override(state_dir, model);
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

/// Replace every limit the user set.
async fn put_limits(
    State(state): State<AppState>,
    Json(input): Json<ModelLimits>,
) -> Result<Json<ModelLimits>> {
    let clean = validate(input)?;
    let state_dir = state.state_dir.clone();
    let saved = clean.clone();
    tokio::task::spawn_blocking(move || save(&state_dir, &saved))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(clean))
}

#[derive(Deserialize)]
struct ContextQuery {
    model: String,
}

async fn get_context(
    State(state): State<AppState>,
    Query(query): Query<ContextQuery>,
) -> Result<Json<Context>> {
    let model = query.model.trim();
    if model.is_empty() || model.len() > 200 {
        return Err(ApiError::bad("Name a model"));
    }
    Ok(Json(context(&state.state_dir, model)))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/models/limits", get(get_limits).put(put_limits))
        .route("/api/models/context", get(get_context))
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
        assert_eq!(context(&dir, gateway).context_window, None, "unknown");
        let published = context(&dir, "gpt-5.5");
        assert_eq!(published.source, Some("published"));
        assert!(published.context_window.is_some());

        save(
            &dir,
            &validate(limits(&[(gateway, 32_768), ("GPT-5.5", 272_000)])).unwrap(),
        )
        .unwrap();
        let yours = context(&dir, gateway);
        assert_eq!(
            (yours.context_window, yours.source),
            (Some(32_768), Some("yours"))
        );
        let both = context(&dir, "gpt-5.5");
        assert_eq!(both.context_window, Some(272_000), "case does not matter");
        assert_eq!(
            both.published, published.context_window,
            "the published one stays visible"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_claude_session_is_capped_at_400k_unless_its_model_is_smaller() {
        let dir = directory();
        assert_eq!(claude_cap(&dir, None, None), Some(400_000));
        assert_eq!(
            claude_cap(&dir, Some("claude-sonnet-5-5"), None),
            Some(400_000)
        );
        assert_eq!(
            claude_cap(&dir, Some("unlisted-gateway-model"), None),
            Some(400_000)
        );
        save(&dir, &limits(&[("small-model", 200_000)])).unwrap();
        assert_eq!(claude_cap(&dir, Some("small-model"), None), None);
        assert_eq!(claude_cap(&dir, None, Some(0)), None, "0 is no limit");
        assert_eq!(claude_cap(&dir, None, Some(250_000)), Some(250_000));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_cap_yields_to_what_the_endpoint_environment_says() {
        let dir = directory();
        let spec = || tendly_runtime::SpawnSpec {
            program: "claude".into(),
            args: vec![],
            cwd: "/fixture".into(),
            env: Default::default(),
            env_remove: vec![],
        };
        let mut plain = spec();
        apply_claude_cap(&mut plain, &dir, None, None);
        assert_eq!(
            plain.env.get(AUTO_COMPACT_ENV).map(String::as_str),
            Some("400000")
        );
        let mut set = spec();
        set.env.insert(AUTO_COMPACT_ENV.into(), "250k".into());
        apply_claude_cap(&mut set, &dir, None, None);
        assert_eq!(
            set.env.get(AUTO_COMPACT_ENV).map(String::as_str),
            Some("250k")
        );
        let mut off = spec();
        off.env_remove.push(AUTO_COMPACT_ENV.into());
        apply_claude_cap(&mut off, &dir, None, None);
        assert!(!off.env.contains_key(AUTO_COMPACT_ENV));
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
