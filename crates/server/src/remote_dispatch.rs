//! Tickets of this machine that another paired one runs. This machine keeps
//! the ticket, accepts the work and reviews it; the other one only runs the
//! worker (`remote_runs`), and everything is asked for from here.
//!
//! - `place` sends a queued ticket out: it checks the other machine, makes the
//!   local worktree the result will go to, sends the code that is missing there
//!   and starts the run under an id written down before.
//! - `follow` asks how each run stands, takes its reports into the ledger and
//!   its code into the ticket's branch, hands over messages, and has the other
//!   machine clean up once the ticket is over.
//! - `recover` is for a run that does not simply go on: it holds the ticket up
//!   and says why, goes on with the run when the person says so, and keeps what
//!   an earlier run left apart from the one after a restart.
//!
//! In between stands a session that never has a client. It is bound to the
//! ticket and to its local worktree, so that reports, acceptance and review find
//! what they find for any other ticket. Whether a session is such a stand-in is
//! asked of [`stands_in`]; nothing may start a client for one.
//!
//! Nothing here holds the scheduler's pass, `CHANGES` or `operations` while it
//! waits for the other machine. What the other machine says is text to show: no
//! command it names is ever run here.

mod follow;
mod place;
mod recover;

pub(crate) use place::{hold_machine, machine_changed, open_gates, place, repair_pairing};
#[cfg(test)]
pub(crate) use recover::superseded;
pub(crate) use recover::{
    GoOn, HELD_UP, adopt, at_work, earlier_runs, go_on, ran_there, reported_head, restarted_note,
    run_of, stopped_there,
};

use crate::{
    ApiError, AppState, db,
    peers::{self, Sent, Unanswered},
    scheduler,
};
use axum::http::StatusCode;
use chrono::Utc;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tendly_domain::{
    AcceptanceCheck, AcceptanceStatus, Ref, RefKind, SessionId, Ticket, TicketId, TicketStage,
};
use tendly_persistence::{DispatchDelivery, DispatchMessage, RemoteDispatch, RemoteDispatchState};
use uuid::Uuid;

/// How long a call may take that only asks or says something.
const CALL: Duration = Duration::from_secs(30);
/// How long code may take to be sent or fetched.
const TRANSFER: Duration = Duration::from_secs(15 * 60);
/// The most an answer that is not code may hold.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

type Result<T> = std::result::Result<T, ApiError>;

// ---- Asking the other machine.

/// Why a call about a run came to nothing.
#[derive(Debug)]
enum Trouble {
    /// It cannot be asked for now. `sent` when the call may have arrived.
    Away {
        why: String,
        sent: bool,
    },
    /// It is not paired with this machine any more.
    Unpaired(String),
    Refused(Refused),
}

/// The other machine's refusal.
#[derive(Debug)]
struct Refused {
    status: StatusCode,
    code: String,
    message: String,
    reason: Option<String>,
}

impl Refused {
    fn of(status: StatusCode, body: &Value) -> Self {
        let text = |key: &str| body[key].as_str().map(str::to_owned);
        Self {
            status,
            code: text("code").unwrap_or_default(),
            message: text("error").unwrap_or_else(|| {
                format!("it answered {status}; is that Tendly, and up to date?")
            }),
            reason: text("reason"),
        }
    }

    /// It knows no such run: it was paired anew, or never got it.
    fn no_run(&self) -> bool {
        self.status == StatusCode::NOT_FOUND && self.code == "not_found"
    }
}

impl From<Unanswered> for Trouble {
    fn from(why: Unanswered) -> Self {
        match why {
            Unanswered::Away { why, sent } => Self::Away { why, sent },
            Unanswered::Unpaired(why) => Self::Unpaired(why),
        }
    }
}

