//! The sessions a client saved by itself, listed per workspace. Each client's
//! own module reads them; nothing here writes to a client's files. Import links
//! history; it never adopts an OS process.
use crate::{ApiError, AppState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
use tendly_domain::{ProviderKind, Session, WorkspaceId};

mod claude;
mod codex;
mod gemini;
mod pi;
#[cfg(test)]
mod tests;

/// The most sessions one listing names.
const LIMIT: usize = 500;
/// The most conversation text one import carries.
const MAX_TEXT: usize = 4 * 1024 * 1024;

/// One saved session, as its client's module reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    id: String,
    title: String,
    /// Absent when the client's listing was already scoped to the workspace.
    cwd: Option<String>,
    time_ms: i64,
    model: Option<String>,
    effort: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    id: String,
    role: &'static str,
    text: String,
}
/// A saved conversation, and what it last ran with where the client says.
#[derive(Debug, Default)]
pub struct Transcript {
    messages: Vec<Message>,
    model: Option<String>,
    effort: Option<String>,
}

/// The text of a message's content, which is a string or a list of blocks.
fn texts(content: &Value) -> Vec<&str> {
    match content {
        Value::String(text) => vec![text],
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| {
                matches!(
                    block["type"].as_str(),
                    Some("text" | "input_text" | "output_text")
                )
            })
            .filter_map(|block| block["text"].as_str())
            .collect(),
        _ => Vec::new(),
    }
}
/// Whether a session was run in `cwd`, which is canonical.
fn is_in(row: &Row, cwd: &Path) -> bool {
    row.cwd.as_ref().is_none_or(|path| {
        dunce::canonicalize(path).map_or_else(|_| Path::new(path) == cwd, |path| path == cwd)
    })
}
fn clean(text: &str, limit: usize) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_control() && !matches!(c, '\t' | '\n') {
                ' '
            } else {
                c
            }
        })
        .take(limit)
        .collect()
}

