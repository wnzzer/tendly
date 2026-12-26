//! What is done when a run on another machine does not simply go on: its ticket
//! is held up and says why, the person goes on with it or restarts the ticket,
//! and what an earlier run of the ticket left is kept apart from the new one.
//!
//! A machine that only cannot be reached holds nothing up: contact is taken up
//! again by itself. Nothing here starts, repeats or moves work unasked.

use super::{
    follow::{clip, message_id},
    *,
};
use crate::orchestrator::CHANGES;
use tendly_domain::{ReportState, Session, Stall, StallKind};
use tendly_persistence::{DbError, DispatchMessage, NewReport, STALL_DETAIL_PREFIX, Store};

/// How long a machine may be away before the person is reminded of it, once.
const LONG_AWAY: chrono::Duration = chrono::Duration::minutes(30);
/// The most the other machine takes as a message (`remote_runs`).
const MAX_MESSAGE_BYTES: usize = 30 * 1024;
/// How much of a message is shown that may not have arrived.
const EXCERPT: usize = 200;
/// What the worker of an interrupted run is told when nothing else is said.
const GO_ON: &str = "Your work on this ticket was interrupted. Look at git status, git log and git diff to see how far you got, then go on from there rather than starting over, and report with tendly_report.";
/// What a worker is told that ended its turn without a report while whoever
/// was to remind it there ended too.
const REMIND: &str = "Your last turn ended without a tendly_report. Report how your work stands now with tendly_report, and start no new work in this turn.";
/// Marks in [`RemoteDispatch::told`] that the person was reminded.
const REMINDED: &str = "\u{1f}away";
/// Starts the detail of a report that says why a ticket elsewhere is held up;
/// the rest is what the super agent is told.
pub(crate) const HELD_UP: &str = "On another machine: ";

// ---- Which run counts.

/// Whether something else took the ticket over from this run: another machine,
/// or a restart. One that still waits to be sent out is queued and keeps the
/// session it goes on from, as a restart here does; from when it is sent, its
/// restarts say so.
pub(crate) fn superseded(row: &RemoteDispatch, ticket: &Ticket) -> bool {
    ticket.machine != Some(row.machine_id)
        || (ticket.stage == TicketStage::Queued && ticket.session_id == Some(row.session_id))
        || ticket
            .restarts
            .iter()
            .any(|restart| restart.from_session_id == Some(row.session_id))
}

/// Whether what a run reports is the ticket's: it is worked on or reviewed, by
/// this run and nothing else.
pub(super) fn bound(row: &RemoteDispatch, ticket: &Ticket) -> bool {
    ticket.session_id == Some(row.session_id)
        && !superseded(row, ticket)
        && matches!(ticket.stage, TicketStage::Running | TicketStage::Review)
}

/// Whether the other machine may have started this run.
pub(super) fn may_have_run(row: &RemoteDispatch) -> bool {
    let status = row.status.as_deref();
    status.is_some_and(|status| !matches!(status, "received" | "start_failed"))
        || row.head.is_some()
        || row.cursor != 0
        || row.view["asked"] == true
}

/// The run that counts for a ticket: the one it is bound to, or else one that may
/// be going on, or else its newest, unless it was restarted since. One that is
/// written down and not taken by the ticket yet stands in for no other.
pub(super) fn current(
    store: &Store,
    ticket: &Ticket,
) -> std::result::Result<Option<RemoteDispatch>, DbError> {
    let mut rows = store.remote_dispatches_of_ticket(ticket.id)?;
    rows.retain(|row| !superseded(row, ticket));
    let at = rows
        .iter()
        .rposition(|row| ticket.session_id == Some(row.session_id))
        .or_else(|| {
            rows.iter().rposition(|row| {
                matches!(
                    row.state,
                    RemoteDispatchState::Starting | RemoteDispatchState::Running
                )
            })
        });
    Ok(match at {
        Some(at) => Some(rows.swap_remove(at)),
        None => rows.pop(),
    })
}

pub(super) async fn current_of(
    state: &AppState,
    ticket: &Ticket,
) -> Result<Option<RemoteDispatch>> {
    let ticket = ticket.clone();
    db(state, move |store| current(store, &ticket)).await
}

/// The commit a ticket's work is at as far as it was reported here.
pub(crate) async fn reported_head(state: &AppState, ticket: &Ticket) -> Option<String> {
    let row = current_of(state, ticket).await.ok()??;
    Some(row.head.unwrap_or(row.base_commit))
}

// ---- Why it cannot be asked.

/// Write down with a run why a call about it came to nothing. Whether that is
/// only because the machine is away.
pub(super) async fn note(state: &AppState, row: &mut RemoteDispatch, trouble: Trouble) -> bool {
    set_refused(row, None);
    match trouble {
        Trouble::Away { why, .. } => {
            row.problem = Some(why);
            return true;
        }
        Trouble::Unpaired(why) => {
            row.problem = Some(why);
            row.lost = true;
        }
        Trouble::Refused(refused) if refused.no_run() => {
            row.problem = Some("it does not know this run; it may have been paired anew".into());
            row.lost = true;
        }
        Trouble::Refused(refused) => {
            let kind = match &*refused.code {
                "not_allowed" => Some("not_allowed"),
                // No Tendly that runs tickets answers without a code.
                "" if matches!(
                    refused.status,
                    StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
                ) =>
                {
                    Some("unsupported")
                }
                _ => None,
            };
            row.problem = Some(refused.message);
            if let Some(kind) = kind {
                match Box::pin(peers::ticket_refusal(state, row.machine_id)).await {
                    Ok(Some(why)) => {
                        row.problem = Some(why);
                        set_refused(row, Some(kind));
                    }
                    // It says that it takes tickets: this passes.
                    Ok(None) => {}
                    Err(()) => set_refused(row, (kind == "not_allowed").then_some(kind)),
                }
            }
        }
    }
    false
}