async fn read_json(
    response: reqwest::Response,
) -> std::result::Result<(StatusCode, Value), String> {
    let status = response.status();
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(part) = stream.next().await {
        bytes.extend_from_slice(&part.map_err(|error| error.to_string())?);
        if bytes.len() > MAX_ANSWER {
            return Err("its answer is too long".into());
        }
    }
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Make a call about a run. Every one of them may be made again.
async fn ask(
    state: &AppState,
    machine: Uuid,
    method: reqwest::Method,
    path: &str,
    sent: Sent<'_>,
) -> std::result::Result<Value, Trouble> {
    let limit = if matches!(sent, Sent::File(_)) {
        TRANSFER
    } else {
        CALL
    };
    let path = format!("/api/peer/runs/{path}");
    let (status, body) = peers::on_run(state, machine, method, &path, sent, limit, |answer| {
        Box::pin(read_json(answer))
    })
    .await?;
    if status.is_success() && body.is_object() {
        Ok(body)
    } else {
        Err(Trouble::Refused(Refused::of(status, &body)))
    }
}

async fn get(state: &AppState, machine: Uuid, path: &str) -> std::result::Result<Value, Trouble> {
    ask(state, machine, reqwest::Method::GET, path, Sent::Nothing).await
}

async fn post(
    state: &AppState,
    machine: Uuid,
    path: &str,
    body: &Value,
) -> std::result::Result<Value, Trouble> {
    ask(
        state,
        machine,
        reqwest::Method::POST,
        path,
        Sent::Json(body),
    )
    .await
}

// ---- What is written down.

/// Held for as long as a run is placed or followed, so that one at a time
/// changes its row. Taken before `CHANGES` and `operations`, never after.
async fn turn(run: Uuid) -> tokio::sync::OwnedMutexGuard<()> {
    static TURNS: LazyLock<Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let lock = {
        let mut turns = TURNS.lock().expect("dispatch turns");
        turns.retain(|_, lock| Arc::strong_count(lock) > 1);
        turns.entry(run).or_default().clone()
    };
    lock.lock_owned().await
}

async fn save(state: &AppState, row: &RemoteDispatch) -> Result<()> {
    let row = row.clone();
    db(state, move |store| store.save_remote_dispatch(&row)).await
}

async fn ticket_of(state: &AppState, id: TicketId) -> Result<Option<Ticket>> {
    db(state, move |store| store.ticket(id)).await
}

/// Put a ticket that is not running anywhere back in the queue, to be sent
/// again later. Its stand-in is kept with the run, not with the ticket: a
/// queued ticket with a session is one that is restarted here.
async fn requeue(state: &AppState, id: TicketId, session: SessionId) -> Result<()> {
    let _change = crate::orchestrator::CHANGES.lock().await;
    if let Some(mut ticket) = ticket_of(state, id).await?
        && ticket.stage == TicketStage::Running
        && ticket.machine.is_some()
        && ticket.session_id.is_none_or(|bound| bound == session)
    {
        ticket.stage = TicketStage::Queued;
        ticket.session_id = None;
        // It may start from another commit the next time. One that was worked
        // on before is judged from where that began.
        if ticket.restarts.is_empty() {
            ticket.review_base = None;
        }
        ticket.updated_at = Utc::now();
        db(state, move |store| store.update_ticket(&ticket)).await?;
    }
    Ok(())
}

/// Tell the super agent whose ticket a run is.
async fn tell_brain(state: &AppState, row: &RemoteDispatch, what: &str) -> Result<()> {
    let id = row.ticket_id;
    let found = db(state, move |store| {
        let Some(ticket) = store.ticket(id)? else {
            return Ok(None);
        };
        let requirement = store.requirement(ticket.requirement_id)?;
        Ok(requirement.map(|requirement| (ticket, requirement.brain_session_id)))
    })
    .await?;
    if let Some((ticket, brain)) = found {
        scheduler::notify_brain(
            state,
            brain,
            Ref::uuid(RefKind::Ticket, id),
            format!("\n- {} {} (ticket {id}): {what}", ticket.key, ticket.title),
        );
    }
    Ok(())
}

// ---- The stand-in.

/// Whether a session only stands in for a worker on another machine. No client
/// may be started for one.
pub(crate) async fn stands_in(state: &AppState, session: SessionId) -> Result<bool> {
    db(state, move |store| {
        Ok(store.remote_dispatch_of_session(session)?.is_some()
            || store
                .ticket_of_session(session)?
                .is_some_and(|ticket| ticket.machine.is_some()))
    })
    .await
}

/// Refuse to start a client for a session whose worker is elsewhere, or to
/// move it off the worktree the result goes to.
pub(crate) async fn refuse_stand_in(state: &AppState, session: SessionId) -> Result<()> {
    if stands_in(state, session).await? {
        return Err(ApiError::conflict(STANDS_IN));
    }
    Ok(())
}

/// Whether a session's run is not over: what is there is not all here yet.
pub(crate) async fn unfinished(state: &AppState, session: SessionId) -> Result<bool> {
    let row = db(state, move |store| {
        store.remote_dispatch_of_session(session)
    })
    .await?;
    Ok(row.is_some_and(|row| row.state != RemoteDispatchState::Closed))
}

pub(crate) const NOT_CLEANED: &str = "This session stands in for a worker on another machine, which has not finished and cleaned up yet.";

/// Where a ticket goes on that was on another machine is never guessed.
pub(crate) const NO_RESTART: &str = "This ticket's worker is on another machine. Say where it is to go on: machine takes that machine or another paired one, and an empty string takes this one.";

pub(crate) const STANDS_IN: &str = "This ticket's worker runs on another machine. This session only stands in for it here and cannot be started; open the worker on that machine.";

/// What became of a message that an earlier worker of the ticket was sent on
/// another machine, before it goes to `session`, wherever that works. It may have
/// got there although nobody heard so: only one that certainly was not sent is
/// handed on, and then not to the earlier one any more. `None` for those.
pub(crate) async fn sent_before(
    state: &AppState,
    session: SessionId,
    message: Uuid,
) -> Result<Option<(&'static str, Option<String>)>> {
    let found = db(state, move |store| {
        let now = store.remote_dispatch_of_session(session)?;
        let sent = store.release_dispatch_message(message, now.map(|row| row.run_id))?;
        let Some(sent) = sent else {
            return Ok(None);
        };
        Ok(store.remote_dispatch(sent.run_id)?.map(|row| (sent, row)))
    })
    .await?;
    let Some((sent, row)) = found else {
        return Ok(None);
    };
    let name = &row.machine_name;
    Ok(Some(match sent.delivery {
        DispatchDelivery::Delivered => ("delivered", None),
        DispatchDelivery::Closed => ("closed", sent.error),
        _ => {
            let why = format!(
                "It is not known whether the ticket's earlier worker on {name} got this message, so the one after it is not given it"
            );
            let what = format!(
                "it is not known whether its earlier worker on {name} got the message \"{}\", so the worker after it is not given it. Send it again if that one is to have it.",
                recover::excerpt(&sent.text)
            );
            tell_brain(state, &row, &what).await?;
            ("uncertain", Some(why))
        }
    }))
}

/// How a message for a ticket's worker stands on its way there, taking it in
/// first. `None` when the session is no stand-in.
pub(crate) async fn hand_over(
    state: &AppState,
    session: SessionId,
    message: Uuid,
    text: &str,
) -> Result<Option<(&'static str, Option<String>)>> {
    let Some(row) = db(state, move |store| {
        store.remote_dispatch_of_session(session)
    })
    .await?
    else {
        return Ok(stands_in(state, session)
            .await?
            .then(|| ("parked", Some("The ticket was not sent out yet".into()))));
    };
    let name = &row.machine_name;
    let (run, ticket_id) = (row.run_id, row.ticket_id);
    let (known, ticket) = db(state, move |store| {
        Ok((
            store.dispatch_message(run, message)?,
            store.ticket(ticket_id)?,
        ))
    })
    .await?;
    let sent = known.as_ref().is_some_and(|known| known.sent > 0);
    // Restarted, and not sent out again yet: the next worker gets it, unless
    // the last one may have.
    if !sent
        && ticket.is_some_and(|ticket| {
            ticket.stage == TicketStage::Queued
                && ticket.machine.is_some()
                && ticket.session_id == Some(session)
        })
    {
        return Ok(Some((
            "parked",
            Some("Waiting for the ticket to be sent out again".into()),
        )));
    }
    match row.state {
        RemoteDispatchState::Closed | RemoteDispatchState::Closing => {
            // What became of it was known before the end.
            return Ok(Some(match known.map(|known| known.delivery) {
                Some(DispatchDelivery::Delivered) => ("delivered", None),
                Some(DispatchDelivery::Uncertain) => (
                    "uncertain",
                    Some(format!(
                        "It is not known whether the worker on {name} got this message"
                    )),
                ),
                Some(_) if sent => (
                    "closed",
                    Some(format!(
                        "The work on {name} is over, and it is not known whether the worker there still got this message"
                    )),
                ),
                _ => ("closed", Some(format!("The work on {name} is over"))),
            }));
        }
        RemoteDispatchState::Placing => {
            return Ok(Some((
                "parked",
                Some(format!("Waiting for the ticket to start on {name}")),
            )));
        }
        RemoteDispatchState::Starting | RemoteDispatchState::Running => {}
    }
    let text = text.to_owned();
    let kept = db(state, move |store| {
        store.queue_dispatch_message(run, message, &text)
    })
    .await?;
    // One the run refused for now is sent again when that is due.
    if kept.sent == 0 && kept.delivery == DispatchDelivery::Waiting && kept.error.is_none() {
        look_at(run);
    }
    let error = kept.error;
    let waiting = |on: &str| error.clone().unwrap_or_else(|| format!("{on} {name}"));
    Ok(Some(match kept.delivery {
        DispatchDelivery::Waiting => ("parked", Some(waiting("On its way to"))),
        DispatchDelivery::Taken => ("queued", Some(waiting("Waiting for the worker on"))),
        DispatchDelivery::Delivered => ("delivered", None),
        DispatchDelivery::Uncertain => (
            "uncertain",
            Some(error.unwrap_or_else(|| {
                format!("It is not known whether the worker on {name} got this message")
            })),
        ),
        DispatchDelivery::Closed => ("closed", error),
    }))
}

/// Whether a running or reviewed ticket's worker is at work there, so that it
/// counts towards what its requirement may run at once.
pub(crate) async fn working(state: &AppState, ticket: &Ticket) -> Result<bool> {
    let row = recover::current_of(state, ticket).await?;
    if let Some(row) = &row {
        if row.lost {
            return Ok(false);
        }
        let run = row.run_id;
        let messages = db(state, move |store| store.dispatch_messages(run)).await?;
        if recover::going_on(&messages) {
            return Ok(true);
        }
    }
    // Held up, it does nothing until a message gets it going.
    if ticket.stage == TicketStage::Running && ticket.stall.is_some() {
        return told_to_go_on(state, ticket, row.as_ref()).await;
    }
    let status = row.as_ref().and_then(|row| row.status.as_deref());
    match (ticket.stage, status) {
        // A person has to do something there first, whatever waits for it.
        (_, Some("waiting_for_approval" | "interrupted" | "cancelled")) => Ok(false),
        (TicketStage::Running, Some("waiting_for_answer")) => {
            told_to_go_on(state, ticket, row.as_ref()).await
        }
        // From the moment it is claimed.
        (TicketStage::Running, _) => Ok(true),
        (TicketStage::Review, status)
            if row
                .as_ref()
                .is_some_and(|row| row.state == RemoteDispatchState::Running) =>
        {
            Ok(status == Some("running") || told_to_go_on(state, ticket, row.as_ref()).await?)
        }
        _ => Ok(false),
    }
}

/// Whether a worker that had ended its turn goes on because of a message: from
/// when that is queued here until the machine was asked how it stands since.
async fn told_to_go_on(
    state: &AppState,
    ticket: &Ticket,
    row: Option<&RemoteDispatch>,
) -> Result<bool> {
    if crate::slots::repair_on_its_way(state, ticket).await? {
        return Ok(true);
    }
    let Some(row) = row else {
        return Ok(false);
    };
    let (run, asked) = (row.run_id, row.answered_at);
    let messages = db(state, move |store| store.dispatch_messages(run)).await?;
    Ok(messages.iter().any(|message| {
        message.delivery.open()
            || (message.delivery == DispatchDelivery::Delivered
                && asked.is_none_or(|asked| message.updated_at > asked))
    }))
}

/// Whether the worker of a ticket in review can still be sent a repair.
pub(crate) async fn reachable(state: &AppState, session: SessionId) -> Result<bool> {
    Ok(db(state, move |store| {
        store.remote_dispatch_of_session(session)
    })
    .await?
    .is_some_and(|row| row.state == RemoteDispatchState::Running))
}

/// Whether the person may put away what a run brings its result to although it
/// is not over: nothing goes on there with it, and commits that still come go
/// onto a branch of their own when these are gone (`follow::keep_late`). A
/// queued ticket still has the worktree its next worker starts from.
fn let_go(row: &RemoteDispatch, ticket: Option<&Ticket>) -> bool {
    ticket.is_none_or(|ticket| {
        ticket.stage == TicketStage::Cancelled
            || (recover::superseded(row, ticket)
                && !(ticket.stage == TicketStage::Queued
                    && ticket.session_id == Some(row.session_id)))
    })
}

/// The runs that are not over; `by_hand` without those that do not keep the
/// person from taking away one thing they chose.
fn holding(
    store: &tendly_persistence::Store,
    by_hand: bool,
) -> std::result::Result<Vec<RemoteDispatch>, tendly_persistence::DbError> {
    let mut rows = store.open_remote_dispatches()?;
    if by_hand {
        let mut held = Vec::with_capacity(rows.len());
        for row in rows {
            if !let_go(&row, store.ticket(row.ticket_id)?.as_ref()) {
                held.push(row);
            }
        }
        rows = held;
    }
    Ok(rows)
}

/// Whether a run still needs its local worktree: its code may be fetched yet.
/// For what is cleaned up by itself, which waits until the run is over.
pub(crate) async fn keeps(state: &AppState, path: &str) -> Result<bool> {
    keeps_worktree(state, path, false).await
}

async fn keeps_worktree(state: &AppState, path: &str, by_hand: bool) -> Result<bool> {
    let path = path.to_owned();
    db(state, move |store| {
        let mut stand_ins: Vec<SessionId> = holding(store, by_hand)?
            .into_iter()
            .map(|row| row.session_id)
            .collect();
        // One that is just being sent out has no run yet.
        stand_ins.extend(
            store
                .tickets_in_stage(TicketStage::Running)?
                .into_iter()
                .filter(|ticket| ticket.machine.is_some())
                .filter_map(|ticket| ticket.session_id),
        );
        for session in stand_ins {
            if store
                .get_session(session)?
                .is_some_and(|session| session.checkout_path.as_deref() == Some(&*path))
            {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
}

/// Whether the result of a run goes to this branch of the repository at `repo`.
async fn branch_kept(
    state: &AppState,
    repo: &std::path::Path,
    branch: &str,
    by_hand: bool,
) -> Result<bool> {
    let rows = db(state, move |store| holding(store, by_hand)).await?;
    for row in rows.iter().filter(|row| row.branch == branch) {
        if same_repository(state, row.workspace_id, repo).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a workspace is in the repository at `repo`. Another workspace may be
/// the same one, or have a branch of the same name in another one.
pub(crate) async fn same_repository(
    state: &AppState,
    workspace: tendly_domain::WorkspaceId,
    repo: &std::path::Path,
) -> Result<bool> {
    let Ok(root) = crate::root(state, workspace).await else {
        return Ok(false);
    };
    let common = crate::ticket_bundle::common_dir;
    Ok(common(repo).await? == common(&root).await?)
}

/// Refuse to take away the worktree a run's result goes to. Nothing here shows
/// that its worker is at work: the stand-in never runs. `by_hand` is for one the
/// person chose; without it any run that is not over keeps it. Call it with
/// `operations` held.
pub(crate) async fn refuse_kept_worktree(
    state: &AppState,
    path: &str,
    by_hand: bool,
) -> Result<()> {
    if keeps_worktree(state, path, by_hand).await? {
        return Err(ApiError::conflict(WORKTREE_KEPT));
    }
    Ok(())
}

/// Refuse to rename or delete the branch a run's result goes to; `by_hand` as
/// for a worktree.
pub(crate) async fn refuse_kept_branch(
    state: &AppState,
    repo: &std::path::Path,
    branch: &str,
    by_hand: bool,
) -> Result<()> {
    if branch_kept(state, repo, branch, by_hand).await? {
        return Err(ApiError::conflict(BRANCH_KEPT));
    }
    Ok(())
}

pub(crate) const WORKTREE_KEPT: &str = "The result of a ticket on another machine goes to this worktree, and that machine has not finished and cleaned up yet. Cancel the ticket, wait until it is over there, or unpair that machine; then this can be cleaned up.";

const BRANCH_KEPT: &str = "The result of a ticket on another machine goes to this branch, and that machine has not finished and cleaned up yet. Cancel the ticket, wait until it is over there, or unpair that machine; then this can be cleaned up.";

/// Whether the ticket's branch has commits of its run whose report is not in the
/// ledger: something came in between when they were brought in (`take_ready`).
/// What was accepted or checked so far is not what is there then. Call it under
/// `CHANGES`.
async fn unreported(state: &AppState, ticket: &Ticket) -> Result<bool> {
    if ticket.machine.is_none() {
        return Ok(false);
    }
    let Some(row) = recover::current_of(state, ticket).await? else {
        return Ok(false);
    };
    let repo = crate::root(state, row.workspace_id).await?;
    let known = row.head.as_ref().unwrap_or(&row.base_commit);
    Ok(crate::ticket_bundle::ahead_of_report(&repo, row.run_id, &row.branch, known).await?)
}

/// Refuse to deliver a ticket with commits nobody was told of.
pub(crate) async fn refuse_unreported(state: &AppState, ticket: &Ticket) -> Result<()> {
    if unreported(state, ticket).await? {
        return Err(ApiError::conflict(UNREPORTED));
    }
    Ok(())
}

/// The same for a ticket that would be delivered by itself: it waits, also when
/// that cannot be told.
pub(crate) async fn may_deliver(state: &AppState, ticket: &Ticket) -> bool {
    match unreported(state, ticket).await {
        Ok(unreported) => !unreported,
        Err(error) => {
            tracing::warn!(ticket = %ticket.id, "a ticket is not delivered by itself: {}", error.message);
            false
        }
    }
}

const UNREPORTED: &str = "The ticket's branch has newer commits from the other machine, and their report was not taken yet. Wait for that report; if the ticket's worktree here is on another branch, switch it back.";

// ---- What is shown.

/// What the other machine's status reads as for a session of this one.
fn activity(row: &RemoteDispatch) -> &'static str {
    if row.lost || row.state == RemoteDispatchState::Closed {
        return "stopped";
    }
    match row.status.as_deref() {
        None | Some("received" | "starting") => "starting",
        Some("running") => "working",
        Some("waiting_for_approval") => "waiting_for_approval",
        Some("interrupted" | "start_failed" | "cancelled") => "stopped",
        Some(_) => "idle",
    }
}

/// How many tickets each paired machine is at work on for this one: those
/// started there whose worker has not ended or been cut off.
pub(crate) async fn running(state: &AppState) -> Result<HashMap<Uuid, usize>> {
    let rows = db(state, |store| store.open_remote_dispatches()).await?;
    let mut running = HashMap::new();
    for row in rows {
        let started = matches!(
            row.state,
            RemoteDispatchState::Starting | RemoteDispatchState::Running
        );
        let over = matches!(
            row.status.as_deref(),
            Some("finished" | "interrupted" | "start_failed" | "cancelled")
        );
        if started && !over && !row.lost {
            *running.entry(row.machine_id).or_default() += 1;
        }
    }
    Ok(running)
}

/// Marks in a run's view why the code of its last ready report was not taken.
/// It is this machine's own and stays until code is taken (`follow::heard`).
const CODE_REFUSED: &str = "code_refused";

/// Why a run's code was not taken, while nothing more pressing is to be said of
/// it: its worker is on it, or ended its turn without handing over again.
fn code_refused(row: &RemoteDispatch) -> Option<&str> {
    let resting = matches!(row.status.as_deref(), Some("running" | "finished"));
    (row.state == RemoteDispatchState::Running
        && !row.lost
        && resting
        && !row.view["failure"].is_object())
    .then(|| row.view[CODE_REFUSED].as_str())
    .flatten()
}

/// How a run stands, in a sentence.
fn said(row: &RemoteDispatch, messages: &[DispatchMessage]) -> String {
    let name = &row.machine_name;
    if row.lost {
        return format!(
            "Contact with {name} is lost: {}. What the worker did stays on that machine; nothing was started here.",
            row.problem
                .as_deref()
                .unwrap_or("it does not know this run")
        );
    }
    match row.state {
        RemoteDispatchState::Closed if row.kept.is_object() => {
            return format!(
                "Finished on {name}. It kept what it could not delete safely: {}",
                row.kept["message"].as_str().unwrap_or_default()
            );
        }
        RemoteDispatchState::Closed => return format!("Finished on {name}"),
        _ => {}
    }
    if let Some(why) = &row.problem {
        if recover::refused(row).is_some() {
            return format!(
                "{name} does not take this ticket any more: {} It is asked again from time to time, and goes on by itself once that is put right.",
                why.trim_end()
            );
        }
        let last = match row.answered_at {
            Some(at) => format!("Last updated {}.", at.format("%Y-%m-%d %H:%M UTC")),
            None => "It has not answered about this run yet.".to_owned(),
        };
        return format!(
            "{name} cannot be reached: {}. {last} The worker there may still be at work, and contact is taken up again by itself.",
            why.trim_end_matches('.')
        );
    }
    if let Some(why) = &row.fetch_error {
        return format!("The result could not be fetched from {name} yet: {why}");
    }
    if recover::going_on(messages) {
        return format!("Going on with the work on {name}: the message is on its way");
    }
    if let Some(why) = code_refused(row) {
        return format!("The code from {name} was not taken: {why}. Its worker was told.");
    }
    let interrupted = row.status.as_deref() == Some("interrupted");
    if !interrupted && let Some(message) = recover::undecided(messages).last() {
        return recover::uncertain(row, message);
    }
    match row.state {
        RemoteDispatchState::Placing => return format!("Waiting to start on {name}"),
        RemoteDispatchState::Closing => return format!("Waiting for {name} to clean up"),
        RemoteDispatchState::Starting => return format!("Starting on {name}"),
        _ => {}
    }
    match row.status.as_deref() {
        None | Some("received" | "starting") => format!("Starting on {name}"),
        Some("running") => format!("Running on {name}"),
        Some("waiting_for_approval") => format!("Waiting for approval on {name}"),
        Some("waiting_for_answer") => format!("The worker on {name} waits for an answer"),
        Some("interrupted") => format!(
            "Interrupted on {name} ({}). It does not go on by itself.",
            row.view["reason"].as_str().unwrap_or("unknown")
        ),
        Some("delivery_failed") => {
            format!("The worker on {name} could not take a message; it is sent again")
        }
        Some("cancelled") => format!("Cancelled on {name}"),
        Some("finished") if row.view["failure"].is_object() => format!(
            "The worker on {name} stopped: {}",
            row.view["failure"]["message"].as_str().unwrap_or("unknown")
        ),
        Some("finished") => format!("The worker on {name} ended its turn"),
        Some(other) => format!("{other} on {name}"),
    }
}

/// How a ticket's run on another machine stands, for the interface. `None` for
/// a ticket that was not sent out, or waits to be sent out anew.
pub(crate) async fn view(state: &AppState, ticket: &Ticket) -> Result<Option<Value>> {
    if ticket.machine.is_none() {
        return Ok(None);
    }
    let of = ticket.clone();
    let Some((row, messages)) = db(state, move |store| {
        let Some(row) = recover::current(store, &of)? else {
            return Ok(None);
        };
        let messages = store.dispatch_messages(row.run_id)?;
        Ok(Some((row, messages)))
    })
    .await?
    else {
        return Ok(None);
    };
    // One that never started and is not tried again says nothing of the next.
    if ticket.stage == TicketStage::Queued
        && matches!(
            row.state,
            RemoteDispatchState::Closing | RemoteDispatchState::Closed
        )
    {
        return Ok(None);
    }
    let count = |delivery| {
        messages
            .iter()
            .filter(|message| message.delivery == delivery)
            .count()
    };
    let uncertain: Vec<Value> = recover::undecided(&messages)
        .into_iter()
        .map(|message| {
            json!({
                "message_id": message.message_id,
                "text": recover::excerpt(&message.text),
                "error": message.error,
            })
        })
        .collect();
    let others = row.other_workspaces.as_array().map_or(0, Vec::len);
    let blocked = (ticket.stage == TicketStage::Queued
        && row.state == RemoteDispatchState::Placing)
        .then(|| scheduler::ticket_blocked(state, ticket))
        .flatten();
    let status = if blocked.is_some() {
        "blocked"
    } else if row.lost {
        "lost"
    } else {
        row.status.as_deref().unwrap_or(row.state.as_str())
    };
    Ok(Some(json!({
        "run_id": row.run_id,
        "machine_id": row.machine_id,
        "machine_name": state.peers.name_of(row.machine_id).unwrap_or_else(|| row.machine_name.clone()),
        "state": row.state,
        "status": status,
        "message": blocked.clone().unwrap_or_else(|| said(&row, &messages)),
        "activity": if blocked.is_some() { "stopped" } else { activity(&row) },
        "reachable": blocked.is_none() && !row.lost && row.problem.is_none(),
        "problem": blocked.as_ref().or(row.problem.as_ref()),
        "refused": recover::refused(&row),
        "long_away": recover::long_away(&row),
        "can_continue": recover::bound(&row, ticket) && recover::can_go_on(&row, &messages),
        "continuing": recover::going_on(&messages),
        "endpoint": row.view["endpoint"],
        "updated_at": row.answered_at,
        "workspace": row.workspace,
        "other_workspaces": row.other_workspaces,
        "workspace_note": (others > 0).then(|| format!(
            "{} has {} workspaces with this repository. {} was chosen: the one that has the commit to start from, then the one that shares most commits, then the newest.",
            row.machine_name, others + 1, row.workspace["name"].as_str().unwrap_or_default(),
        )),
        "session_id": row.view["session_id"],
        // With full control its conversation opens in this window.
        "can_open": state.peers.controls(row.machine_id) && row.view["session_id"].is_string(),
        "branch": row.view["branch"],
        "base": row.base_commit,
        "head": row.head,
        "head_there": row.view["head"],
        "fetch_error": row.fetch_error,
        "code_refused": code_refused(&row),
        "reason": row.view["reason"],
        "last_turn": row.view["last_turn"],
        "last_activity_at": row.view["last_activity_at"],
        "last_reply": row.view["last_reply"],
        "approval": row.view["approval"],
        "failure": row.view["failure"],
        "uncommitted": row.view["uncommitted"],
        "messages": {
            "waiting": count(DispatchDelivery::Waiting),
            "taken": count(DispatchDelivery::Taken),
            "uncertain": uncertain,
        },
        "acknowledged": row.acknowledged_at.is_some(),
        "kept": row.kept,
    })))
}

/// Whether a running ticket waits for the person because of how its run stands
/// there, going by its [`view`]: the interface's own order of what matters most
/// (`remoteKind` in apps/web/src/features/ticket-remote.ts). `None` where the
/// rules for any ticket tell.
pub(crate) fn needs_person(view: &Value) -> Option<bool> {
    let status = view["status"].as_str().unwrap_or_default();
    if status == "lost" {
        return Some(true);
    }
    if view["state"] == "closed" {
        return None;
    }
    if view["reachable"] == false {
        return view["refused"].is_string().then_some(true);
    }
    if view["fetch_error"].is_string() {
        return None;
    }
    // They have decided, and the message that says so is on its way.
    if view["continuing"] == true {
        return Some(false);
    }
    let uncertain = view["messages"]["uncertain"]
        .as_array()
        .is_some_and(|messages| !messages.is_empty());
    (uncertain || matches!(status, "interrupted" | "delivery_uncertain")).then_some(true)
}

/// How many messages that may be lost the super agent's lists name.
const LISTED: usize = 3;

/// The same in short, for the super agent's lists. `None` for a ticket that
/// was not sent out.
pub(crate) async fn brief(state: &AppState, ticket: &Ticket) -> Result<Option<Value>> {
    in_short(state, ticket, LISTED).await
}

/// With every message that may be lost, for the details of one ticket.
pub(crate) async fn details(state: &AppState, ticket: &Ticket) -> Result<Option<Value>> {
    in_short(state, ticket, usize::MAX).await
}

async fn in_short(state: &AppState, ticket: &Ticket, most: usize) -> Result<Option<Value>> {
    Ok(view(state, ticket).await?.map(|view| {
        let message = view["message"].as_str().unwrap_or_default();
        let mut short = json!({
            "status": view["status"],
            "message": message.chars().take(300).collect::<String>(),
            "updated_at": view["updated_at"],
            "workspace": view["workspace"]["name"],
            "session_id": view["session_id"],
        });
        // What `continue` takes as `resend`, the newest last.
        if let Some(lost) = view["messages"]["uncertain"]
            .as_array()
            .filter(|lost| !lost.is_empty())
        {
            let named: Vec<Value> = lost[lost.len().saturating_sub(most)..]
                .iter()
                .map(|lost| json!({ "message_id": lost["message_id"], "text": lost["text"] }))
                .collect();
            short["messages"] = json!({ "uncertain": named, "uncertain_count": lost.len() });
        }
        short
    }))
}

// ---- When to ask.

/// When a run is asked about next, and how often in a row it had nothing new.
struct Next {
    at: Instant,
    quiet: u32,
}

static NEXT: LazyLock<Mutex<HashMap<Uuid, Next>>> = LazyLock::new(Mutex::default);
/// Runs to ask about at once, whenever they were due.
static WANTED: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);
/// Machines that are being asked now, and how often in a row one did not answer.
static ASKING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);
static AWAY: LazyLock<Mutex<HashMap<Uuid, u32>>> = LazyLock::new(Mutex::default);
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The longest a loop sleeps, so that a run it was not told of is found.
const IDLE: Duration = Duration::from_secs(30);

/// What asking about a run came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Polled {
    Changed,
    Same,
    /// The machine did not answer: its other runs need not be asked about.
    Away,
    /// Nothing is left to ask.
    Over,
}

/// Ask about a run at once. One on a machine that is away is asked about when
/// that is due all the same.
fn look_at(run: Uuid) {
    WANTED.lock().expect("wanted runs").insert(run);
    WAKE.notify_one();
}

/// `base` more with each time in a row there was nothing new, up to `most`.
fn growing(base: u64, times: u32, most: u64) -> Duration {
    Duration::from_secs(
        base.saturating_mul(2u64.saturating_pow(times.min(16)))
            .min(most),
    )
}

/// How long until a run is worth asking about again.
pub(crate) fn pause(row: &RemoteDispatch, quiet: u32) -> Duration {
    if row.lost || recover::refused(row).is_some() {
        return Duration::from_secs(5 * 60);
    }
    if row.fetch_error.is_some() {
        return growing(10, quiet, 120);
    }
    match (row.state, row.status.as_deref()) {
        (RemoteDispatchState::Starting, _) => growing(2, quiet, 30),
        (RemoteDispatchState::Closing, _) => growing(5, quiet, 300),
        (RemoteDispatchState::Placing, _) => IDLE,
        (_, Some("interrupted" | "cancelled")) => growing(15, quiet, 60),
        (_, Some("finished" | "waiting_for_answer")) => growing(4, quiet, 30),
        _ => growing(3, quiet, 15),
    }
}

/// Follow every run for as long as Tendly runs.
pub(crate) fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            let next = match tick(&state).await {
                Ok(next) => next,
                Err(error) => {
                    tracing::warn!("could not look after runs elsewhere: {}", error.message);
                    IDLE
                }
            };
            let _ = tokio::time::timeout(next, WAKE.notified()).await;
        }
    });
}

