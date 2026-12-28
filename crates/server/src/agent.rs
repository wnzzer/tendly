//! Tools an agent can use to see and configure Tendly.
//!
//! An agent reaches these through `tendly mcp`, a stdio MCP server that
//! only relays (mcp.rs). Everything that matters happens here: which tools
//! exist, who is calling, and what each caller may do. Keeping it on the
//! server means there is one place to check and one place to change.
//!
//! Callers identify themselves with a bearer token. A session Tendly
//! launches gets its own token, issued at launch and good only while that
//! session's process is running, so a call is known to come from it. Any other caller that
//! passes the server's normal authentication -- `tendly mcp` in a terminal
//! outside Tendly -- is `External`. The token says who is asking; it is not
//! what protects anything sensitive. That is the confirmation a person gives
//! in the browser, which no token can skip.
use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, header},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tendly_domain::{Session, SessionId};
use tendly_persistence::{SessionPage, SessionQuery};

/// Who is calling a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Session(SessionId),
    External,
    /// A machine paired with this one, calling through `/api/peer/call` (peers.rs).
    Peer(uuid::Uuid),
}

#[derive(Clone, Default)]
pub struct AgentRegistry {
    tokens: Arc<Mutex<HashMap<String, SessionId>>>,
    /// Sessions the person has let start other sessions (agent_sessions.rs),
    /// until the server restarts.
    spawners: Arc<Mutex<std::collections::HashSet<SessionId>>>,
}