/// Kept with what the machine said last, so that its next answer clears it.
fn set_refused(row: &mut RemoteDispatch, kind: Option<&str>) {
    if kind.is_some() || row.view.is_object() {
        row.view["refused"] = json!(kind);
    }
}

/// `not_allowed` when the machine lets this one do less than it did, and
/// `unsupported` when its version does not run tickets.
pub(super) fn refused(row: &RemoteDispatch) -> Option<&str> {
    row.problem.as_ref().and(row.view["refused"].as_str())
}

/// Since when nothing was heard of a run whose machine is only away.
fn away_since(row: &RemoteDispatch) -> Option<chrono::DateTime<Utc>> {
    (row.problem.is_some() && !row.lost && refused(row).is_none())
        .then(|| row.answered_at.unwrap_or(row.created_at))
}

pub(super) fn long_away(row: &RemoteDispatch) -> bool {
    away_since(row).is_some_and(|since| Utc::now() - since >= LONG_AWAY)
}

/// The endpoint the worker uses there, as that machine calls it.
pub(super) fn endpoint(row: &RemoteDispatch) -> String {
    let named = row.view["endpoint"]["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty());
    if let Some(name) = named {
        return clip(name, 120);
    }
    let request: Value = row
        .request
        .as_deref()
        .and_then(|request| serde_json::from_str(request).ok())
        .unwrap_or_default();
    request["endpoint_id"].as_str().unwrap_or("?").to_owned()
}

// ---- Messages that may not have arrived.

/// The messages nobody knows of whether the worker got them. One that was
/// delivered after stands in for them.
pub(super) fn undecided(messages: &[DispatchMessage]) -> Vec<&DispatchMessage> {
    let settled = messages
        .iter()
        .rposition(|message| message.delivery == DispatchDelivery::Delivered)
        .map_or(0, |last| last + 1);
    messages[settled..]
        .iter()
        .filter(|message| message.delivery == DispatchDelivery::Uncertain)
        .collect()
}

/// The message that sends `lost` once more: the one that is on its way already,
/// or else the id for a new one. A copy that was lost as well stands for the same
/// message, so that asking for either finds what is on its way for both.
fn once_more(run: Uuid, messages: &[DispatchMessage], lost: Uuid) -> (Uuid, bool) {
    let copy = |first: Uuid, n: usize| message_id(&format!("{run} sends {first} again: {n}"));
    let known = |id: Uuid| messages.iter().find(|message| message.message_id == id);
    // How often it was sent again: the copies are numbered without a gap.
    let copies = |first: Uuid| (0..).map(move |n| copy(first, n)).map_while(known);
    let first = messages
        .iter()
        .map(|message| message.message_id)
        .find(|first| copies(*first).any(|copy| copy.message_id == lost))
        .unwrap_or(lost);
    open_or_next(messages, |n| copy(first, n))
}

/// The message that goes on with a run by saying this, and whether it is on its
/// way already. Only what was sent to go on counts, not any message that says it.
fn says(run: Uuid, messages: &[DispatchMessage], text: &str) -> (Uuid, bool) {
    open_or_next(messages, |n| {
        message_id(&format!("{run} goes on, {n}: {text}"))
    })
}

/// Of messages whose ids are numbered without a gap: the one on its way, or the
/// id of the next one.
fn open_or_next(messages: &[DispatchMessage], id: impl Fn(usize) -> Uuid) -> (Uuid, bool) {
    let known = |id: Uuid| messages.iter().find(|message| message.message_id == id);
    let made: Vec<_> = (0..).map(&id).map_while(known).collect();
    match made.iter().find(|message| message.delivery.open()) {
        Some(message) => (message.message_id, true),
        None => (id(made.len()), false),
    }
}

pub(super) fn excerpt(text: &str) -> String {
    clip(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        EXCERPT,
    )
}

/// Whether the person's decision to go on is on its way.
pub(super) fn going_on(messages: &[DispatchMessage]) -> bool {
    messages
        .iter()
        .any(|message| message.resume && message.delivery.open())
}

/// Why a run cannot be gone on with, if it cannot.
fn cannot_go_on(row: &RemoteDispatch, messages: &[DispatchMessage]) -> Option<String> {
    let name = &row.machine_name;
    if row.lost {
        return Some(format!(
            "Contact with {name} is lost, so the run there cannot be gone on with. Restart the ticket, or cancel it."
        ));
    }
    if refused(row).is_some() {
        return Some(format!(
            "{name}: {} Put that right first, or restart the ticket elsewhere.",
            row.problem.as_deref().unwrap_or_default()
        ));
    }
    if row.state != RemoteDispatchState::Running {
        return Some(format!("The ticket's run on {name} is not going on now."));
    }
    let interrupted = row.status.as_deref() == Some("interrupted");
    if interrupted && row.view["reason"] == "session_deleted" {
        return Some(format!(
            "The worker's session was deleted on {name}, so there is nothing to go on with. Restart the ticket, or cancel it."
        ));
    }
    if !interrupted && undecided(messages).is_empty() {
        return Some(
            "The worker was not interrupted. Send it a message, or restart the ticket.".into(),
        );
    }
    None
}

pub(super) fn can_go_on(row: &RemoteDispatch, messages: &[DispatchMessage]) -> bool {
    !going_on(messages) && cannot_go_on(row, messages).is_none()
}

/// What the person says to go on with an interrupted run, or after a message
/// that may not have arrived.
#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct GoOn {
    /// What the worker is told; a fixed sentence when left out.
    #[serde(default)]
    message: Option<String>,
    /// The message that may not have arrived, to be sent once more under a new
    /// id.
    #[serde(default)]
    resend: Option<Uuid>,
}