/// Ask about the runs that are due, each machine on a task of its own: one
/// that does not answer holds up no other. How long until the next is due.
async fn tick(state: &AppState) -> Result<Duration> {
    let rows = db(state, |store| store.open_remote_dispatches()).await?;
    let now = Instant::now();
    let mut due: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    let mut wait = IDLE;
    {
        let mut next = NEXT.lock().expect("next asks");
        next.retain(|run, _| rows.iter().any(|row| row.run_id == *run));
        let asking = ASKING.lock().expect("machines asked");
        let mut wanted = WANTED.lock().expect("wanted runs");
        wanted.retain(|run| rows.iter().any(|row| row.run_id == *run));
        let away = AWAY.lock().expect("machines away");
        for row in rows.iter().filter(|row| !asking.contains(&row.machine_id)) {
            match next.get(&row.run_id) {
                Some(next)
                    if next.at > now
                        && (away.contains_key(&row.machine_id)
                            || !wanted.contains(&row.run_id)) =>
                {
                    wait = wait.min(next.at - now)
                }
                _ => due.entry(row.machine_id).or_default().push(row.run_id),
            }
        }
    }
    for (machine, runs) in due {
        ASKING.lock().expect("machines asked").insert(machine);
        let state = state.clone();
        tokio::spawn(async move {
            // Let go of even if asking panics.
            struct Asked(Uuid);
            impl Drop for Asked {
                fn drop(&mut self) {
                    ASKING.lock().expect("machines asked").remove(&self.0);
                    WAKE.notify_one();
                }
            }
            let _asked = Asked(machine);
            let mut away: Option<(Duration, String)> = None;
            for run in runs {
                let delay = match &away {
                    // Not asked for itself, and as much out of reach.
                    Some((delay, why)) => {
                        ask_after(&state, run, Some(why)).await;
                        *delay
                    }
                    None => match ask_after(&state, run, None).await {
                        Some((Polled::Away, _, why)) => {
                            let delay = {
                                let mut all = AWAY.lock().expect("machines away");
                                let times = all.entry(machine).or_default();
                                *times += 1;
                                growing(5, *times - 1, 300)
                            };
                            away.insert((delay, why.unwrap_or_default())).0
                        }
                        Some((_, delay, _)) => {
                            AWAY.lock().expect("machines away").remove(&machine);
                            delay
                        }
                        None => IDLE,
                    },
                };
                let mut next = NEXT.lock().expect("next asks");
                let quiet = next.get(&run).map_or(0, |next| next.quiet);
                next.insert(
                    run,
                    Next {
                        at: Instant::now() + delay,
                        quiet,
                    },
                );
            }
        });
    }
    Ok(wait)
}

