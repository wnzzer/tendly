//! Who holds a slot. The scheduler, the reviewer dispatch, the settings view
//! and `tendly_status` all count with [`holders`], so the number on screen is
//! the number a start is decided by. Tickets worked on for another machine take
//! slots of the same limits and are counted beside them (crate::remote_runs).
//!
//! A slot is held by a session that works: a running ticket's worker, a
//! reviewer judging a round, and a worker of a ticket in review that repairs
//! or answers. One that waits for a person, or is idle, holds none. Super
//! agents and the person's own sessions never do.
//!
//! A worker on another machine takes no slot here, nor a place on an endpoint
//! of this one. It counts only towards what its requirement may run at once,
//! if that has a limit of its own. Its review runs here and takes a slot.
//!
//! A worker that hands its ticket over lets go of its slot with the report,
//! not at the end of that turn. So the review can take the slot at once, and
//! with a single slot the work, its review and its repair take turns.

use crate::{ApiError, AppState, agent_sessions::activity, db, endpoint_routing::Waiting};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tendly_domain::{Ref, RefKind, ReportState, SessionId, Ticket, TicketId, TicketStage};
use uuid::Uuid;

/// What the holder of a slot does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Work {
    Worker,
    Review,
    /// A worker of a ticket in review: repairing what the review blocked, or
    /// answering a message.
    Repair,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Holder {
    pub(crate) id: TicketId,
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) requirement_id: Uuid,
    /// The endpoint of the session that works: a reviewer's own, not its
    /// worker's.
    pub(crate) endpoint_id: Option<Uuid>,
    pub(crate) work: Work,
    /// The machine it works on, when that is not this one: no slot is taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) machine: Option<Uuid>,
}

impl Holder {
    pub(crate) fn new(ticket: &Ticket, work: Work, endpoint_id: Option<Uuid>) -> Self {
        Self {
            id: ticket.id,
            key: ticket.key.clone(),
            title: ticket.title.clone(),
            requirement_id: ticket.requirement_id,
            endpoint_id,
            work,
            machine: ticket.machine.filter(|_| work != Work::Review),
        }
    }
}

/// A review or repair that is due but does not run yet. New tickets leave
/// room for it.
#[derive(Clone, Debug)]
pub(crate) struct Due {
    pub(crate) requirement: Uuid,
    /// What it was found to wait for, when it was already refused a slot.
    pub(crate) waits_for: Option<&'static str>,
    /// The endpoints that are full for it, or the one its worker is on.
    pub(crate) endpoints: Vec<Uuid>,
}

/// How long a handed-over ticket may take to ask for its review.
const HANDOVER: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(crate) struct Slots(Arc<Inner>);

#[derive(Default)]
struct Inner {
    admission: tokio::sync::Mutex<()>,
    reserved: Mutex<HashMap<(TicketId, Work), Holder>>,
    handed_over: Mutex<HashMap<TicketId, Instant>>,
}

/// A slot given to a session that is being started. It counts until dropped;
/// by then the session itself does.
pub(crate) struct Reservation(Slots, (TicketId, Work));

impl Drop for Reservation {
    fn drop(&mut self) {
        self.0
            .0
            .reserved
            .lock()
            .expect("reserved slots")
            .remove(&self.1);
    }
}

impl Slots {
    /// Held from counting the free slots to taking one, so that two starts
    /// never take the same. Take it before `CHANGES`, never after.
    pub(crate) async fn admission(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.admission.lock().await
    }

    pub(crate) fn reserve(&self, holder: Holder) -> Reservation {
        let key = (holder.id, holder.work);
        self.0
            .reserved
            .lock()
            .expect("reserved slots")
            .insert(key, holder);
        Reservation(self.clone(), key)
    }

    fn reserved(&self) -> Vec<Holder> {
        self.0
            .reserved
            .lock()
            .expect("reserved slots")
            .values()
            .cloned()
            .collect()
    }

    /// A worker reported ready: its review is due from now on, though it is
    /// asked for only after the ticket's other checks were started.
    pub(crate) fn handing_over(&self, ticket: TicketId) {
        self.0
            .handed_over
            .lock()
            .expect("handed over")
            .insert(ticket, Instant::now());
    }

