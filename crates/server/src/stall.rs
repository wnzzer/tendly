//! Workers that stop on their own (docs/super-agent.md, "Worker 中断"): the
//! endpoint ran out of quota, limited the rate or refused the account, the
//! client failed a turn, or its process ended. A ticket whose worker stopped
//! that way is marked stalled. The scheduler can replace a worker after
//! an endpoint failure. When intervention is needed, a `blocked` report
//! informs the person and brain. An endpoint out of service receives no new
//! tickets until it recovers.
//!
//! What the client said is read from structured signals first (a failed turn,
//! the error events the bridges emit), and only then from the words of its
//! last reply, by the rules in [`crate::failure`].

use crate::failure::{classify, classify_reply};
use crate::orchestrator::CHANGES;
use crate::{ApiError, AppState, db};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tendly_domain::{ReportState, SessionId, SessionStatus, Stall, StallKind, TicketStage};
use tendly_persistence::NewReport;
use uuid::Uuid;

/// How long an endpoint is held when it did not say when it recovers.
fn default_hold(kind: StallKind) -> chrono::Duration {
    match kind {
        StallKind::Quota => chrono::Duration::hours(1),
        StallKind::RateLimit => chrono::Duration::minutes(5),
        _ => chrono::Duration::minutes(30),
    }
}

/// "3h51m", "45m", "30s", "2d3h": how long, for a person.
pub fn short(duration: chrono::Duration) -> String {
    let total = duration.num_seconds().max(0);
    let (days, hours, minutes, seconds) = (
        total / 86_400,
        total % 86_400 / 3_600,
        total % 3_600 / 60,
        total % 60,
    );
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h{m}m"),
        (d, h, _) => format!("{d}d{h}h"),
    }
}

/// Why a worker stopped, as read from its turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnosis {
    pub kind: StallKind,
    /// What the client said, clipped.
    pub said: String,
    pub resets_in: Option<chrono::Duration>,
}

const SAID_LIMIT: usize = 600;

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= SAID_LIMIT {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(SAID_LIMIT).collect();
    clipped.push('…');
    clipped
}

/// Why a turn that ended with `status` stopped the worker, if it did: by
/// the client's errors first, a failed turn next, and its reply last. A
/// completed turn whose words say nothing is not a stall.
pub fn diagnose(status: &str, errors: &[String], reply: Option<&str>) -> Option<Diagnosis> {
    if status == "interrupted" {
        return None;
    }
    for error in errors.iter().rev() {
        if let Some((kind, resets_in)) = classify(error) {
            return Some(Diagnosis {
                kind,
                said: clip(error),
                resets_in,
            });
        }
    }
    if let Some(reply) = reply
        && let Some((kind, resets_in)) = classify_reply(reply)
    {
        return Some(Diagnosis {
            kind,
            said: clip(reply),
            resets_in,
        });
    }
    (status == "failed").then(|| Diagnosis {
        kind: StallKind::Failed,
        said: clip(
            errors
                .last()
                .map(String::as_str)
                .or(reply)
                .unwrap_or("The client failed the turn."),
        ),
        resets_in: None,
    })
}

/// The errors and the last reply of a session's latest turn, from its
/// stored conversation.
async fn last_turn(
    state: &AppState,
    session: SessionId,
) -> Result<(Vec<String>, Option<String>), ApiError> {
    let events = db(state, move |store| {
        store.conversation_page(session, None, 400)
    })
    .await?
    .events;
    let start = events
        .iter()
        .rposition(|event| event["type"] == "turn" && event["status"] == "running")
        .map_or(0, |at| at + 1);
    let mut errors = Vec::new();
    // The last reply: its finished text, or its pieces, joined.
    let mut reply: Option<(String, String, bool)> = None;
    for event in &events[start..] {
        match event["type"].as_str() {
            Some("error") => {
                if let Some(message) = event["message"].as_str() {
                    errors.push(message.to_owned());
                }
            }
            Some("message") if event["role"] == "assistant" => {
                let id = event["id"].as_str().unwrap_or_default().to_owned();
                let text = event["text"].as_str().unwrap_or_default();
                let delta = event["delta"] == Value::Bool(true);
                match &mut reply {
                    Some((current, joined, finished)) if *current == id => {
                        if !delta {
                            *joined = text.to_owned();
                            *finished = true;
                        } else if !*finished {
                            joined.push_str(text);
                        }
                    }
                    _ => reply = Some((id, text.to_owned(), !delta)),
                }
            }
            _ => {}
        }
    }
    Ok((errors, reply.map(|(_, text, _)| text)))
}