impl AgentRegistry {
    /// A fresh token for a session about to launch. Any earlier one for the
    /// same session is revoked: only the process being started holds a key.
    pub fn issue(&self, session: SessionId) -> String {
        let token = format!(
            "adk_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut tokens = self.tokens.lock().expect("agent tokens");
        tokens.retain(|_, owner| *owner != session);
        tokens.insert(token.clone(), session);
        token
    }
    pub fn may_spawn(&self, session: SessionId) -> bool {
        self.spawners.lock().expect("spawners").contains(&session)
    }
    pub fn allow_spawning(&self, session: SessionId) {
        self.spawners.lock().expect("spawners").insert(session);
    }
    fn session_for(&self, token: &str) -> Option<SessionId> {
        self.tokens
            .lock()
            .expect("agent tokens")
            .get(token)
            .copied()
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

/// Whether a session has a process running now, in either interface. A token
/// outlives nothing: once its process has ended it identifies no one.
pub(crate) fn live(state: &AppState, session: SessionId) -> bool {
    state.chats.get(session).is_some_and(|chat| chat.running())
        || state
            .runtime
            .get(&session.to_string())
            .is_some_and(|runtime| runtime.running())
}

fn session_caller(state: &AppState, headers: &HeaderMap) -> Option<SessionId> {
    bearer(headers)
        .and_then(|token| state.agents.session_for(token))
        .filter(|session| live(state, *session))
}

/// A request carrying a live session's agent token. The guard lets these
/// through to `/api/agent/` only, and nowhere else.
pub fn is_agent_request(state: &AppState, headers: &HeaderMap) -> bool {
    session_caller(state, headers).is_some()
}

fn caller(state: &AppState, headers: &HeaderMap) -> Caller {
    session_caller(state, headers).map_or(Caller::External, Caller::Session)
}

/// What a session's process needs to reach these tools: where the server is
/// and its own token. Set in its environment at every launch.
pub fn launch_environment(state: &AppState, session: SessionId) -> [(String, String); 3] {
    [
        ("TENDLY_URL".into(), state.security.local_url()),
        ("TENDLY_AGENT_TOKEN".into(), state.agents.issue(session)),
        ("TENDLY_SESSION_ID".into(), session.to_string()),
    ]
}

/// Give a launch Tendly's tools, unless the person turned them off.
///
/// Only through this launch's flags: the person's own client configuration
/// (`~/.claude`, `~/.codex`, or a host configuration a profile points at) is
/// never written. Claude reads a small private file named by `--mcp-config`,
/// and the tools are allowed up front, because what needs the person's word
/// is asked in Tendly itself. Codex takes the same as `-c` overrides.
/// A terminal gets the environment only.
pub fn equip(
    state: &AppState,
    session: &Session,
    spec: &mut tendly_runtime::SpawnSpec,
) -> Result<(), ApiError> {
    if !tools_enabled(state, session.id) {
        return Ok(());
    }
    let identity = launch_environment(state, session.id);
    for (key, value) in &identity {
        spec.env_remove.retain(|removed| removed != key);
        spec.env.insert(key.clone(), value.clone());
    }
    if session.provider == tendly_domain::ProviderKind::Terminal {
        return Ok(());
    }
    let program = std::env::current_exe()
        .map_err(ApiError::internal)?
        .to_string_lossy()
        .into_owned();
    if let Some(client) = crate::adapters::adapter(session.provider) {
        client.equip_tools(state, session.id, &program, &identity, &mut spec.args)?;
        if let Some(role) = role_of_launch(state, session.id) {
            let mut prompt = crate::agent_roles::preamble(role).to_owned();
            if role == tendly_domain::AgentRole::Brain {
                prompt.push_str(
                    &crate::notes::instructions(&state.store, session.id)
                        .map_err(ApiError::internal)?,
                );
            }
            client.equip_role(role, &prompt, &mut spec.args);
        }
    }
    Ok(())
}

fn role_of_launch(state: &AppState, session: SessionId) -> Option<tendly_domain::AgentRole> {
    state.store.session_role(session).ok().flatten()
}

/// Whether a session's launches carry the tools: its own choice, else the
/// preference for every session.
fn tools_enabled(state: &AppState, session: SessionId) -> bool {
    // A role is worked through these tools: a worker without them could not
    // report.
    if role_of_launch(state, session).is_some() {
        return true;
    }
    state
        .store
        .session_agent_tools(session)
        .ok()
        .flatten()
        .unwrap_or_else(|| crate::preferences::load_blocking(state).agent_tools())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/agent/tools", get(list_tools))
        .route("/api/agent/call", post(call_tool))
        // Deliberately outside /api/agent/: a session's own token cannot
        // switch its tools on or off.
        .route(
            "/api/sessions/{id}/agent-tools",
            get(session_tools).put(set_session_tools),
        )
}

async fn session_tools_view(state: &AppState, id: SessionId) -> Result<Json<Value>, ApiError> {
    let choice = db(state, move |s| s.session_agent_tools(id)).await?;
    let default = crate::preferences::load(state).await?.agent_tools();
    Ok(Json(
        json!({ "choice": choice, "default": default, "enabled": choice.unwrap_or(default) }),
    ))
}

async fn session_tools(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<SessionId>,
) -> Result<Json<Value>, ApiError> {
    db(&state, move |s| s.get_session(id))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))?;
    session_tools_view(&state, id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionToolsInput {
    /// `true` or `false` for this session, `null` to follow the preference.
    choice: Option<bool>,
}

async fn set_session_tools(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<SessionId>,
    Json(input): Json<SessionToolsInput>,
) -> Result<Json<Value>, ApiError> {
    if !db(&state, move |s| s.set_session_agent_tools(id, input.choice)).await? {
        return Err(ApiError::missing("Session"));
    }
    session_tools_view(&state, id).await
}

/// What the MCP server hands the model at connection time.
pub const INSTRUCTIONS: &str = "\
Tendly is the workspace this agent may be running in: a local web app that runs Claude Code, Codex, Pi, Gemini and terminals side by side, with workspaces, Git worktrees and endpoint profiles. These tools let you inspect it and, where the person allows, configure it.

- Start with tendly_status to learn which session, workspace and endpoint you are.
- tendly_list shows workspaces, sessions (titles and status only, never conversations; 20 per page, with status, query, since and a cursor to continue), endpoint profiles with what is left on each (balance, quota), and installed clients.
- A tool answer is capped at 32 KiB, or 512 KiB when you asked for the full text (tendly_ticket fields, tendly_status include_sessions, a list page you sized). One over the cap comes back marked `truncated` with the start of it and the call that reads the rest: ask for what you need, not for everything.
- tendly_balance configures custom endpoint balances with a reviewed JS script, or reads/tests/refreshes a saved balance. Money keeps its original currency; percentage means remaining.
- tendly_endpoint creates, changes, tests or imports endpoint profiles. To set up an API endpoint, call create with the provider, URL and model: the person confirms in the Tendly window and types the key there. Then call test to check it works.
- Never ask the person to paste an API key into the conversation, and never put one in a tool argument. Tendly collects keys in its own window.
- tendly_preferences sets what new sessions start with, and the light or dark theme of the interface and its terminals; tendly_workspace adds a directory as a workspace.
- tendly_spawn starts another Claude Code, Codex, Pi or Gemini session with a self-contained task, optionally on its own branch, for independent work worth doing in parallel. Follow it with tendly_session (wait, result, message). You can only follow sessions you started, and a session you start cannot start more.
- tendly_show opens a file at a line, your Git changes, or a session in the person's Tendly window: use it to point at what you changed instead of describing where it is.
- tendly_usage reports the quota your official account last reported.
- tendly_canvas lists the tabs open on the canvas and closes some or all of them. Closing a tab never ends a session, except a temporary one.
- tendly_machines lists other machines running Tendly that this one is paired with. Give tendly_list, tendly_spawn or tendly_session a `machine` to run that call there: to run tests on a Linux box, say, or to use another machine's quota. A session there works in that machine's copy of the workspace, so commit and push what it must see, or describe it in the prompt.
- Changes that matter are confirmed by the person in the Tendly window, and a call waits up to 5 minutes for that answer. If they decline, do not retry the same change unasked.";

pub(crate) fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({ "name": name, "description": description, "inputSchema": schema })
}

pub fn tools() -> Vec<Value> {
    let mut tools = vec![
        tool(
            "tendly_status",
            "Who you are in Tendly: the calling session, its workspace, its directory and branch, how many other sessions share that directory (the three most recent, named), its endpoint profile and model, and the Tendly version. This is the first call of most turns: keep it small and ask for the whole session list only when it matters.",
            json!({
                "type": "object",
                "properties": {
                    "include_sessions": { "type": "boolean", "description": "Name every other session in this directory, not only the three most recent. Default false: shared_count says how many there are." },
                    "full": { "type": "boolean", "description": "The same as include_sessions." }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "tendly_list",
            "List Tendly workspaces, sessions (metadata only, one page at a time with status, query, since and a cursor), endpoint profiles, or installed agent clients. Endpoint entries include offered models, reasoning levels and the catalog fetch time.",
            json!({
                "type": "object",
                "properties": {
                    "what": { "type": "string", "enum": ["workspaces", "sessions", "endpoints", "clients"], "description": "endpoints includes the quota reserve, per-window remaining quota and reset times. Below-reserve endpoints wait before dispatching new workers."  },
                    "workspace_id": { "type": "string", "description": "Only with what=sessions: limit to one workspace." },
                    "include_archived": { "type": "boolean", "description": "Only with what=sessions. Default false." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Only with what=sessions: rows in this page. Default 20, at most 200." },
                    "cursor": { "type": "string", "description": "Only with what=sessions: the cursor from the last answer's next, to continue from there." },
                    "offset": { "type": "integer", "minimum": 0, "description": "Only with what=sessions: rows to skip; the same as a cursor, for a caller counting pages itself." },
                    "status": { "type": "string", "enum": ["starting", "running", "waiting", "stopped", "failed"], "description": "Only with what=sessions: only sessions in this state." },
                    "query": { "type": "string", "description": "Only with what=sessions: only sessions whose title or last line contains this, in any case." },
                    "since": { "type": "string", "description": "Only with what=sessions: only sessions created at or after this: a date like 2026-12-01, or an RFC 3339 time." }
                },
                "required": ["what"],
                "additionalProperties": false
            }),
        ),
    ];
    tools.push(crate::balances::tool());
    tools.extend(crate::agent_config::tools());
    tools.extend(crate::agent_sessions::tools());
    tools.extend(crate::agent_canvas::tools());
    tools.push(crate::peers::tool());
    // These run on another paired machine when the call names one.
    for tool in &mut tools {
        if matches!(
            tool["name"].as_str(),
            Some("tendly_list" | "tendly_spawn" | "tendly_session")
        ) {
            tool["inputSchema"]["properties"]["machine"] = crate::peers::machine_property();
            if tool["name"] == "tendly_spawn" {
                tool["inputSchema"]["properties"]["workspace"] = json!({ "type": "string", "description": "Only with machine: the workspace there, by name or id." });
            }
        }
    }
    tools
}

/// The tools and instructions for whoever is asking: a session with a role
/// in supervised work gets that role's (agent_roles.rs).
async fn list_tools(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let caller = caller(&state, &headers);
    let role = crate::agent_roles::role_of(&state, caller).await?;
    let mut instructions = crate::agent_roles::instructions_for(role).to_owned();
    if role == Some(tendly_domain::AgentRole::Worker)
        && let Caller::Session(id) = caller
        && let Some(ticket) = db(&state, move |store| store.ticket_of_session(id)).await?
    {
        instructions.push_str("\n\n");
        instructions.push_str(&crate::ticket_git::worker_policy(&ticket));
    } else if let Caller::Session(id) = caller
        && let Some(run) = db(&state, move |store| store.remote_run_of_session(id)).await?
    {
        instructions.push_str("\n\n");
        instructions.push_str(&crate::remote_runs::worker_policy(&run));
    }
    Ok(Json(json!({
        "instructions": instructions,
        "tools": crate::agent_roles::tools_for(role, tools()),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallInput {
    name: String,
    #[serde(default)]
    arguments: Value,
}

/// The most text one tool result carries. What a result costs is paid twice:
/// once in the turn that makes the call, and again in every turn that keeps
/// the transcript. A result bigger than this is not worth its price.
pub(crate) const RESULT_BYTES: usize = 32 * 1024;
/// The most a result carries when the caller asked for the full text: the
/// parts `tendly_ticket get` names with `fields`, a whole status, a list page
/// it sized itself. That is what it asked for, so it is not cut at the
/// everyday limit; the cap only stops one call from filling the window.
pub(crate) const RESULT_BYTES_FULL: usize = 512 * 1024;

/// The MCP `tools/call` result shape. A tool that fails is still a successful
/// HTTP exchange: the model reads the error and can try something else.
///
/// One cap for every tool, so no single answer can bury the conversation. A
/// result over it comes back as a marked, partial preview with the way to
/// read the rest (agent-tools.md), never as a quietly shorter answer.
fn result(name: &str, arguments: &Value, outcome: Result<Value, ApiError>) -> Json<Value> {
    Json(match outcome {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            let limit = if asks_for_full(name, arguments) {
                RESULT_BYTES_FULL
            } else {
                RESULT_BYTES
            };
            let text = if text.len() <= limit {
                text
            } else {
                serde_json::to_string_pretty(&clipped(name, &text, limit)).unwrap_or_default()
            };
            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false
            })
        }
        Err(error) => {
            // An error has no second call that fetches its rest, so it is
            // only cut when it is absurd, and says so.
            let message = if error.message.len() > RESULT_BYTES {
                format!(
                    "{}… (the error message was cut at {RESULT_BYTES} bytes)",
                    prefix(&error.message, RESULT_BYTES)
                )
            } else {
                error.message
            };
            json!({
                "content": [{ "type": "text", "text": message }],
                "isError": true
            })
        }
    })
}

/// Whether the caller said it wants everything: the fields it named, the
/// whole session list, or a page it sized and placed itself. Those answers
/// are not cut at the everyday limit.
fn asks_for_full(name: &str, arguments: &Value) -> bool {
    let flag = |key: &str| arguments.get(key).and_then(Value::as_bool) == Some(true);
    let given = |key: &str| arguments.get(key).is_some_and(|value| !value.is_null());
    match name {
        "tendly_ticket" => arguments
            .get("fields")
            .and_then(Value::as_array)
            .is_some_and(|fields| !fields.is_empty()),
        "tendly_status" => flag("include_sessions") || flag("full"),
        "tendly_list" => given("limit") || given("cursor") || given("offset"),
        "tendly_session" => flag("full_reply") || given("offset"),
        "tendly_review_diff" => given("offset"),
        _ => flag("full"),
    }
}

fn json_bytes(value: &Value) -> usize {
    serde_json::to_string_pretty(value).map_or(0, |text| text.len())
}

/// The longest start of `text` that is at most `bytes` long and does not cut
/// a character in two.
fn prefix(text: &str, bytes: usize) -> &str {
    if text.len() <= bytes {
        return text;
    }
    let end = text
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= bytes)
        .last()
        .unwrap_or(0);
    &text[..end]
}

/// What a caller gets instead of an answer too big for one turn: the start of
/// it, marked as partial, and how to read the rest in the call that needs it.
fn clipped(name: &str, text: &str, limit: usize) -> Value {
    let mut budget = (limit / 2).max(1024);
    loop {
        let value = json!({
            "truncated": true,
            "tool": name,
            "bytes": text.len(),
            "limit_bytes": limit,
            "preview": prefix(text, budget),
            "preview_is_partial": "The start of the JSON answer, cut mid-value. Read nothing here as a whole field or a whole report: call again for the part you need.",
            "continue": continuation(name),
        });
        if json_bytes(&value) <= limit || budget <= 1024 {
            return value;
        }
        budget /= 2;
    }
}

/// The call that reads what a truncation left out, per tool.
fn continuation(name: &str) -> &'static str {
    match name {
        "tendly_ticket" => {
            "tendly_ticket action get with one ticket_id and fields: [\"task\"], [\"acceptance_output\"], [\"report\"] or [\"details\"] reads one part at a time; pass the next from the answer for the following page."
        }
        "tendly_list" => {
            "tendly_list with a smaller limit, or with the cursor from its next, reads the rest a page at a time; what=sessions also filters by workspace_id, status, query and since."
        }
        "tendly_status" => {
            "tendly_status without include_sessions is the summary (session, directory, branch, shared_count), which is all a call needs to stay out of other sessions' way."
        }
        "tendly_session" => {
            "tendly_session action result or wait with one id returns a bounded reply; full_reply: true returns the whole of that one reply."
        }
        "tendly_review_diff" => {
            "tendly_review_diff with the next_offset from its last answer reads the rest of the diff."
        }
        _ => {
            "Call again for a narrower part of it: one object at a time, or the offset and next its answer gave."
        }
    }
}

async fn call_tool(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CallInput>,
) -> Json<Value> {
    let caller = caller(&state, &headers);
    let arguments = if input.arguments.is_null() {
        json!({})
    } else {
        input.arguments
    };
    let name = input.name.as_str();
    match crate::agent_roles::role_of(&state, caller).await {
        Ok(role) if !crate::agent_roles::allowed(role, &input.name) => {
            return result(
                name,
                &arguments,
                Err(ApiError::bad(format!(
                    "{} is not available to this session",
                    input.name
                ))),
            );
        }
        Ok(_) => {}
        Err(error) => return result(name, &arguments, Err(error)),
    }
    if text(&arguments, "machine").is_some()
        && matches!(
            input.name.as_str(),
            "tendly_list" | "tendly_spawn" | "tendly_session"
        )
    {
        return result(
            name,
            &arguments,
            crate::peers::forward(&state, caller, &input.name, &arguments).await,
        );
    }
    let outcome = match input.name.as_str() {
        "tendly_machines" => crate::peers::machines(&state).await,
        "tendly_status" => status(&state, caller, &arguments).await,
        "tendly_list" => list(&state, caller, &arguments).await,
        "tendly_balance" => crate::balances::call(&state, caller, &arguments).await,
        "tendly_endpoint" => crate::agent_config::endpoint(&state, caller, &arguments).await,
        "tendly_preferences" => crate::agent_config::preferences(&state, caller, &arguments).await,
        "tendly_workspace" => crate::agent_config::workspace(&state, caller, &arguments).await,
        "tendly_spawn" => crate::agent_sessions::spawn(&state, caller, &arguments).await,
        "tendly_session" => crate::agent_sessions::session(&state, caller, &arguments).await,
        "tendly_show" => crate::agent_sessions::show(&state, caller, &arguments).await,
        "tendly_usage" => crate::agent_sessions::usage(&state, caller).await,
        "tendly_canvas" => crate::agent_canvas::canvas(&state, caller, &arguments).await,
        "tendly_report" => crate::agent_roles::report(&state, caller, &arguments).await,
        "tendly_ticket" => crate::orchestrator::call(&state, caller, &arguments).await,
        "tendly_worktree" => crate::worktree_cleanup::call(&state, caller, &arguments).await,
        "tendly_note" => crate::notes::call(&state, caller, &arguments).await,
        "tendly_review_diff" => crate::verifier::read_diff(&state, caller, &arguments).await,
        "tendly_verdict" => crate::verifier::call(&state, caller, &arguments).await,
        other => Err(ApiError::bad(format!("Unknown Tendly tool {other:?}"))),
    };
    // Whether it asked for full text decides the cap, so the arguments are
    // still here to read.
    result(name, &arguments, outcome)
}

pub(crate) fn text<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

async fn session_of(state: &AppState, caller: Caller) -> Result<Option<Session>, ApiError> {
    match caller {
        Caller::External | Caller::Peer(_) => Ok(None),
        Caller::Session(id) => db(state, move |store| store.get_session(id)).await,
    }
}

/// How a profile's key is set, without saying what it is.
fn key_state(state_dir: &std::path::Path, reference: Option<&str>) -> &'static str {
    match reference.and_then(|value| value.strip_prefix("env:")) {
        None => "none",
        Some(name) if std::env::var(name).is_ok_and(|value| !value.is_empty()) => "environment",
        Some(name) if crate::secrets::resolve(state_dir, name).is_some() => "saved",
        Some(_) => "missing",
    }
}

pub(crate) fn endpoint_view(
    state_dir: &std::path::Path,
    profile: &tendly_domain::EndpointProfile,
) -> Value {
    json!({
        "id": profile.id,
        "name": profile.name,
        "provider": profile.provider,
        "endpoint_url": profile.endpoint_url,
        "model": profile.model,
        "effort": profile.effort,
        "permission_mode": profile.permission_mode,
        "proxy_url": profile.proxy_url,
        "key": key_state(state_dir, profile.secret_ref.as_deref()),
        "host_configuration": profile.native_config.is_some(),
        "enabled": profile.enabled_at(chrono::Utc::now()),
        "disabled": profile.disabled_at(chrono::Utc::now()),
        "environment": environment_view(state_dir, &profile.environment),
        "context_windows": crate::model_limits::endpoint_windows(state_dir, profile.id),
        // A limit its own setup puts on Claude Code: its environment, or its
        // host configuration's settings.json (that one key). A session uses
        // the smallest of this, its window and the model's published one.
        "context_limit": crate::model_limits::setup_window(Some(profile), None),
    })
}

/// A profile's environment as agents see it: a secret only as whether it is
/// set, never its value or where it is kept.
pub(crate) fn environment_view(
    state_dir: &std::path::Path,
    environment: &tendly_domain::EnvironmentOverrides,
) -> Value {
    use tendly_domain::EnvironmentValue;
    environment
        .iter()
        .map(|(key, value)| {
            let view = match value {
                EnvironmentValue::Literal { value } => json!({ "kind": "literal", "value": value }),
                EnvironmentValue::SecretRef { reference } => json!({
                    "kind": "secret",
                    "set": matches!(key_state(state_dir, Some(reference)), "environment" | "saved"),
                }),
                EnvironmentValue::Unset => json!({ "kind": "unset" }),
                EnvironmentValue::MainModel => json!({ "kind": "main_model" }),
                EnvironmentValue::MainModelContext => json!({ "kind": "main_model_context" }),
            };
            (key.clone(), view)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub(crate) fn session_view(session: &Session) -> Value {
    json!({
        "id": session.id,
        "title": session.title,
        "provider": session.provider,
        "status": session.status,
        "workspace_id": session.workspace_id,
        "temporary": session.ephemeral,
        "archived": session.archived_at.is_some(),
        "branch": session.checkout_branch,
    })
}

/// The most sessions sharing a directory that `tendly_status` names unless
/// the caller asks for them all: the count is what a session needs to stay
/// out of another's way, and the list is a cost on every call.
const SHARED_SESSIONS: usize = 3;

/// Where a session works and who else works there: what it must know before
/// it switches a branch or rewrites history in that directory.
async fn checkout_view(
    state: &AppState,
    session: &Session,
    workspace: &tendly_domain::Workspace,
    include_sessions: bool,
) -> Result<Value, ApiError> {
    let directory = session
        .checkout_path
        .clone()
        .unwrap_or_else(|| workspace.root_path.clone());
    let branch = match &session.checkout_path {
        Some(_) => session.checkout_branch.clone(),
        None => crate::workspace_io::git_branches(std::path::Path::new(&workspace.root_path))
            .await
            .ok()
            .and_then(|listed| listed.current),
    };
    let (id, place, workspace_id) = (
        session.id,
        session.checkout_path.clone(),
        session.workspace_id,
    );
    let sharing: Vec<Value> = db(state, move |store| store.list_sessions(Some(workspace_id)))
        .await?
        .into_iter()
        .filter(|other| {
            other.id != id && other.archived_at.is_none() && other.checkout_path == place
        })
        .map(|other| json!({ "id": other.id, "title": other.title, "status": other.status }))
        .collect();
    // Most recently created first, as list_sessions orders them.
    let shared_count = sharing.len();
    let listed = if include_sessions {
        shared_count
    } else {
        shared_count.min(SHARED_SESSIONS)
    };
    let shared_with: Vec<Value> = sharing.into_iter().take(listed).collect();
    let ticket = db(state, move |store| store.ticket_of_session(id)).await?;
    let run = db(state, move |store| store.remote_run_of_session(id)).await?;
    let note = match (&session.checkout_base, shared_count == 0, ticket.as_ref()) {
        _ if run.is_some() => run.as_ref().map(crate::remote_runs::worker_policy).unwrap_or_default(),
        (Some(_), _, Some(ticket)) if !ticket.push_to.is_empty() => crate::ticket_git::worker_policy(ticket),
        (Some(base), _, _) => format!(
            "An isolated task: this worktree and branch are yours alone, started from {base}. Commit your work here; the person reviews it and merges it into {base}."
        ),
        (None, false, _) => "Other sessions work in this same directory and see every change you make. Do not switch branches, stash or rewrite history here.".to_owned(),
        (None, true, _) => "No other session works in this directory now.".to_owned(),
    };
    let mut view = json!({
        "directory": directory,
        "worktree": session.checkout_path.is_some(),
        "branch": branch,
        "isolated_from": session.checkout_base,
        "shared_count": shared_count,
        "shared_with": shared_with,
        "note": note,
    });
    if shared_count > listed {
        view["shared_more"] = json!({
            "count": shared_count - listed,
            "hint": "The three most recent are listed. Call tendly_status with include_sessions: true when you need the others; the note above is what decides whether you may switch this branch.",
        });
    }
    Ok(view)
}

async fn status(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let include_sessions = ["include_sessions", "full"]
        .iter()
        .any(|key| arguments.get(*key).and_then(Value::as_bool) == Some(true));
    let session = session_of(state, caller).await?;
    let you = match &session {
        None => {
            json!({ "kind": "external", "note": "Not a session Tendly launched; session-specific tools are unavailable." })
        }
        Some(session)
            if crate::agent_roles::role_of(state, caller).await?
                == Some(tendly_domain::AgentRole::Brain) =>
        {
            let mut view = session_view(session);
            if let Some(fields) = view.as_object_mut() {
                fields.remove("workspace_id");
                fields.remove("branch");
            }
            json!({
                "kind": "session",
                "session": view,
                "working_directory": crate::checkouts::session_cwd(state, session).await?,
                "endpoint": session.endpoint_snapshot.as_ref().map(|profile| endpoint_view(&state.state_dir, profile)),
            })
        }
        Some(session) => {
            let workspace_id = session.workspace_id;
            let workspace = db(state, move |store| store.get_workspace(workspace_id)).await?;
            let checkout = match &workspace {
                Some(workspace) => {
                    checkout_view(state, session, workspace, include_sessions).await?
                }
                None => Value::Null,
            };
            json!({
                "kind": "session",
                "session": session_view(session),
                "workspace": workspace.map(|w| json!({ "id": w.id, "name": w.name, "root_path": w.root_path })),
                "working_directory": session.checkout_path,
                "checkout": checkout,
                "endpoint": session.endpoint_snapshot.as_ref().map(|profile| endpoint_view(&state.state_dir, profile)),
            })
        }
    };
    let mut result = json!({ "tendly": { "version": env!("CARGO_PKG_VERSION") }, "you": you });
    if crate::agent_roles::role_of(state, caller).await? == Some(tendly_domain::AgentRole::Brain) {
        let settings = crate::scheduler::configured_settings(state).await?;
        result["scheduler"] = json!({
            "slots": settings.slots,
            "per_requirement": settings.per_requirement,
            "per_endpoint": settings.per_endpoint,
            "account_soft_limit": settings.account_soft_limit,
            "native_chat_limit": settings.native_chat_limit,
            "quota_reserve_percent": settings.quota_reserve_percent,
            "slots_in_use": crate::slots::InUse::new(
                crate::slots::holders(state).await?,
                &crate::remote_runs::working(state).await?,
                false,
            ),
        });
    }
    Ok(result)
}

pub(crate) async fn list(
    state: &AppState,
    _caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    match text(arguments, "what") {
        Some("workspaces") => {
            let workspaces = db(state, |store| store.list_workspaces()).await?;
            Ok(json!(
                workspaces
                    .iter()
                    .map(|w| json!({ "id": w.id, "name": w.name, "root_path": w.root_path }))
                    .collect::<Vec<_>>()
            ))
        }
        Some("sessions") => session_list(state, arguments).await,
        Some("endpoints") => {
            let profiles = db(state, |store| store.list_endpoint_profiles()).await?;
            // What is left on each, so a caller can choose among them in one
            // read: a custom balance's last reading, and an official
            // account's last reported quota.
            let axum::Json(accounts) =
                crate::accounts::list(axum::extract::State(state.clone())).await?;
            let mut listed = Vec::with_capacity(profiles.len());
            let judged = crate::endpoint_usability::all(state, &profiles).await?;
            let choices = futures_util::future::join_all(profiles.iter().map(|profile| async {
                if judged
                    .get(&profile.id)
                    .is_some_and(|usability| usability.usable())
                {
                    Some(crate::ticket_models::options(state, profile).await)
                } else {
                    None
                }
            }))
            .await;
            for (profile, choices) in profiles.iter().zip(choices) {
                let mut view = endpoint_view(&state.state_dir, profile);
                // Whether it can start a session now: a ticket or a spawn on
                // one that cannot is refused or held (endpoint_usability.rs).
                if let Some(usability) = judged.get(&profile.id) {
                    // The catalog fetched above may have just rejected it.
                    let usability =
                        crate::endpoint_usability::Usability(usability.0.or_else(|| {
                            crate::endpoint_usability::health_reason(state, profile, None)
                        }));
                    let fields = usability.fields();
                    view["usable"] = fields["usable"].clone();
                    view["reason"] = fields["reason"].clone();
                    view["reason_text"] = usability.0.map_or(Value::Null, |reason| {
                        json!(crate::endpoint_usability::explain(profile, reason))
                    });
                }
                view["efforts"] = json!(
                    choices
                        .as_ref()
                        .map_or_else(Vec::new, crate::ticket_models::Options::available_efforts)
                );
                let choices = json!(choices);
                view["models"] = choices.get("models").cloned().unwrap_or_else(|| json!([]));
                view["default_model"] = choices["default_model"].clone();
                view["models_fetched_at"] = choices["fetched_at"].clone();
                view["catalog_error"] = choices["catalog_error"].clone();
                for said in ["codex_fast_unstated", "codex_fast_unread"] {
                    if choices[said] == true {
                        view[said] = json!(true);
                    }
                }
                view["balance"] = crate::balances::summary(state, profile.id).await?;
                view["quota"] = accounts
                    .iter()
                    .find(|account| account.profile_id == profile.id)
                    .map_or(Value::Null, crate::accounts::quota_summary);
                let reserve = crate::quota_reserve::assess(
                    state,
                    profile,
                    &crate::scheduler::settings(state),
                    false,
                )
                .await?;
                view["below_reserve"] = json!(reserve.below_reserve);
                view["quota_reserve"] = json!(reserve);
                listed.push(view);
            }
            Ok(json!(listed))
        }
        Some("clients") => {
            let mut clients = Vec::new();
            for client in crate::adapters::all() {
                if let Some(view) = crate::clients::view(state, client.kind()).await {
                    clients.push(json!({ "provider": view.provider, "installed": view.installed, "version": view.version }));
                }
            }
            Ok(json!(clients))
        }
        _ => Err(ApiError::bad(
            "what must be workspaces, sessions, endpoints or clients",
        )),
    }
}

/// The most sessions one `tendly_list sessions` answer holds unless the caller
/// asks for more: a listing is a fixed cost on the call that makes it.
const SESSIONS_PAGE: usize = 20;
/// The most one page may hold. Beyond this the answer is another call with the
/// `next` this one returns, not one bigger answer.
const SESSIONS_MAX_PAGE: usize = 200;
/// A title search longer than this is not a title search.
const SESSIONS_QUERY: usize = 200;

/// `tendly_list what=sessions`: one page of session metadata, filtered by
/// workspace, state, title or time, with the count it was drawn from so a
/// caller can tell a short answer from the end of the list.
async fn session_list(state: &AppState, arguments: &Value) -> Result<Value, ApiError> {
    let workspace = text(arguments, "workspace_id")
        .map(|value| {
            value
                .parse::<tendly_domain::WorkspaceId>()
                .map_err(|_| ApiError::bad("workspace_id is not a workspace id"))
        })
        .transpose()?;
    let include_archived = arguments
        .get("include_archived")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = match arguments.get("limit") {
        Some(value) if !value.is_null() => {
            let limit = value
                .as_u64()
                .ok_or_else(|| ApiError::bad("limit is a whole number of sessions"))?
                as usize;
            if limit == 0 || limit > SESSIONS_MAX_PAGE {
                return Err(ApiError::bad(format!(
                    "limit is between 1 and {SESSIONS_MAX_PAGE}; the next in each answer continues past it"
                )));
            }
            limit
        }
        _ => SESSIONS_PAGE,
    };
    let offset = page_offset(arguments)?;
    let status = text(arguments, "status").map(session_status).transpose()?;
    let matching = text(arguments, "query").map(str::to_owned);
    if let Some(query) = &matching
        && query.chars().count() > SESSIONS_QUERY
    {
        return Err(ApiError::bad(format!(
            "query is a title search of at most {SESSIONS_QUERY} characters"
        )));
    }
    let since = text(arguments, "since").map(since_time).transpose()?;
    let filter = SessionQuery {
        workspace,
        include_archived,
        status: status.clone(),
        matching: matching.clone(),
        since,
        limit: Some(limit),
        offset,
    };
    let SessionPage { sessions, total } =
        db(state, move |store| store.query_sessions(&filter)).await?;
    let count = sessions.len();
    let has_more = offset + count < total;
    let mut view = json!({
        "sessions": sessions.iter().map(session_view).collect::<Vec<_>>(),
        "count": count,
        "total": total,
        "has_more": has_more,
    });
    if has_more {
        // The whole next call, so continuing costs no thinking.
        let mut next = json!({
            "what": "sessions",
            "cursor": (offset + count).to_string(),
            "limit": limit,
        });
        if let Some(workspace) = workspace {
            next["workspace_id"] = json!(workspace);
        }
        if include_archived {
            next["include_archived"] = json!(true);
        }
        if let Some(status) = &status {
            next["status"] = json!(status);
        }
        if let Some(query) = &matching {
            next["query"] = json!(query);
        }
        if let Some(since) = since {
            next["since"] = json!(since.to_rfc3339());
        }
        view["next"] = next;
    }
    Ok(view)
}

/// Where a page starts: the `cursor` from the last answer, else an `offset`.
pub(crate) fn page_offset(arguments: &Value) -> Result<usize, ApiError> {
    if let Some(cursor) = text(arguments, "cursor") {
        return cursor.parse().map_err(|_| {
            ApiError::bad("cursor is not one; pass the cursor from a last answer's next")
        });
    }
    match arguments.get("offset") {
        Some(value) if !value.is_null() => value
            .as_u64()
            .map(|offset| offset as usize)
            .ok_or_else(|| ApiError::bad("offset is a whole number of sessions")),
        _ => Ok(0),
    }
}

fn session_status(name: &str) -> Result<tendly_domain::SessionStatus, ApiError> {
    serde_json::from_value(json!(name))
        .map_err(|_| ApiError::bad("status is starting, running, waiting, stopped or failed"))
}

fn since_time(value: &str) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    if let Ok(time) = chrono::DateTime::parse_from_rfc3339(value) {
        return Ok(time.with_timezone(&chrono::Utc));
    }
    if let Ok(day) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Ok(day.and_hms_opt(0, 0, 0).expect("midnight").and_utc());
    }
    Err(ApiError::bad(
        "since is a date like 2026-12-01, or an RFC 3339 time",
    ))
}