impl GoOn {
    pub(crate) fn new(message: Option<String>, resend: Option<Uuid>) -> Self {
        Self { message, resend }
    }
}

/// Go on with a ticket's run: a new message with `resume`, kept until the other
/// machine has it. Asked for again while one is on its way it does nothing.
pub(crate) async fn go_on(state: &AppState, ticket: &Ticket, how: GoOn) -> Result<Value> {
    if ticket.machine.is_none() {
        return Err(ApiError::conflict(
            "This ticket's worker runs on this machine: send it a message, or restart it.",
        ));
    }
    // Once more when something became of the run while this looked at it.
    for _ in 0..3 {
        if let Some(answer) = try_go_on(state, ticket, &how).await? {
            return Ok(answer);
        }
    }
    Err(ApiError::conflict(
        "How the run stands changes just now. Look at the ticket again.",
    ))
}

/// `None` when the run does not stand any more as it was looked at.
async fn try_go_on(state: &AppState, ticket: &Ticket, how: &GoOn) -> Result<Option<Value>> {
    let row = current_of(state, ticket)
        .await?
        .filter(|row| bound(row, ticket));
    let Some(row) = row else {
        return Err(ApiError::conflict(
            "The ticket has no worker on another machine now, so there is nothing to go on with.",
        ));
    };
    let run = row.run_id;
    let messages = db(state, move |store| store.dispatch_messages(run)).await?;
    let answer = |message: Option<Uuid>| {
        json!({
            "continued": ticket.id, "key": ticket.key, "run_id": run,
            "machine_id": row.machine_id, "machine_name": row.machine_name,
            "message_id": message,
            "note": format!(
                "The worker on {} goes on once it has the message; it is sent as soon as that machine can be reached.",
                row.machine_name
            ),
        })
    };
    if going_on(&messages) {
        return Ok(Some(answer(
            messages
                .iter()
                .find(|message| message.resume && message.delivery.open())
                .map(|message| message.message_id),
        )));
    }
    if let Some(why) = cannot_go_on(&row, &messages) {
        return Err(ApiError::conflict(why));
    }
    let said = how.message.clone().filter(|text| !text.trim().is_empty());
    let (text, (id, on_its_way)) = match (said, how.resend) {
        (Some(_), Some(_)) => return Err(ApiError::bad("Give message or resend, not both")),
        (None, Some(lost)) => {
            let known = undecided(&messages);
            let Some(message) = known.iter().find(|message| message.message_id == lost) else {
                return Err(ApiError::conflict(
                    "That message is not one that may have been lost; look at the ticket again.",
                ));
            };
            if message.text.is_empty() {
                return Err(ApiError::conflict(
                    "What that message said is not kept any more. Write it again.",
                ));
            }
            (message.text.clone(), once_more(run, &messages, lost))
        }
        (said, None) => {
            let text = said.unwrap_or_else(|| GO_ON.to_owned());
            let one = says(run, &messages, &text);
            (text, one)
        }
    };
    // It arrives by itself, unless the run was interrupted again: then the same
    // one goes on with it.
    if on_its_way && row.status.as_deref() != Some("interrupted") {
        return Ok(Some(answer(Some(id))));
    }
    if text.len() > MAX_MESSAGE_BYTES || text.contains('\0') {
        return Err(ApiError::bad(format!(
            "message must be at most {MAX_MESSAGE_BYTES} bytes, without NUL"
        )));
    }
    let (status, known) = (row.status.clone(), messages.len());
    let queued = db(state, move |store| {
        store.queue_dispatch_resume(run, id, &text, status.as_deref(), known)
    })
    .await?;
    if !queued {
        return Ok(None);
    }
    look_at(run);
    Ok(Some(answer(Some(id))))
}

// ---- Holding a ticket up.

/// Why a ticket is held up.
pub(super) struct Stop {
    kind: StallKind,
    /// One line for the person.
    reason: String,
    /// What was said there.
    said: Option<String>,
    candidate: Option<String>,
    resets_in: Option<i64>,
}

/// What someone has to look at.
pub(super) struct Found {
    /// The same key is the same news.
    pub(super) key: String,
    pub(super) what: String,
    /// The ticket does not go on by itself.
    pub(super) stop: Option<Stop>,
}

/// How a run stands for whoever follows the ticket.
pub(super) enum Look {
    /// Nothing to tell, and nothing holds the ticket up.
    Fine,
    /// Not known yet: what was told stays told.
    Wait,
    Found(Box<Found>),
}

const CHOICES: &str = "The person decides whether to go on with it (tendly_ticket continue) or to send it out again (tendly_ticket restart with a machine).";
const ANEW: &str = "The person decides: send it out again (tendly_ticket restart with a machine, or an empty string to run it here), or cancel it.";

