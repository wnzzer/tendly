//! Putting helpers whose work is over to sleep. A native client does not exit
//! when its turn ends, so a worker whose ticket was delivered, or a reviewer
//! that gave its verdict, would hold one of the native-chat places
//! (crate::conversations::CHAT_LIMIT) until someone stopped it. This stops
//! them once they have been idle for a while, and, when a start would be
//! refused for the limit, first stops the ones idle longest to make room.
//!
//! Only sessions Tendly started for a ticket are touched -- never a brain or a
//! session of the person's own -- and only with a plain stop: the history
//! stays, and the person, the brain (its old `session_id` reopens a delivered
//! ticket's worker) or automatic review repair can resume it at any time.
//! The reason is recorded on the session (`stop_reason`); the brain is not
//! woken for it.

use crate::{AppState, db};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use tendly_domain::{AgentRole, SessionId, Ticket, TicketStage};

/// The default wait before an idle helper whose work is over is stopped.
pub(crate) const DEFAULT_MINUTES: u64 = 15;
/// The longest wait the person may choose (a day); 0 turns stopping off.
pub(crate) const MAX_MINUTES: u64 = 24 * 60;
/// How long the worker of a ticket still running must have been idle before
/// it gives up its place -- and then only to a start the limit would refuse.
const LONG_IDLE_MINUTES: i64 = 120;
/// Why a session may be stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// ① The worker of a delivered or cancelled ticket.
    Finished,
    /// ② A reviewer or verifier whose ticket has nothing more for it.
    Concluded,
    /// ③ The worker of a ticket still running, idle for hours. Only to make
    /// room.
    LongIdle,
}

struct Candidate {
    session: SessionId,
    runtime: std::sync::Arc<crate::conversations::ChatRuntime>,
    since: DateTime<Utc>,
    /// The end of its last turn when it was picked: a later one means it was
    /// used since.
    turn_ended: Option<DateTime<Utc>>,
    kind: Kind,
    ticket: String,
    stage: TicketStage,
}

impl Candidate {
    fn idle_minutes(&self, now: DateTime<Utc>) -> i64 {
        (now - self.since).num_minutes()
    }

    fn reason(&self, now: DateTime<Utc>, room: bool) -> String {
        let minutes = self.idle_minutes(now).max(1);
        let why = match (self.kind, self.stage) {
            (Kind::Finished, TicketStage::Cancelled) => {
                format!("ticket {} was cancelled", self.ticket)
            }
            (Kind::Finished, _) => format!("ticket {} was delivered", self.ticket),
            (Kind::Concluded, _) => format!("its review of {} is concluded", self.ticket),
            (Kind::LongIdle, _) => format!("ticket {} is still running", self.ticket),
        };
        if room {
            format!(
                "Stopped automatically after {minutes} min idle to make room under the native process limit; {why}"
            )
        } else {
            format!("Stopped automatically after {minutes} min idle; {why}")
        }
    }
}

/// The wait the person chose, or None when stopping is off.
fn wait(state: &AppState) -> Option<Duration> {
    let minutes = crate::scheduler::settings(state).idle_stop_minutes;
    (minutes > 0).then(|| Duration::minutes(minutes.min(MAX_MINUTES) as i64))
}

/// What a running, idle session is to Tendly: the kind of helper it is and
/// its ticket. None for anything that is not to be stopped.
async fn classify(state: &AppState, session: SessionId) -> Option<(Kind, Ticket)> {
    let found = db(state, move |store| {
        let role = store.session_role(session)?;
        let (worker, kind) = match role {
            Some(AgentRole::Worker) => (session, None),
            Some(AgentRole::Reviewer | AgentRole::Verifier) => {
                let Some(worker) = store.agent_parent(session)? else {
                    return Ok(None);
                };
                (worker, Some(Kind::Concluded))
            }
            // A brain, or a session of the person's own.
            _ => return Ok(None),
        };
        Ok(store
            .ticket_of_session(worker)?
            .map(|ticket| (kind, ticket)))
    })
    .await
    .ok()
    .flatten()?;
    match found {
        (None, ticket) => match ticket.stage {
            TicketStage::Delivered | TicketStage::Cancelled => Some((Kind::Finished, ticket)),
            TicketStage::Running if ticket.stall.is_none() => Some((Kind::LongIdle, ticket)),
            // Review keeps its worker: automatic repair sends the blockers
            // back to it, and gives up if it is gone.
            _ => None,
        },
        (Some(kind), ticket) => {
            let stage_allows = matches!(
                ticket.stage,
                TicketStage::Review | TicketStage::Delivered | TicketStage::Cancelled
            );
            let answered = ticket.acceptance.iter().any(|condition| {
                condition
                    .verifier
                    .as_ref()
                    .is_some_and(|note| note.session_id == session)
                    || condition.review_retry.as_ref().is_some_and(|retry| {
                        retry.rounds.iter().any(|round| round.session_id == session)
                    })
            });
            (stage_allows
                && answered
                && crate::verifier::review_settled(&ticket)
                && !crate::verifier::has_jobs(session)
                && !crate::orchestrator::ticket_check_running(ticket.id))
            .then_some((kind, ticket))
        }
    }
}

/// Whether a queued message or an active question check still needs this helper.
async fn awaited(state: &AppState, session: SessionId, ticket: uuid::Uuid) -> bool {
    if crate::conversations::has_agent_message(state, session) {
        return true;
    }
    db(state, move |store| {
        Ok(
            store.session_watching(session)?
                || store.has_pending_helper_message(session, ticket)?,
        )
    })
    .await
    .unwrap_or(true)
}