/// An endpoint that gets no new tickets until `until`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hold {
    pub endpoint_id: Uuid,
    pub kind: StallKind,
    pub reason: String,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

static HOLDS: Mutex<Option<HashMap<Uuid, Hold>>> = Mutex::new(None);

fn holds_map<T>(use_it: impl FnOnce(&mut HashMap<Uuid, Hold>) -> T) -> T {
    let mut guard = HOLDS.lock().expect("endpoint holds");
    let all = guard.get_or_insert_with(HashMap::new);
    let now = Utc::now();
    all.retain(|_, hold| hold.until > now);
    use_it(all)
}

/// Hold an endpoint until `until`, or keep the later of two holds.
pub fn hold(endpoint_id: Uuid, kind: StallKind, reason: String, until: DateTime<Utc>) {
    holds_map(|all| {
        if all
            .get(&endpoint_id)
            .is_some_and(|held| held.until >= until)
        {
            return;
        }
        all.insert(
            endpoint_id,
            Hold {
                endpoint_id,
                kind,
                reason,
                since: Utc::now(),
                until,
            },
        );
    });
}

/// The hold on an endpoint, while it lasts.
pub fn held(endpoint_id: Uuid) -> Option<Hold> {
    holds_map(|all| all.get(&endpoint_id).cloned())
}

/// Every endpoint held now.
pub fn holds() -> Vec<Hold> {
    let mut all = holds_map(|all| all.values().cloned().collect::<Vec<_>>());
    all.sort_by_key(|hold| hold.until);
    all
}

/// The endpoint works again: send it tickets. True when it was held.
pub fn release(endpoint_id: Uuid) -> bool {
    let released = holds_map(|all| all.remove(&endpoint_id).is_some());
    if released {
        crate::scheduler::wake();
    }
    released
}

/// A worker's turn ended. Says whether it stopped the worker, so the caller
/// does not also remind it to report: a worker out of quota cannot.
pub async fn turn_ended(state: &AppState, session: SessionId, status: &str) -> bool {
    if status == "interrupted" {
        return false;
    }
    let (errors, reply) = match last_turn(state, session).await {
        Ok(turn) => turn,
        Err(error) => {
            tracing::warn!(session = %session, "could not read a worker's turn: {}", error.message);
            return false;
        }
    };
    let diagnosis = diagnose(status, &errors, reply.as_deref());
    let stopped = diagnosis.is_some();
    // Recorded from a task of its own: the ledger's lock is not taken inside
    // the event that ended the turn.
    let state = state.clone();
    let recorded: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(
        async move {
            let outcome = match diagnosis {
                Some(diagnosis) => stalled(&state, session, diagnosis).await.map(|_| ()),
                None => recovered(&state, session).await,
            };
            if let Err(error) = outcome {
                tracing::warn!(session = %session, "could not note a stopped worker: {}", error.message);
            }
        },
    );
    tokio::spawn(recorded);
    stopped
}

async fn has_dangling_turn(state: &AppState, session: SessionId) -> Result<bool, ApiError> {
    let page = db(state, move |store| {
        store.conversation_page(session, None, 200)
    })
    .await?;
    Ok(page
        .events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn")
        .is_some_and(|turn| turn["status"] == "running"))
}