pub(super) fn look(row: &RemoteDispatch, messages: &[DispatchMessage], settled: bool) -> Look {
    let name = &row.machine_name;
    let reported = |what: &str| row.view[what].as_str().unwrap_or_default().to_owned();
    let found = |key: String, what: String, stop: Option<Stop>| {
        Look::Found(Box::new(Found { key, what, stop }))
    };
    let stop = |kind, reason: String| {
        Some(Stop {
            kind,
            reason,
            said: None,
            candidate: None,
            resets_in: None,
        })
    };
    if row.lost {
        let why = row.problem.clone().unwrap_or_default();
        return found(
            "lost".into(),
            format!("{} {ANEW}", said(row, messages)),
            stop(
                StallKind::Exited,
                format!(
                    "与 {name} 失联：配对已解除或已重新配对，那边不再认得这个任务（{why}）。不会自动重派；没取回的工作留在那台机器上。可以重派到某台机器或本机，或取消工单"
                ),
            ),
        );
    }
    match refused(row) {
        Some("not_allowed") => {
            return found(
                "not_allowed".into(),
                format!("{} {ANEW}", said(row, messages)),
                stop(
                    StallKind::Exited,
                    format!(
                        "{name} 降低了给本机的授权，不再接受工单。到那台机器的“设置 → 机器”把授权改回“也可启动会话”后会自动接上；也可以重派或取消工单"
                    ),
                ),
            );
        }
        Some(_) => {
            return found(
                "unsupported".into(),
                format!("{} {ANEW}", said(row, messages)),
                stop(
                    StallKind::Exited,
                    format!(
                        "{name} 上的 Tendly 版本不支持执行工单。更新那台机器上的 Tendly 后会自动接上；也可以重派或取消工单"
                    ),
                ),
            );
        }
        None => {}
    }
    if let Some(why) = &row.fetch_error {
        return found(
            format!("fetch {why}"),
            format!(
                "it is ready on {name}, but its code could not be fetched, so it is not in review: {why}. It is tried again by itself."
            ),
            None,
        );
    }
    // Something is on its way to the worker that changes how it stands.
    if going_on(messages) {
        return Look::Wait;
    }
    let status = row.status.as_deref();
    let lost_message = undecided(messages)
        .last()
        .filter(|_| !messages.last().is_some_and(|last| last.delivery.open()))
        .copied();
    if status == Some("interrupted") {
        let reason = reported("reason");
        let mut key = format!("interrupted {reason}");
        let mut what = format!("{} {CHOICES}", said(row, &[]));
        let why = match &*reason {
            "restarted" => format!("{name} 上的 Tendly 重启过，任务被打断"),
            "client_exited" => format!("{name} 上的客户端进程已退出，任务被打断"),
            "turn_interrupted" => format!("{name} 上的任务在那边被停下"),
            "session_deleted" => {
                format!("{name} 上的 worker 会话已被删除")
            }
            other => format!("{name} 上的任务被打断（{}）", clip(other, 40)),
        };
        let mut line = if reason == "session_deleted" {
            format!("{why}，不能继续。可以重派或取消工单")
        } else {
            format!(
                "{why}，不会自动继续。可以“继续”（给那边的 worker 发消息接着做），或“重派”（重启工单，可换机器）"
            )
        };
        if let Some(message) = lost_message {
            key.push_str(&format!(" uncertain {}", message.message_id));
            what.push_str(&format!(" {}", uncertain(row, message)));
            line.push_str(&format!(
                "。另外不确定它是否收到消息“{}”",
                excerpt(&message.text)
            ));
        }
        return found(key, what, stop(StallKind::Exited, line));
    }
    if let Some(message) = lost_message {
        // While it works it may well be on what the message says.
        let working = matches!(
            status,
            Some("starting" | "running" | "waiting_for_approval")
        );
        let held = stop(
            StallKind::Exited,
            format!(
                "不确定 {name} 上的 worker 是否收到消息“{}”，不会自动重发。看过它做了什么之后，可以用新消息重发（继续），或重派工单",
                excerpt(&message.text)
            ),
        );
        return found(
            format!(
                "uncertain {}{}",
                message.message_id,
                if working { " working" } else { "" }
            ),
            uncertain(row, message),
            held.filter(|_| !working),
        );
    }
    match status {
        Some("cancelled") => found(
            "cancelled".into(),
            format!("{} {ANEW}", said(row, messages)),
            stop(
                StallKind::Exited,
                format!("{name} 上的任务已被取消。可以重派或取消工单"),
            ),
        ),
        Some("waiting_for_approval") => found(
            "waiting_for_approval".into(),
            format!(
                "its worker waits for approval on {name}; the person decides that there. It is not stuck."
            ),
            None,
        ),
        Some("delivery_failed") if messages.iter().any(|message| message.delivery.open()) => {
            Look::Wait
        }
        Some("delivery_failed") => found(
            format!("delivery_failed {}", reported("last_activity_at")),
            format!(
                "its worker on {name} could not take the last message and has nothing to go on with. Message it again, or restart the ticket."
            ),
            stop(
                StallKind::Failed,
                format!("{name} 上的 worker 没能接收最后一条消息。可以再发一条消息，或重派工单"),
            ),
        ),
        // Whatever ended this way: also a first turn the client turned away.
        Some("finished")
            if row.view["failure"].is_object()
                || (row.view["last_turn"] == "failed" && row.view["reported"] == false) =>
        {
            let failure = &row.view["failure"];
            let kind = serde_json::from_value(failure["kind"].clone())
                .ok()
                .filter(|kind: &StallKind| {
                    kind.holds_endpoint() || matches!(kind, StallKind::Failed | StallKind::Exited)
                })
                .unwrap_or(StallKind::Failed);
            let why = clip(
                failure["message"]
                    .as_str()
                    .unwrap_or("The client failed the turn."),
                600,
            );
            let wait = failure["resets_in_seconds"]
                .as_i64()
                .filter(|wait| (0..=366 * 86_400).contains(wait));
            let place = format!("{name} 的 endpoint {}", endpoint(row));
            found(
                format!("failed {} {why}", reported("last_activity_at")),
                format!(
                    "its worker on {name} (endpoint {}) stopped: {why} To go on, message it once the endpoint works again, or restart the ticket: tendly_ticket restart with a machine and an endpoint_id of that machine.",
                    endpoint(row)
                ),
                Some(Stop {
                    reason: crate::stall::reason(
                        kind,
                        &place,
                        wait.map(chrono::Duration::seconds),
                        &why,
                    ),
                    kind,
                    said: Some(why),
                    candidate: None,
                    resets_in: wait,
                }),
            )
        }
        Some("finished") if row.view["reported"] == false => {
            if !settled || messages.iter().any(|message| message.delivery.open()) {
                return Look::Wait;
            }
            let reply = clip(&reported("last_reply"), crate::stall::CANDIDATE_LIMIT);
            found(
                format!("unreported {}", reported("last_activity_at")),
                format!(
                    "its worker on {name} ended its turn without a report. Message it to report. Its last reply was:\n{}",
                    clip(&reply, 2_000)
                ),
                Some(Stop {
                    kind: StallKind::Unreported,
                    reason: crate::stall::reason(
                        StallKind::Unreported,
                        &format!("{name} 上的 worker"),
                        None,
                        "",
                    ),
                    said: Some(clip(&reply, 600)),
                    candidate: Some(reply).filter(|reply| !reply.trim().is_empty()),
                    resets_in: None,
                }),
            )
        }
        _ => Look::Fine,
    }
}