    pub(crate) fn handed_over(&self, ticket: TicketId) {
        self.0
            .handed_over
            .lock()
            .expect("handed over")
            .remove(&ticket);
    }

    fn is_handing_over(&self, ticket: TicketId) -> bool {
        self.0
            .handed_over
            .lock()
            .expect("handed over")
            .get(&ticket)
            .is_some_and(|at| at.elapsed() < HANDOVER)
    }
}

fn working(state: &AppState, session: SessionId) -> bool {
    matches!(activity(state, session), "working" | "starting")
}

/// Whether a running ticket's worker waits for a person: for an approval, or
/// between turns for an answer to its report.
async fn waits_for_person(state: &AppState, ticket: &Ticket) -> Result<bool, ApiError> {
    let Some(session) = ticket.session_id else {
        return Ok(false);
    };
    Ok(match activity(state, session) {
        "waiting_for_approval" => true,
        "idle" | "stopped" => crate::stall::waiting_on_report(state, session).await?,
        _ => false,
    })
}

/// Whether the worker of a ticket in review works again: in a turn that began
/// after it reported ready, or about to begin one on the review's blockers.
async fn reworking(state: &AppState, ticket: &Ticket) -> Result<bool, ApiError> {
    let Some(session) = ticket.session_id else {
        return Ok(false);
    };
    match activity(state, session) {
        "stopped" | "waiting_for_approval" => return Ok(false),
        "idle" => {}
        _ => {
            let ready = db(state, move |store| {
                store.last_report_in_state(session, ReportState::Ready)
            })
            .await?;
            let started = state
                .chats
                .get(session)
                .and_then(|chat| chat.turn_started_at());
            // A message just sent has no turn yet: that turn is a new one.
            if started
                .zip(ready)
                .is_none_or(|(started, ready)| started > ready.created_at)
            {
                return Ok(true);
            }
        }
    }
    repair_on_its_way(state, ticket).await
}

/// Whether the review's blockers wait to be given to the ticket's worker.
pub(crate) async fn repair_on_its_way(state: &AppState, ticket: &Ticket) -> Result<bool, ApiError> {
    let Some(message) = crate::verifier::repair_message(ticket) else {
        return Ok(false);
    };
    let reference = Ref::uuid(RefKind::Message, message);
    Ok(db(state, move |store| store.message_status(&reference))
        .await?
        .is_some_and(|status| {
            matches!(
                status["delivery"].as_str(),
                Some("parked" | "queued" | "dispatching")
            )
        }))
}

/// Tickets that may have a review or a repair, before and after delivery.
async fn in_review(state: &AppState) -> Result<Vec<Ticket>, ApiError> {
    db(state, |store| {
        let mut tickets = store.tickets_in_stage(TicketStage::Review)?;
        tickets.extend(store.delivered_reviews()?);
        Ok(tickets)
    })
    .await
}

/// Every slot taken now, across every super agent, and the tickets that are
/// worked on elsewhere ([`Holder::machine`]).
pub(crate) async fn holders(state: &AppState) -> Result<Vec<Holder>, ApiError> {
    // Read before the ledger: one whose session starts meanwhile is then seen
    // twice, which is sorted out here, and never missed.
    let mut found = state.slots.reserved();
    let mut add = |holder: Holder| {
        if !found
            .iter()
            .any(|other| other.id == holder.id && other.work == holder.work)
        {
            found.push(holder);
        }
    };
    for ticket in db(state, |store| store.tickets_in_stage(TicketStage::Running)).await? {
        let works = match ticket.machine {
            Some(_) => crate::remote_dispatch::working(state, &ticket).await?,
            None => ticket.stall.is_none() && !waits_for_person(state, &ticket).await?,
        };
        if works {
            add(Holder::new(&ticket, Work::Worker, ticket.endpoint_id));
        }
    }
    for ticket in in_review(state).await? {
        if let Some(reviewer) = crate::verifier::active_reviewer(state, &ticket).await
            && working(state, reviewer)
        {
            let endpoint = db(state, move |store| store.get_session(reviewer))
                .await?
                .and_then(|session| session.endpoint_profile_id);
            add(Holder::new(&ticket, Work::Review, endpoint));
        }
        let repairs = ticket.stage == TicketStage::Review
            && match ticket.machine {
                Some(_) => crate::remote_dispatch::working(state, &ticket).await?,
                None => reworking(state, &ticket).await?,
            };
        if repairs {
            add(Holder::new(&ticket, Work::Repair, ticket.endpoint_id));
        }
    }
    Ok(found)
}

