//! Sessions with a part in supervised work: a worker that does one piece of
//! it and reports, or the brain that plans it and hands it out.
//!
//! A role decides which of Tendly's own tools a session gets and what the MCP
//! server tells it about its part. The same mechanism serves every client:
//! each reads the server's tools and instructions when it connects, so a
//! client with no way to add to its system prompt (Gemini) is still told.
//! The role is read when the session connects and again on every call, so a
//! tool a role does not list cannot be called either. It changes only while
//! the session is stopped, so the two never disagree.
use crate::agent::{Caller, text, tool};
use crate::{ApiError, AppState, db};
use axum::{Json, Router, extract::State, routing::get};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{AgentRole, ReportState, SessionId};
use tendly_persistence::NewReport;

/// The tools each role gets. An ordinary session gets every tool but these
/// roles' own.
const WORKER_TOOLS: [&str; 3] = ["tendly_status", "tendly_report", "tendly_usage"];
/// The brain chooses where work runs, so it also reads and keeps up endpoints
/// and their balances. A change to either is still the person's to confirm.
const BRAIN_TOOLS: [&str; 6] = [
    "tendly_status",
    "tendly_list",
    "tendly_session",
    "tendly_usage",
    "tendly_balance",
    "tendly_endpoint",
];
/// Tools only a role gets.
const ROLE_TOOLS: [&str; 1] = ["tendly_report"];

const SUMMARY_LIMIT: usize = 500;
const DETAIL_LIMIT: usize = 20_000;
const QUESTION_LIMIT: usize = 2_000;
/// The most reports one read returns.
const REPORTS_LIMIT: usize = 200;

pub const WORKER_INSTRUCTIONS: &str = "\
You are a worker in work Tendly supervises: you were given one piece of it, and the person (and a coordinating session) follow it through your reports, not through your replies.

- Call tendly_report whenever how your work stands changes, and always before you end a turn. Use `progress` for news along the way; `ready` when it is done and ready for review, saying what changed and how you checked it; `waiting` with a `question` when you need the person's answer to go on; `blocked` when you cannot go on without something you do not have; `failed` when you tried and could not do it; `no_action` when there was nothing to do.
- Keep `summary` to a sentence or two. Put the rest (files, commands you ran and their results) in `detail`.
- Do only the work you were given. Work you find outside it goes in a report, not into your changes.
- tendly_status tells you your directory and branch. Commit your work there; do not switch branches, make worktrees or rewrite history.
- Never ask the person to paste an API key into the conversation.";

pub const BRAIN_INSTRUCTIONS: &str = "\
You are the coordinating session of work Tendly supervises: you plan the work and hand it out to worker sessions, and you do none of it yourself. Workers run as separate sessions the person can open at any time.

- tendly_status tells you which session and workspace you are; tendly_list shows workspaces and sessions (titles and status only).
- tendly_session follows sessions you started: their results and reports, and a message to one of them.
- Choose where each piece of work runs by what is left: tendly_list with what=endpoints shows every endpoint with its last balance and an official account's quota. Refresh one with tendly_balance query before relying on a stale reading. Prefer endpoints with room; do not send work to one that is empty or failing.
- tendly_endpoint and tendly_balance configure can set up or fix an endpoint or its balance query; the person confirms each change in the Tendly window.
- Keep what you hold short: summaries and ids. Read details when you need them, not before.
- Never ask the person to paste an API key into the conversation.";

/// What a launch adds to the client's own system prompt, where it has a
/// flag for that. Short: the MCP instructions carry the rest.
pub fn preamble(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Worker => {
            "You are a worker in work Tendly supervises. Follow the instructions of Tendly's MCP server (tendly), and report with tendly_report whenever how your work stands changes and before every turn ends."
        }
        AgentRole::Brain => {
            "You are the coordinating session of work Tendly supervises: you plan the work and hand it to worker sessions, and you do not edit files or run commands yourself. Follow the instructions of Tendly's MCP server (tendly)."
        }
    }
}

/// The built-in tools a brain keeps where the client can name them: enough
/// to read the code it plans for, nothing that changes it.
pub const BRAIN_READ_TOOLS: &str = "Read,Grep,Glob";

pub fn allowed(role: Option<AgentRole>, name: &str) -> bool {
    match role {
        None => !ROLE_TOOLS.contains(&name),
        Some(AgentRole::Worker) => WORKER_TOOLS.contains(&name),
        Some(AgentRole::Brain) => BRAIN_TOOLS.contains(&name),
    }
}

/// The tools a session with this role is offered, from every tool there is.
pub fn tools_for(role: Option<AgentRole>, mut every: Vec<Value>) -> Vec<Value> {
    every.push(report_tool());
    every.retain(|tool| {
        tool["name"]
            .as_str()
            .is_some_and(|name| allowed(role, name))
    });
    every
}

pub fn instructions_for(role: Option<AgentRole>) -> &'static str {
    match role {
        None => crate::agent::INSTRUCTIONS,
        Some(AgentRole::Worker) => WORKER_INSTRUCTIONS,
        Some(AgentRole::Brain) => BRAIN_INSTRUCTIONS,
    }
}