#[derive(Clone)]
pub struct NativeSource {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub config_dir: PathBuf,
    /// Preserve unset vs explicit directory env: native keychain identity can differ.
    pub config_env: Option<OsString>,
}
#[derive(Serialize)]
pub struct SourceView {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub path: String,
    pub available: bool,
    pub config_env: Option<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HistoryItem {
    pub id: String,
    pub provider: ProviderKind,
    pub title: String,
    pub cwd: String,
    pub updated_at: String,
    pub imported_session_id: Option<String>,
    /// The model and reasoning effort it last ran with, where the client
    /// records them, so the person can tell before loading it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub struct HistoryList {
    pub items: Vec<HistoryItem>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<serde_json::Value>,
}
pub fn sources() -> Vec<NativeSource> {
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut sources = Vec::new();
    let mut clients: Vec<_> = crate::adapters::all().collect();
    clients.sort_by_key(|client| client.source_order());
    for client in clients {
        let (id, override_key) = client.history_source();
        let (provider, label, native_key, subdir) = (
            client.kind(),
            client.kind().label(),
            client.config_key(),
            client.home_dir(),
        );
        let explicit = env::var_os(override_key)
            .filter(|value| !value.is_empty())
            .or_else(|| env::var_os(native_key))
            .filter(|value| !value.is_empty());
        let path = explicit
            .clone()
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(subdir)));
        if let Some(config_dir) = path {
            sources.push(NativeSource {
                id: id.into(),
                provider,
                label: label.into(),
                config_dir,
                config_env: explicit,
            });
        }
    }
    sources
}
pub fn source_views(sources: &[NativeSource]) -> Vec<SourceView> {
    sources
        .iter()
        .map(|s| SourceView {
            id: s.id.clone(),
            provider: s.provider,
            label: s.label.clone(),
            path: s.config_dir.to_string_lossy().into_owned(),
            available: s.config_dir.is_dir(),
            config_env: s
                .config_env
                .as_ref()
                .map(|value| value.to_string_lossy().into_owned()),
        })
        .collect()
}
pub fn selected_source<'a>(state: &'a AppState, id: &str) -> Result<&'a NativeSource, ApiError> {
    state
        .native_sources
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::missing("Native history source"))
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub async fn list(
    state: &AppState,
    workspace: WorkspaceId,
    source_id: &str,
) -> Result<HistoryList, ApiError> {
    query(state, workspace, source_id, None).await
}
/// Ask the source's client module for its listing, or for one conversation.
async fn read(
    state: &AppState,
    source: &NativeSource,
    config_dir: &Path,
    cwd: &Path,
    native_id: Option<&str>,
) -> Result<HistoryList, ApiError> {
    #[cfg(test)]
    if let Some(fixture) = tests::fixture(config_dir) {
        return Ok(fixture);
    }
    let provider = source.provider;
    let (config_dir, cwd) = (config_dir.to_owned(), cwd.to_owned());
    if provider == ProviderKind::Codex {
        let key = crate::adapters::adapter(provider).map_or("", |client| client.config_key());
        let (_, env_remove) = crate::native_config::launch_environment(key, None);
        let spec = tendly_runtime::SpawnSpec {
            program: crate::clients::program(&state.state_dir, &provider),
            args: Vec::new(),
            cwd: cwd.clone(),
            env: [(key.to_owned(), config_dir.to_string_lossy().into_owned())].into(),
            env_remove,
        };
        return match native_id {
            Some(id) => codex::transcript(&spec, id).await.map(conversation),
            None => codex::list(&spec, LIMIT)
                .await
                .map(|found| listing(provider, &cwd, found)),
        }
        .map_err(ApiError::bad)
        .and_then(|result| result);
    }
    let native_id = native_id.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let found = match (provider, native_id) {
            (ProviderKind::ClaudeCode, None) => claude::list(&config_dir, &cwd, LIMIT),
            (ProviderKind::Pi, None) => pi::list(&config_dir, &cwd, LIMIT),
            (ProviderKind::Gemini, None) => {
                gemini::list(&config_dir, &cwd, LIMIT).map_err(ApiError::bad)?
            }
            (ProviderKind::ClaudeCode, Some(id)) => {
                return claude::transcript(&config_dir, &cwd, &id)
                    .map_err(|_| ApiError::bad("Native session could not be read"))
                    .and_then(conversation);
            }
            (ProviderKind::Pi, Some(id)) => {
                return pi::transcript(&config_dir, &cwd, &id)
                    .map_err(ApiError::bad)
                    .and_then(conversation);
            }
            // agy still holds the conversation and reopens it itself.
            (ProviderKind::Gemini, Some(_)) => return conversation(Transcript::default()),
            _ => return Err(ApiError::bad("Unsupported history provider")),
        };
        listing(provider, &cwd, found)
    })
    .await
    .map_err(ApiError::internal)?
}
fn listing(
    provider: ProviderKind,
    cwd: &Path,
    (rows, truncated): (Vec<Row>, bool),
) -> Result<HistoryList, ApiError> {
    let items = rows
        .into_iter()
        .filter(|row| is_in(row, cwd))
        .filter_map(|row| {
            let title = clean(&row.title, 240);
            Some(HistoryItem {
                title: if title.is_empty() {
                    row.id.clone()
                } else {
                    title
                },
                id: row.id,
                provider,
                cwd: cwd.to_string_lossy().into_owned(),
                updated_at: chrono::DateTime::from_timestamp_millis(row.time_ms)?
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                imported_session_id: None,
                model: row.model.map(|model| clean(&model, 128)),
                effort: row.effort.map(|effort| clean(&effort, 32)),
            })
        })
        .collect();
    Ok(HistoryList {
        items,
        truncated,
        events: Vec::new(),
    })
}
/// The conversation as the events a chat stores: what was said, without
/// replaying tools or approvals, then what it last ran with, so the session
/// names its model before the client starts and says so itself.
fn conversation(transcript: Transcript) -> Result<HistoryList, ApiError> {
    let messages = &transcript.messages;
    if messages
        .iter()
        .map(|message| message.text.len())
        .sum::<usize>()
        > MAX_TEXT
    {
        return Err(ApiError::bad("This conversation is too long to load"));
    }
    let mut events: Vec<Value> = messages
        .iter()
        .filter(|message| !message.text.is_empty())
        .map(|message| {
            json!({
                "type": "message", "id": format!("native-{}", message.id),
                "role": message.role, "text": message.text,
            })
        })
        .collect();
    if let Some(model) = &transcript.model {
        let mut settings = json!({"type": "settings", "model": model});
        if let Some(effort) = &transcript.effort {
            settings["effort"] = json!(effort);
        }
        events.push(settings);
    }
    Ok(HistoryList {
        items: Vec::new(),
        truncated: false,
        events,
    })
}
async fn query(
    state: &AppState,
    workspace: WorkspaceId,
    source_id: &str,
    native_id: Option<&str>,
) -> Result<HistoryList, ApiError> {
    let cwd = crate::root(state, workspace).await?;
    let source = selected_source(state, source_id)?;
    if !source.config_dir.is_dir() {
        return Ok(HistoryList {
            items: Vec::new(),
            truncated: false,
            events: Vec::new(),
        });
    }
    let config_dir = crate::paths::canonicalize_async(&source.config_dir)
        .await
        .map_err(|_| ApiError::bad("Native history directory is unavailable"))?;
    let mut result = tokio::time::timeout(
        Duration::from_secs(16),
        read(state, source, &config_dir, &cwd, native_id),
    )
    .await
    .unwrap_or_else(|_| Err(ApiError::bad("Native history query timed out")));
    if let Ok(ref mut listing) = result {
        listing.items.retain(|item| {
            valid_id(&item.id)
                && item.provider == source.provider
                && dunce::canonicalize(&item.cwd).is_ok_and(|p| p == cwd)
        });
        let managed = state
            .store
            .list_sessions(Some(workspace))
            .map_err(ApiError::internal)?;
        for item in &mut listing.items {
            item.title = item.title.chars().take(240).collect();
            item.imported_session_id = managed
                .iter()
                .find(|s| {
                    s.native_source_id.as_deref() == Some(source_id)
                        && s.provider_session_id.as_deref() == Some(&item.id)
                })
                .map(|s| s.id.to_string());
        }
    }
    result
}
pub async fn import(
    state: &AppState,
    workspace: WorkspaceId,
    source_id: String,
    native_id: String,
) -> Result<Session, ApiError> {
    import_with_environment(state, workspace, source_id, native_id, None).await
}

