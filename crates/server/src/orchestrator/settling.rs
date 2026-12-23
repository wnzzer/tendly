//! Settling a finished ticket by hand (docs/super-agent.md, "手动结算").
//!
//! A ticket that is done can be stuck short of "delivered": a reviewer that
//! never gives its verdict, or a review that keeps failing and retrying after
//! delivery. Settling ends that:
//!
//! - a ticket waiting for acceptance is delivered with its unmet conditions
//!   overridden, and any review still open is ended. R0/R1 settle at once;
//!   R2/R3 need a reason and the person's confirmation, and keep the override
//!   on record like any other.
//! - a delivered ticket whose review goes on after delivery has that review
//!   ended: the reviewer is stopped, nothing is retried, no failure is
//!   notified, and the condition reads "ended by you".
//!
//! The brain may do either at R0/R1; at R2/R3 the person confirms in the
//! Tendly window first.

use super::*;
use crate::activity::Answer;

/// What settling a ticket needs at its tier: a reason from R2 up.
pub(super) fn gate(tier: RiskTier, reason: Option<&str>) -> Result<(), ApiError> {
    if tier.settle_needs_confirmation() && reason.is_none() {
        return Err(ApiError::bad(format!(
            "Settling an {} ticket needs a reason",
            tier.as_str()
        )));
    }
    Ok(())
}

/// An R2/R3 ticket is delivered only once a person condition is met
/// ([`ticket_conditions_met`]); settling is the person's word, so a ticket
/// planned without one gets it.
pub(super) fn complete_gate(ticket: &mut Ticket) {
    if ticket.tier().requires_review()
        && !ticket
            .acceptance
            .iter()
            .any(|c| c.check == AcceptanceCheck::Person)
    {
        ticket
            .acceptance
            .push(Acceptance::person("Settled as done"));
    }
}

/// The person settled the last open ticket of a requirement: whatever the
/// requirement itself still waited for counts as decided by them, so it
/// is done with its tickets.
pub(super) async fn requirement_conditions(
    state: &AppState,
    id: RequirementId,
    by: Settler,
) -> Result<(), ApiError> {
    if by != Settler::Person {
        return Ok(());
    }
    let (mut requirement, tickets) = load(state, id).await?;
    if requirement.status != RequirementStatus::Active
        || !tickets
            .iter()
            .filter(|t| live(t))
            .all(|t| t.stage == TicketStage::Delivered)
        || requirement.acceptance.iter().all(|c| c.met)
    {
        return Ok(());
    }
    let now = Utc::now();
    for condition in requirement.acceptance.iter_mut().filter(|c| !c.met) {
        condition.met = true;
        condition.met_at = Some(now);
        condition.status = AcceptanceStatus::Passed;
        condition.checked_at = Some(now);
        condition.judged_by = Some(Judge::Person);
        if condition.check != AcceptanceCheck::Person {
            condition.manual = true;
        }
    }
    save_requirement(state, requirement).await?;
    Ok(())
}

/// Stop a ticket's reviewer session once its review was ended: it would
/// otherwise go on spending quota on a verdict nobody takes.
pub(super) async fn stop_reviewer(state: &AppState, id: TicketId) {
    let Ok(ticket) = ticket_record(state, id).await else {
        return;
    };
    let reviewer = crate::verifier::session_of(state, &ticket, AgentRole::Reviewer).await;
    stop_reviewer_session(state, &ticket, reviewer).await;
}

/// The same for a reviewer looked up before the ticket moved to another worker.
pub(super) async fn stop_reviewer_session(
    state: &AppState,
    ticket: &Ticket,
    reviewer: Option<SessionId>,
) {
    let Some(reviewer) = reviewer else {
        return;
    };
    if !crate::agent::live(state, reviewer) {
        return;
    }
    let _guard = state.operations.lock().await;
    if let Err(error) = crate::session_routes::stop_session_locked(state, reviewer).await {
        tracing::warn!(session = %reviewer, ticket = %ticket.key, "could not stop the reviewer of a ticket: {}", error.message);
    }
}