/// Every running, idle helper that may be stopped, idle longest first.
async fn candidates(state: &AppState) -> Vec<Candidate> {
    let mut found = Vec::new();
    for (session, runtime) in state.chats.sessions() {
        let turn_ended = runtime.last_turn_ended();
        let Some(since) = runtime.idle_since(turn_ended) else {
            continue;
        };
        let Some((kind, ticket)) = classify(state, session).await else {
            continue;
        };
        if awaited(state, session, ticket.id).await {
            continue;
        }
        found.push(Candidate {
            session,
            runtime,
            since,
            turn_ended,
            kind,
            ticket: ticket.key.clone(),
            stage: ticket.stage,
        });
    }
    found.sort_by_key(|candidate| candidate.since);
    found
}

/// Stop one, if it is still as idle as when it was picked. The caller holds
/// the operations lock, so nothing starts a turn on it meanwhile.
async fn stop_locked(state: &AppState, candidate: &Candidate, reason: String) -> bool {
    let id = candidate.session;
    let Some((kind, ticket)) = classify(state, id).await else {
        return false;
    };
    // An active dispatch owns the reviewer until it has saved or queued the new round.
    let _review = if kind == Kind::Concluded {
        let Some(dispatch) = crate::verifier::ReviewDispatch::claim(ticket.id) else {
            return false;
        };
        Some(dispatch)
    } else {
        None
    };
    if kind != candidate.kind
        || ticket.stage != candidate.stage
        || awaited(state, id, ticket.id).await
    {
        return false;
    }
    let Some(chat) = state.chats.get(id) else {
        return false;
    };
    // A turn ran, or an approval came, since it was picked.
    if !std::sync::Arc::ptr_eq(&chat, &candidate.runtime)
        || !chat.running()
        || !chat.idle()
        || chat.last_turn_ended() != candidate.turn_ended
    {
        return false;
    }
    if let Err(error) = state.chats.stop(id).await {
        tracing::warn!(session = %id, "could not stop an idle session: {}", error.message);
        return false;
    }
    let recorded = reason.clone();
    if let Err(error) = db(state, move |store| {
        store.set_session_auto_stopped(id, &recorded)
    })
    .await
    {
        tracing::warn!(session = %id, "could not record an automatic stop: {}", error.message);
    }
    tracing::info!(session = %id, ticket = %candidate.ticket, "{reason}");
    true
}

/// How often the scheduler's pass looks: the wait is minutes long, and the
/// pass runs every few seconds.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
static LAST_SWEEP: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// From the scheduler's pass: [`sweep`], at most every [`SWEEP_EVERY`].
pub async fn sweep_due(state: &AppState) {
    {
        let mut last = LAST_SWEEP.lock().expect("idle sweep");
        if last.is_some_and(|at| at.elapsed() < SWEEP_EVERY) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    sweep(state).await;
}

/// Stop each finished helper idle past the wait.
pub async fn sweep(state: &AppState) {
    let Some(wait) = wait(state) else {
        return;
    };
    let now = Utc::now();
    let due: Vec<Candidate> = candidates(state)
        .await
        .into_iter()
        .filter(|c| c.kind != Kind::LongIdle && now - c.since >= wait)
        .collect();
    if due.is_empty() {
        return;
    }
    let _operations = state.operations.lock().await;
    if self::wait(state) != Some(wait) {
        return;
    }
    for candidate in &due {
        stop_locked(state, candidate, candidate.reason(now, false)).await;
    }
}

/// A start the native-chat limit is about to refuse: stop helpers idle
/// longest until there is a place. The caller holds
/// the operations lock. How many it stopped.
pub(crate) async fn make_room_locked(state: &AppState, needed: usize) -> usize {
    let Some(wait) = wait(state).filter(|_| needed > 0) else {
        return 0;
    };
    let now = Utc::now();
    let mut stopped = 0;
    for candidate in candidates(state).await {
        if stopped >= needed {
            break;
        }
        let minimum = match candidate.kind {
            Kind::LongIdle => LONG_IDLE_MINUTES,
            Kind::Finished | Kind::Concluded => wait.num_minutes(),
        };
        if candidate.idle_minutes(now) < minimum {
            continue;
        }
        if stop_locked(state, &candidate, candidate.reason(now, true)).await {
            stopped += 1;
        }
    }
    stopped
}

/// As [`make_room_locked`], for a caller that does not hold the lock.
pub(crate) async fn make_room(state: &AppState) {
    let load = crate::conversations::chat_load(state);
    if load.running < load.limit {
        return;
    }
    let _operations = state.operations.lock().await;
    let load = crate::conversations::chat_load(state);
    make_room_locked(state, (load.running + 1).saturating_sub(load.limit)).await;
}

/// What the slots panel shows of it: the wait, how many finished helpers sit
/// idle now, and how long until the first of them is stopped.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    /// The wait in minutes; 0 when stopping is off.
    pub minutes: u64,
    /// Idle helpers whose work is over, that the wait will stop.
    pub idle: usize,
    /// Seconds until the first of them is stopped; none when there is none
    /// or stopping is off.
    pub next_secs: Option<u64>,
}

pub async fn summary(state: &AppState) -> Summary {
    let minutes = crate::scheduler::settings(state)
        .idle_stop_minutes
        .min(MAX_MINUTES);
    let Some(wait) = wait(state) else {
        return Summary {
            minutes: 0,
            idle: 0,
            next_secs: None,
        };
    };
    let now = Utc::now();
    let finished: Vec<Candidate> = candidates(state)
        .await
        .into_iter()
        .filter(|c| c.kind != Kind::LongIdle)
        .collect();
    let next_secs = finished
        .iter()
        .map(|c| (c.since + wait - now).num_seconds().max(0) as u64)
        .min();
    Summary {
        minutes,
        idle: finished.len(),
        next_secs,
    }
}