pub async fn import_with_environment(
    state: &AppState,
    workspace: WorkspaceId,
    source_id: String,
    native_id: String,
    environment: Option<tendly_domain::EnvironmentOverrides>,
) -> Result<Session, ApiError> {
    if let Some(values) = &environment {
        crate::environment::validate(values)?;
    }
    if !valid_id(&native_id) {
        return Err(ApiError::bad("Invalid native session ID"));
    }
    let listing = list(state, workspace, &source_id).await?;
    let item = listing
        .items
        .into_iter()
        .find(|s| s.id == native_id)
        .ok_or_else(|| ApiError::missing("Native session in this workspace"))?;
    let source = selected_source(state, &source_id)?;
    let config = crate::paths::canonicalize_async(&source.config_dir)
        .await
        .map_err(|_| ApiError::bad("Native history source unavailable"))?;
    let transcript = query(state, workspace, &source_id, Some(&native_id)).await?;
    let _guard = state.operations.lock().await;
    let source_id = source.id.clone();
    let dir = config.to_string_lossy().into_owned();
    let session = crate::db(state, move |s| {
        s.import_native_session_with_environment(
            workspace,
            item.provider,
            &item.title,
            &source_id,
            &native_id,
            &dir,
            environment,
        )
    })
    .await?.ok_or_else(|| ApiError::conflict("Existing native session has different environment overrides; stop it and edit its environment explicitly"))?;
    let id = session.id;
    crate::db(state, move |s| {
        // Re-importing a session must not duplicate messages or overwrite local turns.
        if s.conversation_page(id, None, 1)?.events.is_empty() {
            for event in transcript.events {
                s.append_conversation_event(id, event)?;
            }
        }
        Ok(())
    })
    .await?;
    crate::conversations::publish_snapshot(state, id).await;
    Ok(session)
}
pub fn resume_spec(
    state: &AppState,
    session: &Session,
    cwd: PathBuf,
) -> Result<tendly_runtime::SpawnSpec, ApiError> {
    let source = selected_source(
        state,
        session
            .native_source_id
            .as_deref()
            .ok_or_else(|| ApiError::bad("Missing native history source"))?,
    )?;
    if source.provider != session.provider {
        return Err(ApiError::bad("Native history provider mismatch"));
    }
    let directory = dunce::canonicalize(&source.config_dir)
        .map_err(|_| ApiError::bad("Original client configuration directory is unavailable"))?;
    if session.native_config_dir.as_deref() != directory.to_str() {
        return Err(ApiError::bad(
            "The original history source changed; load the session again from the intended source",
        ));
    }
    let native_id = session
        .provider_session_id
        .as_ref()
        .filter(|id| valid_id(id))
        .ok_or_else(|| ApiError::bad("Missing native session ID"))?;
    let client = crate::adapters::adapter(session.provider)
        .ok_or_else(|| ApiError::bad("Terminal has no imported history"))?;
    let (program, args, key) = (
        crate::clients::program(&state.state_dir, &session.provider),
        client.resume_args(native_id),
        client.config_key(),
    );
    let config_env = source
        .config_env
        .as_ref()
        .map(|value| {
            value
                .to_str()
                .ok_or_else(|| ApiError::bad("Native configuration path must be valid UTF-8"))
        })
        .transpose()?;
    let (environment, remove) = crate::native_config::launch_environment(key, config_env);
    Ok(tendly_runtime::SpawnSpec {
        program,
        args,
        cwd,
        env: environment,
        env_remove: remove,
    })
}