/// End a delivered ticket's review that goes on after delivery. `None` when
/// it had none open.
async fn end_review(
    state: &AppState,
    id: TicketId,
    by: Settler,
) -> Result<Option<Ticket>, ApiError> {
    let dispatch = crate::verifier::ReviewDispatch::wait(id).await;
    let saved = {
        let _change = CHANGES.lock().await;
        let mut ticket = ticket_record(state, id).await?;
        if ticket.stage != TicketStage::Delivered {
            return Err(ApiError::conflict(format!(
                "Ticket {} is not delivered; settle it to deliver it and end its review",
                ticket.key
            )));
        }
        if !crate::verifier::review_endable(&ticket) {
            return Ok(None);
        }
        crate::verifier::end_reviews(&mut ticket, by, Utc::now());
        save_ticket(state, ticket).await?
    };
    drop(dispatch);
    stop_reviewer(state, id).await;
    Ok(Some(saved))
}

/// What settling did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Delivered,
    ReviewEnded,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Delivered => "delivered",
            Outcome::ReviewEnded => "review_ended",
        }
    }
}

/// Settle one ticket, by stage. The caller has checked the tier's
/// confirmation.
async fn settle_ticket(
    state: &AppState,
    ticket: &Ticket,
    reason: Option<String>,
    by: Settler,
) -> Result<Outcome, ApiError> {
    match ticket.stage {
        TicketStage::Review => {
            let report = ticket_handoff_report(state, ticket)
                .await?
                .map(|report| report.id);
            accept_ticket(
                state,
                ticket.id,
                AcceptInput {
                    force: true,
                    report_id: report,
                    reason,
                },
                Override::Settle(by),
            )
            .await?;
            Ok(Outcome::Delivered)
        }
        TicketStage::Delivered => match end_review(state, ticket.id, by).await? {
            Some(_) => Ok(Outcome::ReviewEnded),
            None => Err(ApiError::conflict(format!(
                "Ticket {} is already settled: delivered, with no review open",
                ticket.key
            ))),
        },
        _ => Err(ApiError::conflict(format!(
            "Ticket {} has not handed anything over yet; only a ticket waiting for acceptance, or a delivered one with a review open, can be settled",
            ticket.key
        ))),
    }
}

/// Whether the person can settle this ticket now, and what it would do:
/// shown on the ticket so the row and details offer the right action.
pub(super) fn settle_view(ticket: &Ticket) -> Value {
    match ticket.stage {
        TicketStage::Review => json!({
            "action": "settle",
            "confirm": ticket.tier().settle_needs_confirmation(),
        }),
        TicketStage::Delivered if crate::verifier::review_endable(ticket) => json!({
            "action": "end_review",
            "confirm": false,
        }),
        _ => Value::Null,
    }
}