/// What is said of a message that may not have arrived.
pub(super) fn uncertain(row: &RemoteDispatch, message: &DispatchMessage) -> String {
    let name = &row.machine_name;
    format!(
        "It is not known whether the worker on {name} got the message \"{}\". It is not sent again by itself; look at what the worker did, then send it once more as a new one (tendly_ticket continue with resend), or restart the ticket.",
        excerpt(&message.text)
    )
}

/// Hold a running ticket up for `found`, with one report on why. `news` is false
/// when it was reported before. Whether the ticket is running.
async fn hold_up(state: &AppState, row: &RemoteDispatch, found: &Found, news: bool) -> Result<()> {
    let Some(stop) = &found.stop else {
        return Ok(());
    };
    let _change = CHANGES.lock().await;
    let Some(mut ticket) = ticket_of(state, row.ticket_id)
        .await?
        .filter(|ticket| ticket.stage == TicketStage::Running && bound(row, ticket))
    else {
        return Ok(());
    };
    // Written before Tendly ended, and not noted with the run.
    if ticket.stall.as_ref().is_some_and(|stall| {
        stall.session_id == row.session_id
            && stall.reason == stop.reason
            && stall.detail == stop.said
            && stall.candidate == stop.candidate
    }) {
        return Ok(());
    }
    let now = Utc::now();
    ticket.stall = Some(Stall {
        kind: stop.kind,
        reason: stop.reason.clone(),
        detail: stop.said.clone(),
        session_id: row.session_id,
        // Not one of this machine's.
        endpoint_id: None,
        resets_at: stop
            .resets_in
            .and_then(|wait| now.checked_add_signed(chrono::Duration::seconds(wait))),
        since: now,
        pending_failover: false,
        candidate: stop.candidate.clone(),
    });
    ticket.updated_at = now;
    let (reason, detail) = (
        stop.reason.clone(),
        format!("{STALL_DETAIL_PREFIX}{HELD_UP}{}", found.what),
    );
    db(state, move |store| {
        store.save_worker_stall(
            &ticket,
            news.then_some(NewReport {
                state: ReportState::Blocked,
                summary: &reason,
                detail: Some(&detail),
                question: None,
            }),
        )
    })
    .await?;
    scheduler::wake();
    Ok(())
}

/// Nothing holds the ticket up any more.
async fn let_go(state: &AppState, row: &RemoteDispatch) -> Result<()> {
    let _change = CHANGES.lock().await;
    if let Some(mut ticket) = ticket_of(state, row.ticket_id).await?
        && bound(row, &ticket)
        && ticket.stall.is_some()
    {
        ticket.stall = None;
        ticket.updated_at = Utc::now();
        db(state, move |store| store.update_ticket(&ticket)).await?;
    }
    Ok(())
}