/// Ask about one run and see to what follows, or only to that when its machine
/// is `away`. What it came to, how long to leave it alone and why it could not be
/// asked, or `None` when something failed here.
async fn ask_after(
    state: &AppState,
    run: Uuid,
    away: Option<&str>,
) -> Option<(Polled, Duration, Option<String>)> {
    // Before asking: what is wanted from here on may be missed by this time.
    if away.is_none() {
        WANTED.lock().expect("wanted runs").remove(&run);
    }
    match follow::poll(state, run, away).await {
        Ok((polled, row)) => {
            let quiet = {
                let mut next = NEXT.lock().expect("next asks");
                let next = next.entry(run).or_insert(Next {
                    at: Instant::now(),
                    quiet: 0,
                });
                next.quiet = match polled {
                    Polled::Changed => 0,
                    _ => next.quiet.saturating_add(1),
                };
                next.quiet
            };
            let delay = row.as_ref().map_or(IDLE, |row| pause(row, quiet));
            Some((polled, delay, row.and_then(|row| row.problem)))
        }
        Err(error) => {
            tracing::warn!(%run, "could not follow a run elsewhere: {}", error.message);
            None
        }
    }
}

/// Every pass of the scheduler: a run whose ticket ended is told so at once,
/// not when it is next due.
pub(crate) async fn notice(state: &AppState) -> Result<()> {
    let ended = db(state, |store| {
        let mut ended = Vec::new();
        for row in store.open_remote_dispatches()? {
            if row.state != RemoteDispatchState::Closing
                && over(&row, store.ticket(row.ticket_id)?.as_ref())
            {
                ended.push(row.run_id);
            }
        }
        Ok(ended)
    })
    .await?;
    for run in ended {
        look_at(run);
    }
    Ok(())
}