fn tell_brain(state: &AppState, requirement: &Requirement, text: String) {
    crate::scheduler::notify_brain(
        state,
        requirement.brain_session_id,
        Ref::uuid(RefKind::Requirement, requirement.id),
        text,
    );
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct SettleInput {
    #[serde(default)]
    reason: Option<String>,
    /// The person read what they settle (R2/R3).
    #[serde(default)]
    confirmed: bool,
}

/// `POST /api/orchestrator/tickets/:id/settle`: the person settles a
/// finished ticket.
pub(super) async fn settle_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let input: SettleInput = if body.iter().all(u8::is_ascii_whitespace) {
        SettleInput::default()
    } else {
        serde_json::from_slice::<Option<SettleInput>>(&body)
            .map_err(|error| ApiError::bad(error.to_string()))?
            .unwrap_or_default()
    };
    let ticket = ticket_record(&state, id).await?;
    let tier = ticket.tier();
    let reason = risk_reason(input.reason)?;
    if ticket.stage == TicketStage::Review {
        gate(tier, reason.as_deref())?;
        if tier.settle_needs_confirmation() && !input.confirmed {
            return Err(ApiError::bad(format!(
                "Confirm settling an {} ticket (confirmed: true)",
                tier.as_str()
            )));
        }
    }
    let outcome = settle_ticket(&state, &ticket, reason.clone(), Settler::Person).await?;
    let (requirement, tickets) = load(&state, ticket.requirement_id).await?;
    tell_brain(
        &state,
        &requirement,
        match outcome {
            Outcome::Delivered => format!(
                "\n- Ticket {} \"{}\": the person settled it as done; any review still open was ended.{}",
                ticket.key,
                ticket.title,
                reason
                    .map(|reason| format!(" Reason: {reason}"))
                    .unwrap_or_default()
            ),
            Outcome::ReviewEnded => format!(
                "\n- Ticket {} \"{}\": the person ended its review after delivery.",
                ticket.key, ticket.title
            ),
        },
    );
    crate::scheduler::wake();
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EndReviewInput {
    ticket_ids: Vec<TicketId>,
}

/// End the reviews of several delivered tickets at once. Each ticket is
/// ended or skipped on its own; one that cannot be ended does not hold up
/// the rest.
async fn end_many(state: &AppState, ids: &[TicketId], by: Settler) -> Value {
    let mut ended = Vec::new();
    let mut skipped = Vec::new();
    for &id in ids {
        let key = ticket_record(state, id)
            .await
            .map(|ticket| ticket.key)
            .unwrap_or_default();
        match end_review(state, id, by).await {
            Ok(Some(_)) => ended.push(json!({ "ticket_id": id, "key": key })),
            Ok(None) => skipped
                .push(json!({ "ticket_id": id, "key": key, "reason": "No review is open on it" })),
            Err(error) => {
                skipped.push(json!({ "ticket_id": id, "key": key, "reason": error.message }))
            }
        }
    }
    json!({ "ended": ended, "skipped": skipped })
}

/// `POST /api/orchestrator/tickets/end-review`: the person ends the reviews
/// still going on after delivery, for one or many tickets.
pub(super) async fn end_review_route(
    State(state): State<AppState>,
    Json(input): Json<EndReviewInput>,
) -> Result<Json<Value>, ApiError> {
    if input.ticket_ids.is_empty() {
        return Err(ApiError::bad("ticket_ids is empty"));
    }
    if input.ticket_ids.len() > 200 {
        return Err(ApiError::bad("At most 200 tickets at once"));
    }
    let result = end_many(&state, &input.ticket_ids, Settler::Person).await;
    let mut by_requirement: BTreeMap<RequirementId, Vec<String>> = BTreeMap::new();
    for entry in result["ended"].as_array().into_iter().flatten() {
        let Some(id) = entry["ticket_id"].as_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        if let Ok(ticket) = ticket_record(&state, id).await {
            by_requirement
                .entry(ticket.requirement_id)
                .or_default()
                .push(ticket.key);
        }
    }
    for (id, keys) in by_requirement {
        if let Ok((requirement, _)) = load(&state, id).await {
            tell_brain(
                &state,
                &requirement,
                format!(
                    "\n- Requirement \"{}\": the person ended the review of delivered ticket(s) {}.",
                    requirement.title,
                    keys.join(", ")
                ),
            );
        }
    }
    crate::scheduler::wake();
    Ok(Json(result))
}

/// Ask the person to confirm a settle the brain asked for at R2/R3.
async fn confirm_with_person(
    state: &AppState,
    brain: SessionId,
    title: &str,
    values: Value,
    rows: Vec<(&str, String)>,
) -> Result<(), ApiError> {
    let who = crate::agent_config::who(state, Caller::Session(brain)).await;
    let answer = state
        .activity
        .ask(
            who,
            title,
            values,
            rows,
            vec!["Unmet conditions are overridden and kept on record; any review still open is ended."],
            None,
        )
        .await?;
    match answer {
        Answer::Approved { .. } => Ok(()),
        Answer::Declined => Err(ApiError::conflict(
            "The person declined. Nothing was changed.",
        )),
    }
}

fn stage_text(ticket: &Ticket) -> String {
    match ticket.stage {
        TicketStage::Review => "Waiting for acceptance".to_owned(),
        TicketStage::Delivered => "Delivered, review still open".to_owned(),
        _ => format!("{:?}", ticket.stage),
    }
}

/// The brain's `tendly_ticket settle`.
pub(super) async fn brain_settle(
    state: &AppState,
    brain: SessionId,
    id: TicketId,
    reason: Option<String>,
) -> Result<Value, ApiError> {
    let ticket = ticket_record(state, id).await?;
    owned(state, brain, ticket.requirement_id).await?;
    let tier = ticket.tier();
    let reason = risk_reason(reason)?;
    let by = if tier.settle_needs_confirmation() {
        if ticket.stage == TicketStage::Review {
            gate(tier, reason.as_deref())?;
        }
        if settle_view(&ticket).is_null() {
            return Err(ApiError::conflict(format!(
                "Ticket {} has nothing to settle: it is neither waiting for acceptance nor delivered with a review open",
                ticket.key
            )));
        }
        confirm_with_person(
            state,
            brain,
            "Settle {tier} ticket {key} as done",
            json!({ "tier": tier.as_str(), "key": ticket.key }),
            vec![
                ("Ticket", format!("{} {}", ticket.key, ticket.title)),
                ("Now", stage_text(&ticket)),
                ("Reason", reason.clone().unwrap_or_default()),
            ],
        )
        .await?;
        Settler::Person
    } else {
        Settler::Brain
    };
    // The person may have acted while the window asked.
    let ticket = ticket_record(state, id).await?;
    let outcome = settle_ticket(state, &ticket, reason, by).await?;
    Ok(json!({
        "settled": id,
        "key": ticket.key,
        "outcome": outcome.as_str(),
        "confirmed_by_person": by == Settler::Person,
    }))
}

/// The brain's `tendly_ticket end_review`.
pub(super) async fn brain_end_review(
    state: &AppState,
    brain: SessionId,
    ids: Vec<TicketId>,
) -> Result<Value, ApiError> {
    if ids.is_empty() {
        return Err(ApiError::bad("end_review needs ticket_id or ticket_ids"));
    }
    let mut tickets = Vec::new();
    for &id in &ids {
        let ticket = ticket_record(state, id).await?;
        owned(state, brain, ticket.requirement_id).await?;
        if tickets.iter().any(|t: &Ticket| t.id == id) {
            continue;
        }
        tickets.push(ticket);
    }
    let sensitive: Vec<&Ticket> = tickets
        .iter()
        .filter(|t| t.tier().settle_needs_confirmation())
        .collect();
    let mut confirmed = HashSet::new();
    if !sensitive.is_empty() {
        let keys = sensitive
            .iter()
            .map(|t| format!("{} ({})", t.key, t.tier().as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        confirm_with_person(
            state,
            brain,
            "End the review of {keys}",
            json!({ "keys": keys }),
            sensitive
                .iter()
                .map(|t| {
                    (
                        "Ticket",
                        format!("{} {} · {}", t.key, t.title, stage_text(t)),
                    )
                })
                .collect(),
        )
        .await?;
        confirmed.extend(sensitive.iter().map(|t| t.id));
    }
    let mut ended = Vec::new();
    let mut skipped = Vec::new();
    for ticket in &tickets {
        let by = if confirmed.contains(&ticket.id) {
            Settler::Person
        } else {
            Settler::Brain
        };
        let result = end_many(state, &[ticket.id], by).await;
        ended.extend(result["ended"].as_array().cloned().unwrap_or_default());
        skipped.extend(result["skipped"].as_array().cloned().unwrap_or_default());
    }
    Ok(json!({ "ended": ended, "skipped": skipped }))
}