/// See that a ticket says what holds it up, and that the super agent is told
/// once of what needs someone to look.
pub(super) async fn tell(state: &AppState, row: &mut RemoteDispatch, settled: bool) -> Result<()> {
    let Some(ticket) = ticket_of(state, row.ticket_id)
        .await?
        .filter(|ticket| bound(row, ticket))
    else {
        return Ok(());
    };
    let told = row.told.clone().unwrap_or_default();
    let before = told.strip_suffix(REMINDED).unwrap_or(&told).to_owned();
    if away_since(row).is_some() {
        // It comes back by itself. What was told stays told.
        if long_away(row) && !told.ends_with(REMINDED) {
            let what = format!(
                "{} It is not given to another machine by itself. The person decides: wait, cancel the ticket, or restart it (tendly_ticket restart with a machine, or an empty string to run it here).",
                said(row, &[])
            );
            tell_brain(state, row, &what).await?;
            row.told = Some(format!("{told}{REMINDED}"));
            save(state, row).await?;
        }
        return Ok(());
    }
    let run = row.run_id;
    let messages = db(state, move |store| store.dispatch_messages(run)).await?;
    if remind(state, row, &messages, settled).await? {
        return Ok(());
    }
    let key = match look(row, &messages, settled) {
        Look::Wait => before,
        Look::Fine => {
            if ticket.stall.is_some() {
                let_go(state, row).await?;
            }
            String::new()
        }
        Look::Found(found) => {
            let news = found.key != before;
            if found.stop.is_some() && ticket.stage == TicketStage::Running {
                if news || ticket.stall.is_none() {
                    // The report on it tells the super agent.
                    hold_up(state, row, &found, news).await?;
                }
            } else {
                if ticket.stall.is_some() {
                    let_go(state, row).await?;
                }
                if news {
                    tell_brain(state, row, &found.what).await?;
                }
            }
            found.key
        }
    };
    let key = Some(key).filter(|key| !key.is_empty());
    if row.told != key {
        row.told = key;
        save(state, row).await?;
    }
    Ok(())
}

/// A worker that ends its turn without a report is reminded there, once. When
/// that came to nothing because something ended in between, it is reminded from
/// here, once in a run. Whether it was now.
async fn remind(
    state: &AppState,
    row: &RemoteDispatch,
    messages: &[DispatchMessage],
    settled: bool,
) -> Result<bool> {
    if !settled
        || row.status.as_deref() != Some("finished")
        || row.view["reminder_lost"] != true
        || row.view["failure"].is_object()
    {
        return Ok(false);
    }
    let id = message_id(&format!("{} is reminded to report", row.run_id));
    if messages.iter().any(|message| message.message_id == id) {
        return Ok(false);
    }
    let run = row.run_id;
    db(state, move |store| {
        store.queue_dispatch_message(run, id, REMIND)
    })
    .await?;
    look_at(run);
    Ok(true)
}

/// A finished result does not get here although the machine answers: the
/// transfer keeps breaking off. The super agent is told once.
pub(super) async fn tell_broken_off(state: &AppState, row: &mut RemoteDispatch) -> Result<()> {
    const KEY: &str = "fetch broken off";
    if row
        .told
        .as_deref()
        .is_some_and(|told| told.starts_with(KEY))
    {
        return Ok(());
    }
    let what = format!(
        "it is ready on {}, but the transfer of its code keeps breaking off, so it is not in review. It is tried again by itself; nothing is lost.",
        row.machine_name
    );
    tell_brain(state, row, &what).await?;
    row.told = Some(KEY.into());
    save(state, row).await
}

// ---- A reply taken for a report.

/// Take the last reply of a worker that never reported as its ready report,
/// with the code it stands for, as if it had come from there.
pub(crate) async fn adopt(
    state: &AppState,
    ticket: &Ticket,
    summary: &str,
    detail: &str,
) -> Result<()> {
    let gone = || ApiError::conflict("That ticket has no unreported worker to adopt");
    let run = current_of(state, ticket).await?.ok_or_else(gone)?.run_id;
    let _turn = tokio::time::timeout(CALL, turn(run)).await.map_err(|_| {
        ApiError::conflict("The other machine is being asked about this ticket; try again shortly")
    })?;
    // As both are now, with nobody else at it.
    let (now, row) = {
        let id = ticket.id;
        db(state, move |store| {
            let ticket = store.ticket(id)?;
            Ok((ticket, store.remote_dispatch(run)?))
        })
        .await?
    };
    let mut row = row.ok_or_else(gone)?;
    if !now.is_some_and(|now| {
        now.stage == TicketStage::Running
            && bound(&row, &now)
            && now
                .stall
                .is_some_and(|stall| stall.kind == StallKind::Unreported)
    }) {
        return Err(gone());
    }
    let count = |what: &str| row.view[what].as_i64().unwrap_or_default();
    let changed = count("uncommitted") - count("hidden_changes") - count("ignored_files");
    if changed > 0 {
        return Err(ApiError::conflict(format!(
            "{changed} files on {} are not committed, so they would be missing. Message the worker to commit them and report ready.",
            row.machine_name
        )));
    }
    follow::take_adopted(state, &mut row, summary, detail).await?;
    scheduler::wake();
    Ok(())
}

// ---- A restart, and what the run before it left.