/// A worker's client process ended by itself, or failed: unless something
/// already explained it, its ticket is held up.
pub async fn exited(state: &AppState, session: SessionId, failure: Option<String>) {
    let outcome = async {
        let Some(ticket) = db(state, move |store| store.ticket_of_session(session)).await? else {
            return Ok(false);
        };
        if ticket.stage != TicketStage::Running || ticket.stall.is_some() {
            return Ok(false);
        }
        let diagnosis = failure
            .as_deref()
            .and_then(|said| diagnose("failed", &[said.to_owned()], None))
            .filter(|diagnosis| diagnosis.kind != StallKind::Failed)
            .unwrap_or(Diagnosis {
                kind: StallKind::Exited,
                said: clip(failure.as_deref().unwrap_or("The client process ended.")),
                resets_in: None,
            });
        // The watchdog can recover an interrupted turn once. Keep explicit
        // quota/auth diagnoses on the ordinary stall path.
        if diagnosis.kind == StallKind::Exited && has_dangling_turn(state, session).await? {
            return Ok(false);
        }
        stalled(state, session, diagnosis).await
    }
    .await;
    if let Err(error) = outcome {
        tracing::warn!(session = %session, "could not note a worker that exited: {}", error.message);
    }
}

/// Sessions the sweep has looked at and found nothing to say about.
static SWEPT: Mutex<Option<HashSet<SessionId>>> = Mutex::new(None);

/// Running tickets whose worker is not running and whose last turn failed --
/// it stopped before Tendly could see why, or while Tendly was down -- are
/// held up too. Each such session is looked at once.
pub async fn sweep(state: &AppState) -> Result<(), ApiError> {
    let running = db(state, |store| store.tickets_in_stage(TicketStage::Running)).await?;
    for ticket in running {
        let Some(session) = ticket.session_id else {
            continue;
        };
        if ticket.stall.is_some()
            || crate::agent::live(state, session)
            || SWEPT
                .lock()
                .expect("swept")
                .get_or_insert_with(HashSet::new)
                .contains(&session)
        {
            continue;
        }
        let Some(record) = db(state, move |store| store.get_session(session)).await? else {
            continue;
        };
        if record.stop_reason.is_some()
            || !matches!(
                record.status,
                SessionStatus::Stopped | SessionStatus::Failed
            )
        {
            continue;
        }
        if has_dangling_turn(state, session).await? {
            continue;
        }
        let turn = db(state, move |store| store.last_worker_turn(session)).await?;
        let diagnosis = match (&turn, record.status) {
            (Some(turn), _) if turn.status == "failed" || turn.status == "completed" => {
                let (errors, reply) = last_turn(state, session).await?;
                diagnose(&turn.status, &errors, reply.as_deref())
            }
            (_, SessionStatus::Failed) => Some(Diagnosis {
                kind: StallKind::Exited,
                said: clip(
                    record
                        .error
                        .as_deref()
                        .unwrap_or("The client failed to start."),
                ),
                resets_in: None,
            }),
            _ => None,
        };
        SWEPT
            .lock()
            .expect("swept")
            .get_or_insert_with(HashSet::new)
            .insert(session);
        if let Some(diagnosis) = diagnosis {
            stalled(state, session, diagnosis).await?;
        }
    }
    Ok(())
}

/// The endpoint's name for the person, or its client's.
async fn endpoint_name(
    state: &AppState,
    endpoint: Option<Uuid>,
    provider: tendly_domain::ProviderKind,
) -> Result<String, ApiError> {
    let Some(id) = endpoint else {
        return Ok(provider.label().to_owned());
    };
    Ok(db(state, move |store| store.get_endpoint_profile(id))
        .await?
        .map(|profile| profile.name)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| provider.label().to_owned()))
}