/// The reviews and repairs that are due and do not hold a slot yet.
pub(crate) async fn due(state: &AppState, holders: &[Holder]) -> Result<Vec<Due>, ApiError> {
    let mut due = Vec::new();
    for ticket in in_review(state).await? {
        let review = crate::verifier::review_due(&ticket)
            || (state.slots.is_handing_over(ticket.id)
                && crate::verifier::review_undecided(&ticket));
        // One on another machine needs no slot of this one.
        let repair = ticket.machine.is_none() && crate::verifier::repair_due(&ticket);
        let work = if review { Work::Review } else { Work::Repair };
        if !(review || repair)
            || holders
                .iter()
                .any(|holder| holder.id == ticket.id && holder.work == work)
        {
            continue;
        }
        // Its reviewer waits for a person: no slot helps it now.
        if review
            && let Some(reviewer) =
                crate::verifier::session_of(state, &ticket, tendly_domain::AgentRole::Reviewer)
                    .await
            && activity(state, reviewer) == "waiting_for_approval"
        {
            continue;
        }
        let waiting = crate::scheduler::waiting_for(ticket.id);
        let mut endpoints = waiting
            .as_ref()
            .map(|waiting| waiting.endpoints.clone())
            .unwrap_or_default();
        if !review && endpoints.is_empty() {
            endpoints.extend(ticket.endpoint_id);
        }
        due.push(Due {
            requirement: ticket.requirement_id,
            waits_for: waiting.map(|waiting| waiting.kind),
            endpoints,
        });
    }
    Ok(due)
}

impl Due {
    /// Whether it could take any slot of the whole limit: not while it only
    /// waits for its endpoint or its requirement.
    pub(crate) fn wants_any(&self) -> bool {
        !matches!(
            self.waits_for,
            Some("endpoint_slots" | "account_slots" | "requirement_slots")
        )
    }

    pub(crate) fn wants_requirement(&self, requirement: Uuid) -> bool {
        self.requirement == requirement
            && !matches!(self.waits_for, Some("endpoint_slots" | "account_slots"))
    }
}

/// What a ticket's review or repair waits for, while it waits for a slot.
pub(crate) fn waiting(ticket: &Ticket) -> Option<Waiting> {
    (crate::verifier::review_due(ticket) || crate::verifier::repair_due(ticket))
        .then(|| crate::scheduler::waiting_for(ticket.id))
        .flatten()
}

/// The slots taken, as the settings view and `tendly_status` show them.
#[derive(Serialize)]
pub(crate) struct InUse {
    total: usize,
    /// Of `total`, reviewers judging a round.
    reviews: usize,
    /// Of `total`, workers of tickets in review that repair or answer.
    repairs: usize,
    /// Of `total`, tickets of other machines.
    #[serde(skip_serializing_if = "is_zero")]
    remote_runs: usize,
    by_endpoint: HashMap<Uuid, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tickets: Option<Vec<Holder>>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl InUse {
    pub(crate) fn new(mut holders: Vec<Holder>, remote: &[Option<Uuid>], named: bool) -> Self {
        holders.retain(|holder| holder.machine.is_none());
        let count = |work| holders.iter().filter(|holder| holder.work == work).count();
        let mut by_endpoint = HashMap::new();
        let local = holders.iter().map(|holder| holder.endpoint_id);
        for endpoint in local.chain(remote.iter().copied()).flatten() {
            *by_endpoint.entry(endpoint).or_default() += 1;
        }
        Self {
            total: holders.len() + remote.len(),
            reviews: count(Work::Review),
            repairs: count(Work::Repair),
            remote_runs: remote.len(),
            by_endpoint,
            tickets: named.then_some(holders),
        }
    }
}