/// What of a run is here and what is not, as far as is known.
pub(crate) fn left_there(row: &RemoteDispatch) -> String {
    let name = &row.machine_name;
    let late = row.view["late"] == true;
    let mut text = match &row.head {
        Some(head) if late => format!(
            "Commit {head} was fetched from {name} and is kept on branch {}, not in the ticket.",
            follow::late_branch(row)
        ),
        Some(head) => format!(
            "Commit {head} was fetched from {name} and is kept on branch {}.",
            row.branch
        ),
        None => format!("No commit of it was fetched from {name}."),
    };
    let there = row.view["head"].as_str();
    if let Some(there) =
        there.filter(|there| *there != row.base_commit && Some(*there) != row.head.as_deref())
    {
        text.push_str(&format!(" Commit {} there is not here.", clip(there, 64)));
    }
    if let Some(files) = row.view["uncommitted"].as_i64().filter(|files| *files > 0) {
        text.push_str(&format!(" {files} files there are not committed."));
    }
    if row.state != RemoteDispatchState::Closed {
        if row.lost {
            text.push_str(" Contact with that machine is lost, so what else it did stays there.");
        } else if row.problem.is_some() {
            text.push_str(
                " That machine cannot be asked now: it is told to stop, and what it did until then is fetched beside the ticket, once it can.",
            );
        } else {
            text.push_str(
                " It is told to stop now. What it still has is fetched to a branch of its own, not into the ticket.",
            );
        }
    }
    text
}

/// Whether the restart of a ticket in review may take it from its worker.
pub(crate) async fn at_work(state: &AppState, ticket: &Ticket) -> Result<bool> {
    let row = current_of(state, ticket).await?;
    Ok(row.is_some_and(|row| {
        !row.lost
            && row.problem.is_none()
            && row.state == RemoteDispatchState::Running
            && matches!(
                row.status.as_deref(),
                Some("starting" | "running" | "waiting_for_approval")
            )
    }))
}

/// The run a session stood in for, if it did.
pub(crate) async fn run_of(state: &AppState, session: SessionId) -> Result<Option<RemoteDispatch>> {
    db(state, move |store| {
        store.remote_dispatch_of_session(session)
    })
    .await
}

/// What the worker that takes over is told of the one before, when that was on
/// another machine.
pub(crate) fn ran_there(row: &RemoteDispatch) -> String {
    format!(
        " That worker ran on another machine ({}): what it had not reported ready may be missing here. {}",
        row.machine_name,
        left_there(row)
    )
}

/// The runs a ticket had before it was restarted, newest first.
pub(crate) async fn earlier_runs(state: &AppState, ticket: &Ticket) -> Result<Vec<Value>> {
    if ticket.restarts.is_empty() && ticket.stage != TicketStage::Queued {
        return Ok(Vec::new());
    }
    let id = ticket.id;
    let rows = db(state, move |store| store.remote_dispatches_of_ticket(id)).await?;
    Ok(rows
        .iter()
        .rev()
        .filter(|row| superseded(row, ticket) && may_have_run(row))
        .take(10)
        .map(|row| {
            json!({
                "run_id": row.run_id,
                "machine_id": row.machine_id,
                "machine_name": row.machine_name,
                "session_id": row.session_id,
                "state": row.state,
                // Cancelling it is still to be done there.
                "cancel_pending": row.state != RemoteDispatchState::Closed,
                "lost": row.lost,
                "problem": row.problem,
                "fetch_error": row.fetch_error,
                "updated_at": row.answered_at,
                "branch": row.branch,
                "head": row.head,
                "head_there": row.view["head"],
                "uncommitted": row.view["uncommitted"],
                "message": left_there(row),
                "kept": row.kept,
            })
        })
        .collect())
}

/// Before a restarted ticket is sent out: have its earlier runs told to stop.
/// Another machine that is away, or still sending code, is not waited for: it is
/// told later. The machine the ticket goes to now has to have stopped them. What
/// it waits for if not.
pub(super) async fn stop_earlier(
    state: &AppState,
    ticket: &Ticket,
    machine: Uuid,
) -> Result<Option<String>> {
    let id = ticket.id;
    let rows = db(state, move |store| store.remote_dispatches_of_ticket(id)).await?;
    for row in rows
        .into_iter()
        .filter(|row| row.state != RemoteDispatchState::Closed && superseded(row, ticket))
    {
        let run = row.run_id;
        let away = |machine| AWAY.lock().expect("machines away").contains_key(machine);
        if row.machine_id != machine && away(&row.machine_id) {
            continue;
        }
        // On a task of its own: it is not broken off half way.
        let polled = {
            let state = state.clone();
            let poll: futures_util::future::BoxFuture<'static, _> =
                Box::pin(async move { follow::poll(&state, run, None).await.map(|_| ()) });
            tokio::spawn(poll)
        };
        let _ = tokio::time::timeout(CALL, polled).await;
        if row.machine_id != machine {
            continue;
        }
        let now = db(state, move |store| store.remote_dispatch(run)).await?;
        if now.is_some_and(|now| {
            now.state != RemoteDispatchState::Closed
                && !matches!(now.status.as_deref(), Some("cancelled" | "start_failed"))
        }) {
            return Ok(Some(format!(
                "{} has not stopped the ticket's earlier run yet",
                row.machine_name
            )));
        }
    }
    Ok(None)
}

/// The worker a restarted ticket goes on from, and where that worked.
pub(super) struct Before {
    pub(super) session: Option<Session>,
    pub(super) run: Option<RemoteDispatch>,
}

impl Before {
    /// The branch its commits are on.
    pub(super) fn branch(&self) -> Option<&str> {
        let own = self.session.as_ref()?.checkout_branch.as_deref();
        self.run
            .as_ref()
            .map_or(own, |run| Some(run.branch.as_str()))
            .filter(|branch| !branch.is_empty())
    }
}