/// One line for the person: what stopped and when it may work again.
fn reason(kind: StallKind, name: &str, resets_in: Option<chrono::Duration>, said: &str) -> String {
    let when = resets_in.map(short);
    match (kind, when) {
        (StallKind::Quota, Some(when)) => format!("{name} 额度用尽，{when} 后重置"),
        (StallKind::Quota, None) => format!("{name} 额度用尽"),
        (StallKind::RateLimit, Some(when)) => format!("{name} 被限流，{when} 后可再试"),
        (StallKind::RateLimit, None) => format!("{name} 被限流"),
        (StallKind::Auth, _) => format!("{name} 认证失败，需要重新登录或换 key"),
        (StallKind::Failed, _) => format!("{name} 回合失败：{}", first_line(said)),
        (StallKind::Exited, _) => format!("{name} 进程已退出：{}", first_line(said)),
        (StallKind::NoProgress, _) => said.to_owned(),
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(text)
        .trim();
    if line.chars().count() <= 120 {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(120).collect();
    cut.push('…');
    cut
}

/// Record an endpoint outage for both worker dispatch and review.
pub(crate) async fn hold_failure(
    state: &AppState,
    endpoint: Uuid,
    kind: StallKind,
    resets_in: Option<chrono::Duration>,
    name: &str,
) {
    let until = Utc::now() + resets_in.unwrap_or_else(|| default_hold(kind));
    let message = reason(kind, name, resets_in, "");
    hold(endpoint, kind, message.clone(), until);
    crate::endpoint_routing::record(state, endpoint, Some(message), Some(until)).await;
}

/// Hold up this worker. Endpoint failures give the scheduler the first chance
/// to replace it. Other failures immediately need the brain's attention.
pub async fn stalled(
    state: &AppState,
    session: SessionId,
    diagnosis: Diagnosis,
) -> Result<bool, ApiError> {
    let Some(record) = db(state, move |store| store.get_session(session)).await? else {
        return Ok(false);
    };
    let endpoint = record.endpoint_profile_id;
    let name = endpoint_name(state, endpoint, record.provider).await?;
    let now = Utc::now();
    let reason = reason(diagnosis.kind, &name, diagnosis.resets_in, &diagnosis.said);
    let _change = CHANGES.lock().await;
    let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await? else {
        return Ok(false);
    };
    if ticket.stage != TicketStage::Running || ticket.stall.is_some() {
        return Ok(false);
    }
    let pending_failover = diagnosis.kind.holds_endpoint()
        && ticket
            .routing
            .fallback_endpoints
            .as_ref()
            .is_none_or(|ids| !ids.is_empty());
    let stall = Stall {
        kind: diagnosis.kind,
        reason,
        detail: Some(diagnosis.said),
        session_id: session,
        endpoint_id: endpoint,
        resets_at: diagnosis.resets_in.map(|left| now + left),
        since: now,
        pending_failover,
    };
    if diagnosis.kind.holds_endpoint()
        && let Some(endpoint) = endpoint
    {
        hold_failure(state, endpoint, diagnosis.kind, diagnosis.resets_in, &name).await;
    }
    ticket.stall = Some(stall);
    ticket.updated_at = now;
    save_stall(state, ticket, "").await?;
    crate::scheduler::wake();
    Ok(true)
}

/// The watchdog found a worker that makes no progress and could not get it
/// going in place: hold the ticket up with the failover pending, so the
/// scheduler restarts it, on its own endpoint or the next one, exactly as it
/// does after an endpoint failure. False when the ticket moved on meanwhile.
pub(crate) async fn no_progress(
    state: &AppState,
    ticket: &tendly_domain::Ticket,
    session: SessionId,
    reason: &str,
) -> Result<bool, ApiError> {
    let _change = CHANGES.lock().await;
    let mut current = crate::orchestrator::ticket_record(state, ticket.id).await?;
    if current.stage != TicketStage::Running
        || current.session_id != Some(session)
        || current.stall.is_some()
    {
        return Ok(false);
    }
    current.stall = Some(Stall {
        kind: StallKind::NoProgress,
        reason: reason.to_owned(),
        detail: Some(
            "The watchdog saw no progress; Tendly restarts the ticket in the same checkout.".into(),
        ),
        session_id: session,
        endpoint_id: current.endpoint_id,
        resets_at: None,
        since: Utc::now(),
        pending_failover: true,
    });
    current.updated_at = Utc::now();
    save_stall(state, current, "").await?;
    Ok(true)
}

async fn save_stall(
    state: &AppState,
    ticket: tendly_domain::Ticket,
    explanation: &str,
) -> Result<(), ApiError> {
    let explanation = explanation.to_owned();
    db(state, move |store| {
        let report = ticket.stall.as_ref().filter(|stall| !stall.pending_failover);
        let detail = report.map(|stall| format!(
            "Noted by Tendly. The client said: {}\n{explanation}\nRestart the ticket on another client or endpoint (tendly_ticket restart), keeping its worktree; or wait and message the worker.",
            stall.detail.as_deref().unwrap_or(&stall.reason)
        ));
        store.save_worker_stall(&ticket, report.map(|stall| NewReport {
            state: ReportState::Blocked,
            summary: &stall.reason,
            detail: detail.as_deref(),
            question: None,
        }))
    }).await
}

pub(crate) async fn publish_blocked(
    state: &AppState,
    expected: &tendly_domain::Ticket,
    explanation: &str,
) -> Result<(), ApiError> {
    let _change = CHANGES.lock().await;
    let mut ticket = crate::orchestrator::ticket_record(state, expected.id).await?;
    if ticket.stage != TicketStage::Running || ticket.stall != expected.stall {
        return Ok(());
    }
    if let Some(stall) = &mut ticket.stall
        && stall.pending_failover
    {
        stall.pending_failover = false;
        ticket.updated_at = Utc::now();
        save_stall(state, ticket, explanation).await?;
    }
    Ok(())
}

/// A normal turn that started after the incident demonstrates recovery.
async fn recovered(state: &AppState, session: SessionId) -> Result<(), ApiError> {
    let (record, turn) = db(state, move |store| {
        Ok((
            store.get_session(session)?,
            store.last_worker_turn(session)?,
        ))
    })
    .await?;
    {
        let _change = CHANGES.lock().await;
        if let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await?
            && let Some(stall) = &ticket.stall
        {
            if turn
                .as_ref()
                .is_none_or(|turn| turn.started_at <= stall.since)
            {
                return Ok(());
            }
            ticket.stall = None;
            ticket.updated_at = Utc::now();
            db(state, move |store| store.update_ticket(&ticket)).await?;
        }
    }
    if let Some(endpoint) = record.and_then(|record| record.endpoint_profile_id) {
        if let Some(hold) = held(endpoint)
            && turn
                .as_ref()
                .is_none_or(|turn| turn.started_at <= hold.since)
        {
            return Ok(());
        }
        release(endpoint);
        crate::endpoint_routing::record(state, endpoint, None, None).await;
    }
    Ok(())
}

/// The worker works again: forget why its ticket was held up.
pub async fn clear(state: &AppState, session: SessionId) -> Result<(), ApiError> {
    let _change = CHANGES.lock().await;
    if let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await?
        && ticket.stall.is_some()
    {
        ticket.stall = None;
        ticket.updated_at = Utc::now();
        db(state, move |store| store.update_ticket(&ticket)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quota_reply_stalls_and_an_ordinary_one_does_not() {
        let reply = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 3h51m26s.";
        let found = diagnose("completed", &[], Some(reply)).unwrap();
        assert_eq!(found.kind, StallKind::Quota);
        assert_eq!(short(found.resets_in.unwrap()), "3h51m");
        assert!(diagnose("completed", &[], Some("All tests pass.")).is_none());
        assert!(diagnose("interrupted", &["boom".into()], None).is_none());
    }

    #[test]
    fn a_failed_turn_is_a_stall_with_what_the_client_said() {
        let found = diagnose("failed", &["The model crashed".into()], Some("partial")).unwrap();
        assert_eq!(found.kind, StallKind::Failed);
        assert_eq!(found.said, "The model crashed");
        let found = diagnose("failed", &[], None).unwrap();
        assert_eq!(found.kind, StallKind::Failed);
        // An error with limit words says more than the failure itself.
        let found = diagnose("failed", &["Error: Too Many Requests".into()], None).unwrap();
        assert_eq!(found.kind, StallKind::RateLimit);
    }
}