/// The caller's role: none for anyone but a session Tendly launched.
pub async fn role_of(state: &AppState, caller: Caller) -> Result<Option<AgentRole>, ApiError> {
    match caller {
        Caller::Session(id) => db(state, move |store| store.session_role(id)).await,
        Caller::External | Caller::Peer(_) => Ok(None),
    }
}

fn report_tool() -> Value {
    tool(
        "tendly_report",
        "Say how your work stands. Call it whenever that changes, and before you end a turn.",
        json!({
            "type": "object",
            "properties": {
                "state": { "type": "string", "enum": ReportState::ALL.map(|state| state.as_str()) },
                "summary": { "type": "string", "description": "A sentence or two." },
                "detail": { "type": "string", "description": "Files, commands run and their results, decisions made." },
                "question": { "type": "string", "description": "Only with state waiting: what you need the person to answer." }
            },
            "required": ["state", "summary"],
            "additionalProperties": false
        }),
    )
}

fn bounded<'a>(arguments: &'a Value, key: &str, limit: usize) -> Result<Option<&'a str>, ApiError> {
    match text(arguments, key) {
        Some(value) if value.chars().count() > limit => Err(ApiError::bad(format!(
            "{key} is longer than {limit} characters"
        ))),
        value => Ok(value),
    }
}

pub async fn report(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let Caller::Session(session) = caller else {
        return Err(ApiError::bad("Only a session Tendly launched can report"));
    };
    let report_state = text(arguments, "state")
        .and_then(ReportState::parse)
        .ok_or_else(|| {
            ApiError::bad(format!(
                "state must be one of {}",
                ReportState::ALL.map(|state| state.as_str()).join(", ")
            ))
        })?;
    let summary = bounded(arguments, "summary", SUMMARY_LIMIT)?
        .ok_or_else(|| ApiError::bad("summary is required"))?;
    let detail = bounded(arguments, "detail", DETAIL_LIMIT)?;
    let question = bounded(arguments, "question", QUESTION_LIMIT)?;
    if question.is_some() && report_state != ReportState::Waiting {
        return Err(ApiError::bad("A question goes with state waiting"));
    }
    let (summary, detail, question) = (
        summary.to_owned(),
        detail.map(str::to_owned),
        question.map(str::to_owned),
    );
    let stored = db(state, move |store| {
        store.add_report(
            session,
            NewReport {
                state: report_state,
                summary: &summary,
                detail: detail.as_deref(),
                question: question.as_deref(),
            },
        )
    })
    .await?;
    Ok(json!({ "recorded": stored.id, "state": stored.state }))
}

pub fn routes() -> Router<AppState> {
    // Outside /api/agent/: a session's own token can neither change its role
    // nor read reports.
    Router::new()
        .route("/api/sessions/{id}/role", get(get_role).put(set_role))
        .route("/api/sessions/{id}/reports", get(list_reports))
}

async fn existing(state: &AppState, id: SessionId) -> Result<(), ApiError> {
    db(state, move |store| store.get_session(id))
        .await?
        .map(|_| ())
        .ok_or_else(|| ApiError::missing("Session"))
}

async fn get_role(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<SessionId>,
) -> Result<Json<Value>, ApiError> {
    existing(&state, id).await?;
    let role = db(&state, move |store| store.session_role(id)).await?;
    Ok(Json(json!({ "role": role })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleInput {
    /// `worker` or `brain`, or `null` for an ordinary session.
    role: Option<AgentRole>,
}

async fn set_role(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<SessionId>,
    Json(input): Json<RoleInput>,
) -> Result<Json<Value>, ApiError> {
    existing(&state, id).await?;
    // Its tools and instructions were handed over when it connected.
    if crate::agent::live(&state, id) {
        return Err(ApiError::conflict(
            "Stop the session before changing its role",
        ));
    }
    let role = input.role;
    if let Some(role) = role {
        let session = db(&state, move |store| store.get_session(id))
            .await?
            .ok_or_else(|| ApiError::missing("Session"))?;
        let client = crate::adapters::adapter(session.provider);
        if client.is_none() {
            return Err(ApiError::bad("Only an agent session can have a role"));
        }
        if role == AgentRole::Brain && !client.is_some_and(|client| client.can_coordinate()) {
            return Err(ApiError::bad(format!(
                "{} cannot be the brain: its own tools cannot be taken away. Use Claude Code or Codex.",
                session.provider.label()
            )));
        }
    }
    db(&state, move |store| store.set_session_role(id, role)).await?;
    Ok(Json(json!({ "role": role })))
}

async fn list_reports(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<SessionId>,
) -> Result<Json<Value>, ApiError> {
    existing(&state, id).await?;
    let reports = db(&state, move |store| store.reports(id, REPORTS_LIMIT)).await?;
    Ok(Json(json!({ "reports": reports })))
}
