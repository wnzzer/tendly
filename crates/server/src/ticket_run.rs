//! What a ticket's workers are doing and have spent, for its card.
//!
//! Two small reads, both from what the clients already reported:
//!
//! * `run`: while a worker's turn is running, how long it has run and the
//!   *name* of the tool it is in ("Bash", "Command", "File changes"). Never the
//!   command line or any tool input: a tool event's `text` carries those, and
//!   is not read here.
//! * tokens, summed over every worker session the ticket has had -- the current
//!   one and each one a restart replaced -- from the `usage` events the clients
//!   emitted. A session with none (a terminal-mode worker, whose client writes
//!   no structured events) is named as unmeasured; nothing is estimated.
use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{InteractionMode, SessionId, Ticket};

/// Longest tool name shown; a name is a label, not a place to carry input.
const TOOL_NAME_CHARS: usize = 48;
/// How far back the current tool is looked for: a turn's recent events.
const RECENT_EVENTS: usize = 120;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/orchestrator/usage", get(usage))
}

#[derive(Deserialize)]
struct BrainQuery {
    brain_session_id: SessionId,
}

/// Every worker session a ticket has had, current first, none twice.
pub(crate) fn worker_sessions(ticket: &Ticket) -> Vec<SessionId> {
    let mut sessions = Vec::new();
    let mut add = |id: Option<SessionId>| {
        if let Some(id) = id
            && !sessions.contains(&id)
        {
            sessions.push(id);
        }
    };
    add(ticket.session_id);
    for restart in ticket.restarts.iter().rev() {
        add(Some(restart.to_session_id));
        add(restart.from_session_id);
    }
    sessions
}

/// The tool a running turn is inside, by name, from the turn's recent events
/// (oldest first): the latest tool still `running` after the turn began, or
/// none once the turn has ended.
pub(crate) fn current_tool(events: &[Value]) -> Option<String> {
    let mut finished: Vec<&str> = Vec::new();
    for event in events.iter().rev() {
        match event["type"].as_str() {
            Some("turn") => {
                // The newest turn event decides: running, the tool is in it;
                // anything else, the turn is over.
                return None;
            }
            Some("tool") => {
                let id = event["id"].as_str().unwrap_or_default();
                match event["status"].as_str() {
                    Some("running") if !finished.contains(&id) && event["background"] != true => {
                        let name = event["name"].as_str()?.trim();
                        return (!name.is_empty()).then(|| short_name(name));
                    }
                    Some("completed" | "failed") => finished.push(id),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    None
}

fn short_name(name: &str) -> String {
    let first_line = name.lines().next().unwrap_or_default();
    if first_line.chars().count() <= TOOL_NAME_CHARS {
        return first_line.to_owned();
    }
    let mut short: String = first_line.chars().take(TOOL_NAME_CHARS - 1).collect();
    short.push('…');
    short
}

/// `{turn_started_at, tool}` for a ticket's current worker, or null when no
/// turn is running.
pub(crate) async fn run_view(state: &AppState, session: SessionId) -> Value {
    let Some(started) = state
        .chats
        .get(session)
        .and_then(|runtime| runtime.turn_started_at())
    else {
        return Value::Null;
    };
    let events = db(state, move |store| {
        Ok(store
            .conversation_page(session, None, RECENT_EVENTS)?
            .events)
    })
    .await
    .unwrap_or_default();
    json!({ "turn_started_at": started, "tool": current_tool(&events) })
}

/// One ticket's tokens, summed over its worker sessions.
pub(crate) async fn ticket_tokens(state: &AppState, ticket: &Ticket) -> Result<Value, ApiError> {
    let sessions = worker_sessions(ticket);
    let wanted = sessions.clone();
    let (totals, records) = db(state, move |store| {
        let totals = store.session_token_usage(&wanted)?;
        let mut records = Vec::new();
        for id in &wanted {
            if let Some(session) = store.get_session(*id)? {
                records.push(session);
            }
        }
        Ok((totals, records))
    })
    .await?;
    let (mut input, mut output, mut cached, mut measured) = (0u64, 0u64, 0u64, 0u64);
    let mut unmeasured = Vec::new();
    for session in &records {
        match totals.get(&session.id) {
            Some(spent) => {
                measured += 1;
                input += spent.input;
                output += spent.output;
                cached += spent.cached;
            }
            None => unmeasured.push(json!({
                "session_id": session.id,
                "provider": session.provider,
                // A terminal worker's client writes no structured events, so
                // there is nothing to read; a structured one has simply not
                // reported a finished turn yet.
                "reason": if session.interaction_mode == InteractionMode::Pty {
                    "terminal_session"
                } else {
                    "no_turn_reported"
                },
            })),
        }
    }
    Ok(json!({
        "available": measured > 0,
        "input": input,
        "output": output,
        "cached": cached,
        "total": input + output,
        "sessions": records.len(),
        "measured_sessions": measured,
        "unmeasured": unmeasured,
    }))
}

/// Tokens by ticket, for a brain's requirements.
async fn usage(
    State(state): State<AppState>,
    Query(query): Query<BrainQuery>,
) -> Result<Json<Value>, ApiError> {
    let brain = query.brain_session_id;
    let requirements = db(&state, move |store| store.requirements_of(brain)).await?;
    let mut tickets = serde_json::Map::new();
    for requirement in requirements {
        let id = requirement.id;
        for ticket in db(&state, move |store| store.tickets_of(id)).await? {
            if worker_sessions(&ticket).is_empty() {
                continue;
            }
            tickets.insert(ticket.id.to_string(), ticket_tokens(&state, &ticket).await?);
        }
    }
    Ok(Json(json!({ "tickets": tickets })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, name: &str, status: &str) -> Value {
        json!({"type":"tool","id":id,"name":name,"status":status,"text":"rm -rf secret --token=abc"})
    }

    #[test]
    fn the_current_tool_is_the_latest_one_still_running_and_only_its_name() {
        let events = vec![
            json!({"type":"turn","id":"t","status":"running"}),
            tool("a", "Edit", "running"),
            tool("a", "Edit", "completed"),
            tool("b", "Bash", "running"),
        ];
        assert_eq!(current_tool(&events).as_deref(), Some("Bash"));
        // Everything that finished is skipped, running ones that did not.
        let events = vec![
            json!({"type":"turn","id":"t","status":"running"}),
            tool("a", "Edit", "running"),
            tool("b", "Bash", "running"),
            tool("b", "Bash", "completed"),
        ];
        assert_eq!(current_tool(&events).as_deref(), Some("Edit"));
    }

    #[test]
    fn no_tool_is_current_between_turns_or_when_all_have_finished() {
        let events = vec![
            json!({"type":"turn","id":"t","status":"running"}),
            tool("a", "Bash", "running"),
            json!({"type":"turn","id":"t","status":"completed"}),
        ];
        assert_eq!(current_tool(&events), None);
        let events = vec![
            json!({"type":"turn","id":"t","status":"running"}),
            tool("a", "Bash", "running"),
            tool("a", "Bash", "failed"),
        ];
        assert_eq!(current_tool(&events), None);
    }

    #[test]
    fn a_long_or_multiline_name_is_cut_to_a_label() {
        let events = vec![tool(
            "a",
            &format!("mcp / {}\nsecond line", "x".repeat(80)),
            "running",
        )];
        let name = current_tool(&events).unwrap();
        assert_eq!(name.chars().count(), TOOL_NAME_CHARS);
        assert!(name.ends_with('…') && !name.contains('\n'));
    }
}
