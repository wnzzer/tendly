//! The person's ledger list in brief (PERF-UI): what the ticket panel polls
//! every few seconds, without the long text only a requirement's or a
//! ticket's page shows, and without the per-ticket lookups of a requirement
//! that is over.
//!
//! A brief list carries `"brief": true` on each requirement view; the page
//! reads a requirement in full (`GET /api/orchestrator/requirements/{id}`)
//! when it opens it. The full list (no `brief`) is unchanged.
use super::{SharedReads, person_view_with, requirement_view, settling::settle_view};
use crate::{ApiError, AppState, db};
use serde_json::{Value, json};
use std::collections::HashMap;
use tendly_domain::{
    AcceptanceCheck, AcceptanceStatus, Requirement, RequirementStatus, SessionId, Ticket,
    TicketStage,
};

/// Characters kept of a text the rows show one line of (a hover, a badge;
/// the page clips those to 200 too).
const ROW_TEXT: usize = 200;
/// Characters kept of an unmet check's output: the badges match its first lines.
const OUTPUT_TEXT: usize = 600;

pub(super) async fn brief_list(state: &AppState, brain: SessionId) -> Result<Vec<Value>, ApiError> {
    let (requirements, tickets) = db(state, move |store| {
        let requirements = store.requirements_of(brain)?;
        let mut tickets = Vec::with_capacity(requirements.len());
        for requirement in &requirements {
            tickets.push(store.tickets_of(requirement.id)?);
        }
        Ok((requirements, tickets))
    })
    .await?;
    let shared = SharedReads::load(state, brain).await?;
    let mut views = Vec::with_capacity(requirements.len());
    for (requirement, tickets) in requirements.iter().zip(tickets) {
        let mut view = if over(requirement, &tickets) && quiet(state, &tickets).await? {
            cold_view(state, requirement, &tickets, &shared.targets)
        } else {
            person_view_with(state, requirement, &tickets, &shared).await?
        };
        brief(&mut view);
        views.push(view);
    }
    Ok(views)
}

/// Over by the ledger alone: done or cancelled (or every ticket cancelled),
/// and no ticket in a state the panel lists as open.
fn over(requirement: &Requirement, tickets: &[Ticket]) -> bool {
    let finished = match requirement.status {
        RequirementStatus::Done | RequirementStatus::Cancelled => true,
        RequirementStatus::Active => {
            !tickets.is_empty() && tickets.iter().all(|t| t.stage == TicketStage::Cancelled)
        }
        _ => false,
    };
    finished
        && tickets.iter().all(|ticket| {
            matches!(
                ticket.stage,
                TicketStage::Delivered | TicketStage::Cancelled
            ) && settle_view(ticket).is_null()
                && !ticket.acceptance.iter().any(|condition| {
                    condition.check == AcceptanceCheck::Review
                        && (condition.status == AcceptanceStatus::Running
                            || condition
                                .review_retry
                                .as_ref()
                                .is_some_and(|retry| retry.post_delivery))
                })
        })
}

/// No session of these tickets (worker, reviewer, verifier) is in a turn,
/// starting, or asking for an approval: nothing on them can move by itself.
async fn quiet(state: &AppState, tickets: &[Ticket]) -> Result<bool, ApiError> {
    let workers: Vec<SessionId> = tickets.iter().filter_map(|t| t.session_id).collect();
    let mut sessions = workers.clone();
    sessions.extend(
        db(state, move |store| {
            let mut children = Vec::new();
            for worker in workers {
                children.extend(store.agent_children(worker)?);
            }
            Ok(children)
        })
        .await?,
    );
    Ok(sessions.into_iter().all(|session| {
        matches!(
            crate::agent_sessions::activity(state, session),
            "stopped" | "idle"
        )
    }))
}

/// A finished requirement as the panel lists it: the ledger and each worker's
/// state, no reports, notes or reviewer lookups (its page reads those).
fn cold_view(
    state: &AppState,
    requirement: &Requirement,
    tickets: &[Ticket],
    targets: &HashMap<tendly_domain::TicketId, tendly_domain::IntegrationTarget>,
) -> Value {
    let mut view = requirement_view(state, requirement, tickets, targets);
    for (index, ticket) in tickets.iter().enumerate() {
        let entry = &mut view["tickets"][index];
        if let Some(session) = ticket.session_id {
            entry["activity"] = json!(crate::agent_sessions::activity(state, session));
        }
        entry["approvals"] = json!([]);
    }
    view
}

fn clip(value: Option<&mut Value>, chars: usize) {
    if let Some(value) = value
        && let Some(text) = value.as_str()
        && let Some((index, _)) = text.char_indices().nth(chars)
    {
        *value = json!(format!("{}…", &text[..index]));
    }
}