/// Whether nothing more is wanted of a run: its ticket was delivered with
/// every review done, was cancelled, or is worked on by something else.
fn over(row: &RemoteDispatch, ticket: Option<&Ticket>) -> bool {
    let Some(ticket) = ticket else {
        return true;
    };
    if recover::superseded(row, ticket) {
        return true;
    }
    match ticket.stage {
        TicketStage::Cancelled => true,
        TicketStage::Delivered => !reviews_open(ticket),
        // Not bound to it while it waits to be sent again.
        TicketStage::Running | TicketStage::Review => {
            row.state == RemoteDispatchState::Running && ticket.session_id != Some(row.session_id)
        }
        _ => false,
    }
}

/// Whether a delivered ticket still has a review that may ask for changes.
fn reviews_open(ticket: &Ticket) -> bool {
    ticket.acceptance.iter().any(|condition| {
        condition.check == AcceptanceCheck::Review
            && (condition.status == AcceptanceStatus::Running
                || condition
                    .review_retry
                    .as_ref()
                    .is_some_and(|retry| retry.post_delivery))
    }) || crate::verifier::review_endable(ticket)
}

/// Put right what Tendly was in the middle of when it ended: a ticket that was
/// taken from the queue and not sent goes back there. One that may have been
/// sent stays as it is, and is asked about under the same run id.
pub(crate) async fn reconcile_after_restart(state: &AppState) -> Result<()> {
    let unsent = db(state, |store| {
        let mut unsent = Vec::new();
        for ticket in store.tickets_in_stage(TicketStage::Running)? {
            if ticket.machine.is_none() {
                continue;
            }
            let row = recover::current(store, &ticket)?;
            if !row.is_some_and(|row| {
                matches!(
                    row.state,
                    RemoteDispatchState::Starting | RemoteDispatchState::Running
                )
            }) {
                unsent.push(ticket);
            }
        }
        Ok(unsent)
    })
    .await?;
    for ticket in unsent {
        requeue(state, ticket.id, ticket.session_id.unwrap_or_default()).await?;
    }
    Ok(())
}

/// For tests: ask about the runs that are due, and wait until that is done. How
/// often in a row the machine did not answer.
#[cfg(test)]
pub(crate) async fn ask_when_due(state: &AppState, machine: Uuid) -> u32 {
    tick(state).await.unwrap();
    while ASKING.lock().unwrap().contains(&machine) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    AWAY.lock().unwrap().get(&machine).copied().unwrap_or(0)
}

/// For tests: ask about every open run now, one after the other.
#[cfg(test)]
pub(crate) async fn poll_all(state: &AppState) {
    let rows = state.store.open_remote_dispatches().unwrap();
    for row in rows {
        follow::poll(state, row.run_id, None).await.unwrap();
    }
}