/// `None` for a ticket nobody worked on yet. A stand-in whose run was never
/// started did nothing, so the one before it is looked for.
pub(super) async fn before(state: &AppState, ticket: &Ticket) -> Result<Option<Before>> {
    let sessions: Vec<SessionId> = ticket
        .session_id
        .into_iter()
        .chain(
            ticket
                .restarts
                .iter()
                .rev()
                .filter_map(|restart| restart.from_session_id),
        )
        .collect();
    db(state, move |store| {
        for id in sessions {
            let run = store.remote_dispatch_of_session(id)?;
            if run.as_ref().is_some_and(|run| !may_have_run(run)) {
                continue;
            }
            return Ok(Some(Before {
                session: store.get_session(id)?,
                run,
            }));
        }
        Ok(None)
    })
    .await
}

/// What the worker that takes a ticket over on another machine is told of the
/// one before. `at` is the commit it starts from; `fresh` when that is not what
/// the last one left.
pub(super) async fn continuation(
    state: &AppState,
    ticket: &Ticket,
    before: &Before,
    at: &str,
    fresh: bool,
) -> Result<String> {
    let session = before.session.as_ref().map(|session| session.id);
    let (handed_over, message_waits) = match session {
        Some(session) => crate::orchestrator::handed_over(state, ticket.id, session).await?,
        None => (false, false),
    };
    let work = if fresh {
        "Its commits are not available any more, so this is a new worktree without them.".to_owned()
    } else {
        format!(
            "What it committed, up to {at}, is in this worktree; the branch has another name here. What it had not committed is NOT here."
        )
    };
    let ran = before
        .run
        .as_ref()
        .map(|run| format!(" It ran on {}. {}", run.machine_name, left_there(run)))
        .unwrap_or_default();
    Ok(format!(
        "\n\nYou take over this ticket from an earlier worker that {}{}. {work}{ran} Begin with git status and git log to see how far it got, then go on from there rather than starting over.{}",
        if handed_over {
            "handed it over as ready and has stopped since"
        } else {
            "stopped before it was done"
        },
        match session {
            Some(session) => why_stopped(state, session)
                .await?
                .map(|reason| format!(" ({reason})"))
                .unwrap_or_default(),
            None => String::new(),
        },
        if handed_over {
            crate::orchestrator::rework_brief(ticket, message_waits)
        } else {
            String::new()
        }
    ))
}

/// What held a worker up last, going by the report on it.
pub(super) async fn why_stopped(state: &AppState, session: SessionId) -> Result<Option<String>> {
    let report = db(state, move |store| {
        store.last_report_in_state(session, ReportState::Blocked)
    })
    .await?;
    Ok(report
        .filter(|report| {
            report
                .detail
                .as_deref()
                .is_some_and(|detail| detail.starts_with(STALL_DETAIL_PREFIX))
        })
        .map(|report| report.summary))
}

/// What the person has to know of a ticket's last worker once the ticket is
/// restarted with another machine in it, on either side. `None` without one.
pub(crate) async fn restarted_note(
    state: &AppState,
    was: &Ticket,
    now: &Ticket,
) -> Result<Option<String>> {
    if was.machine.is_none() && now.machine.is_none() {
        return Ok(None);
    }
    let mut note = match now.machine {
        Some(machine) => format!(
            "The ticket is sent to {} as a new run once it has a place for it.",
            state.peers.name_of(machine).unwrap_or_default()
        ),
        None => "The ticket goes on on this machine.".to_owned(),
    };
    let Some(session) = was.session_id else {
        return Ok(Some(note));
    };
    if let Some(row) = run_of(state, session).await? {
        note.push(' ');
        note.push_str(&left_there(&row));
    } else if now.machine.is_some()
        && let Some(path) = db(state, move |store| store.get_session(session))
            .await?
            .and_then(|session| session.checkout_path)
    {
        let args = vec!["status".to_owned(), "--porcelain".to_owned()];
        let status = crate::workspace_io::run_git(
            std::path::Path::new(&path),
            args,
            crate::workspace_io::COMMIT_TIMEOUT,
        )
        .await;
        if let Ok((stdout, _, true)) = status {
            let files = String::from_utf8_lossy(&stdout).lines().count();
            if files > 0 {
                note.push_str(&format!(
                    " Its last worker left {files} files uncommitted in {path}. Only commits are sent; those files stay there."
                ));
            }
        }
    }
    Ok(Some(note))
}

/// What becomes of the worker of a ticket that was cancelled, when that is on
/// another machine.
pub(crate) async fn stopped_there(
    state: &AppState,
    session: SessionId,
) -> Result<Option<(bool, String)>> {
    let Some(row) = run_of(state, session).await? else {
        return Ok(None);
    };
    let name = &row.machine_name;
    let over = row.state == RemoteDispatchState::Closed;
    let note = if over {
        format!("The work on {name} is over.")
    } else if row.lost {
        format!(
            "Contact with {name} is lost, so its worker cannot be stopped from here. Look at it there."
        )
    } else if row.problem.is_some() {
        format!(
            "{name} cannot be asked now. Its worker is told to stop as soon as it can be; what it reports until then does not count."
        )
    } else {
        format!("The worker on {name} is told to stop now.")
    };
    let working = !over && matches!(row.status.as_deref(), Some("starting" | "running"));
    Ok(Some((working, format!("{note} {}", left_there(&row)))))
}