/// A reviewer's verdict keeps its outcome and budget; its text is on the page.
fn brief_note(note: Option<&mut Value>) {
    let Some(note) = note.and_then(Value::as_object_mut) else {
        return;
    };
    clip(note.get_mut("summary"), ROW_TEXT);
    note.remove("issues");
    note.remove("suggestions");
}

/// Only what is there is cut: nothing is added (a missing field stays missing).
fn brief_conditions(conditions: Option<&mut Value>) {
    for condition in conditions
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        let met = condition.get("met").and_then(Value::as_bool) == Some(true);
        clip(
            condition.get_mut("output"),
            if met { ROW_TEXT } else { OUTPUT_TEXT },
        );
        brief_note(condition.get_mut("verifier"));
        let rounds = condition
            .get_mut("review_retry")
            .and_then(|retry| retry.get_mut("rounds"))
            .and_then(Value::as_array_mut);
        for round in rounds.into_iter().flatten() {
            brief_note(Some(round));
        }
    }
}

/// Drops what only a requirement's or a ticket's page shows.
pub(super) fn brief(view: &mut Value) {
    let Some(view) = view.as_object_mut() else {
        return;
    };
    if let Some(requirement) = view.get_mut("requirement") {
        clip(requirement.get_mut("goal"), ROW_TEXT);
        brief_conditions(requirement.get_mut("acceptance"));
    }
    let tickets = view.get_mut("tickets").and_then(Value::as_array_mut);
    for ticket in tickets
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        clip(ticket.get_mut("task"), ROW_TEXT);
        brief_conditions(ticket.get_mut("acceptance"));
        for report in ["last_report", "delivery_report"] {
            if let Some(report) = ticket.get_mut(report).and_then(Value::as_object_mut) {
                report.remove("detail");
            }
        }
        ticket.remove("progress_note");
    }
    view.insert("brief".into(), json!(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_keeps_rows_and_drops_page_text() {
        let long = "x".repeat(5000);
        let mut view = json!({
            "requirement": {"goal": long, "acceptance": [{"output": long}]},
            "tickets": [{
                "task": long, "title": "T",
                "acceptance": [{"output": long, "status": "failed",
                    "verifier": {"summary": long, "issues": [long], "suggestions": [long], "verdict": "fail"},
                    "review_retry": {"rounds": [{"summary": long, "issues": [long], "budget": {"timed_out": true}}]}}],
                "last_report": {"summary": "s", "detail": long},
                "delivery_report": {"summary": "d", "detail": long},
                "progress_note": {"done": long},
            }],
        });
        brief(&mut view);
        assert_eq!(view["brief"], true);
        let ticket = &view["tickets"][0];
        assert_eq!(
            ticket["task"].as_str().unwrap().chars().count(),
            ROW_TEXT + 1
        );
        assert_eq!(ticket["title"], "T");
        let condition = &ticket["acceptance"][0];
        assert_eq!(
            condition["output"].as_str().unwrap().chars().count(),
            OUTPUT_TEXT + 1
        );
        assert_eq!(condition["status"], "failed");
        let mut passed = json!({"requirement": {}, "tickets": [{"acceptance": [{"met": true, "output": long}]}]});
        brief(&mut passed);
        let output = passed["tickets"][0]["acceptance"][0]["output"]
            .as_str()
            .unwrap();
        assert_eq!(output.chars().count(), ROW_TEXT + 1);
        assert_eq!(condition["verifier"]["verdict"], "fail");
        assert!(condition["verifier"].get("issues").is_none());
        assert_eq!(
            condition["review_retry"]["rounds"][0]["budget"]["timed_out"],
            true
        );
        assert!(
            condition["review_retry"]["rounds"][0]
                .get("issues")
                .is_none()
        );
        assert_eq!(ticket["last_report"]["summary"], "s");
        assert!(ticket["last_report"].get("detail").is_none());
        assert!(ticket["delivery_report"].get("detail").is_none());
        assert!(ticket.get("progress_note").is_none());
        assert!(view["requirement"]["goal"].as_str().unwrap().len() < 2000);
        // Short text is left as it is, and multi-byte text is cut on a character.
        let mut short = json!({"tickets": [{"task": "短任务"}], "requirement": {}});
        brief(&mut short);
        assert_eq!(short["tickets"][0]["task"], "短任务");
        let mut wide = json!("界".repeat(ROW_TEXT + 10));
        clip(Some(&mut wide), ROW_TEXT);
        assert!(wide.as_str().unwrap().ends_with('…'));
        // Nothing is added: a missing or null field stays as it was.
        let mut bare =
            json!({"requirement": {}, "tickets": [{"acceptance": [{"review_retry": null}]}]});
        brief(&mut bare);
        assert_eq!(
            bare,
            json!({"brief": true, "requirement": {}, "tickets": [{"acceptance": [{"review_retry": null}]}]})
        );
    }
}
