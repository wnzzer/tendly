use super::*;
use tendly_domain::{Deliverable, Ref, RefKind, ReportState, ReviewRetry};

fn control(ticket: &Ticket) -> Option<&ReviewRetry> {
    ticket
        .acceptance
        .iter()
        .find(|c| c.check == AcceptanceCheck::Review)?
        .review_retry
        .as_ref()
}

fn control_mut(ticket: &mut Ticket) -> &mut ReviewRetry {
    ticket
        .acceptance
        .iter_mut()
        .find(|c| c.check == AcceptanceCheck::Review)
        .expect("ticket with a review condition")
        .review_retry
        .get_or_insert_default()
}

fn blockers(ticket: &Ticket) -> Vec<&str> {
    ticket
        .acceptance
        .iter()
        .filter(|c| c.check == AcceptanceCheck::Review && c.status == AcceptanceStatus::Failed)
        .filter_map(|c| {
            c.verifier
                .as_ref()
                .filter(|note| note.verdict == Verdict::Blocking)
        })
        .flat_map(|note| note.issues.iter().map(String::as_str))
        .collect()
}

/// Whether automatic repair is still working through a blocking review: the
/// worker has (or will be sent) the blockers, and nobody stopped the loop.
pub(super) fn repairing(ticket: &Ticket) -> bool {
    !blockers(ticket).is_empty()
        && control(ticket).is_none_or(|retry| retry.repair_stopped.is_none())
}

/// The repair message on its way to the worker or being worked on.
pub(crate) fn repair_message(ticket: &Ticket) -> Option<Uuid> {
    (ticket.stage == TicketStage::Review)
        .then(|| control(ticket)?.repair_message)
        .flatten()
}

/// Blockers that automatic repair has yet to send to the worker.
pub(crate) fn repair_due(ticket: &Ticket) -> bool {
    ticket.stage == TicketStage::Review
        && repairing(ticket)
        && repair_message(ticket).is_none()
        && ticket.deliverable == Deliverable::Code
        && control(ticket).map_or(0, |retry| retry.repair_attempts) < ticket.tier().repair_limit()
        && !review_open(ticket)
}

/// A review that runs or is still to run comes before any repair.
fn review_open(ticket: &Ticket) -> bool {
    ticket.acceptance.iter().any(|c| {
        is_running_review(c)
            || requested_review(c)
            || (needs_review(c) && c.status == AcceptanceStatus::Pending)
    })
}

/// Why the worker cannot begin its repair yet, if every slot it could use is
/// taken. One that is already in a turn has its slot.
async fn no_slot(state: &AppState, ticket: &Ticket) -> Result<Option<Waiting>, ApiError> {
    let pool = Pool::load(state).await?;
    if pool
        .running
        .iter()
        .chain(&pool.elsewhere)
        .any(|holder| holder.id == ticket.id && holder.work == Work::Repair)
    {
        return Ok(None);
    }
    let limits = crate::scheduler::settings(state);
    if ticket.machine.is_some() {
        return Ok(pool
            .room_elsewhere(&limits, ticket.requirement_id)
            .err()
            .map(|wait| *wait));
    }
    if let Err(wait) = pool.room(&limits, ticket.requirement_id, Start::Review) {
        return Ok(Some(*wait));
    }
    let Some(profile) = pool
        .profiles
        .iter()
        .find(|profile| Some(profile.id) == ticket.endpoint_id)
    else {
        return Ok(None);
    };
    Ok(pool
        .capacity(profile, &limits, None, Start::Review)
        .err()
        .map(|wait| {
            let mut wait = wait.on(&profile.name);
            wait.endpoints.push(profile.id);
            wait
        }))
}

fn summaries(ticket: &Ticket) -> String {
    ticket
        .acceptance
        .iter()
        .filter_map(|c| c.review_retry.as_ref().map(|retry| (c, retry)))
        .flat_map(|(c, retry)| {
            retry.rounds.iter().enumerate().map(move |(index, round)| {
                format!(
                    "{} · round {}: {}\n{}",
                    c.label,
                    index + 1,
                    round.summary,
                    round.issues.join("\n")
                )
            })
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn repair_job(ticket: &Ticket, issues: &[&str]) -> String {
    format!(
        "Review of {} found {} blocking items. Fix only these items. Leave everything else unchanged. Commit the fixes and report ready. If you disagree, report waiting and explain why.\n\n- {}",
        ticket.key,
        issues.len(),
        issues.join("\n- "),
    )
}

fn attribute_issue<'a>(
    issue: &str,
    constituents: &'a [ConstituentInfo],
) -> Option<&'a ConstituentInfo> {
    let trimmed = issue.trim();
    for item in constituents {
        let bracket = format!("[{}]", item.key);
        let colon = format!("{}:", item.key);
        if trimmed.starts_with(&bracket)
            || trimmed.starts_with(&colon)
            || trimmed.contains(&format!("ticket {}", item.key))
        {
            return Some(item);
        }
    }
    constituents
        .iter()
        .filter_map(|item| {
            item.files
                .iter()
                .filter(|path| !path.is_empty() && trimmed.contains(path.as_str()))
                .map(|path| path.len())
                .max()
                .map(|score| (score, item))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, item)| item)
}

fn attributed_issues(issues: &[&str], constituents: &[ConstituentInfo]) -> Vec<String> {
    if constituents.is_empty() {
        return issues.iter().map(|s| (*s).to_owned()).collect();
    }
    issues
        .iter()
        .map(|issue| match attribute_issue(issue, constituents) {
            Some(item) => {
                let bracket = format!("[{}]", item.key);
                if issue.trim_start().starts_with(&bracket) {
                    format!("{issue} (constituent: {} · {})", item.key, item.title)
                } else {
                    format!("[{} · {}] {issue}", item.key, item.title)
                }
            }
            None => (*issue).to_owned(),
        })
        .collect()
}

async fn escalate(state: &AppState, mut ticket: Ticket, reason: String) -> Result<(), ApiError> {
    let retry = control_mut(&mut ticket);
    retry.repair_message = None;
    retry.repair_stopped = Some(reason.clone());
    let ticket = crate::orchestrator::save_ticket(state, ticket).await?;
    let mut failures = Vec::new();
    let constituents = if ticket.integration {
        integration_constituents(state, &ticket).await
    } else {
        Vec::new()
    };
    if let Some(condition) = ticket
        .acceptance
        .iter()
        .find(|c| c.check == AcceptanceCheck::Review && c.status == AcceptanceStatus::Failed)
    {
        let mut item = crate::orchestrator::failed_item(condition);
        let extra = if !constituents.is_empty() {
            let attributed = condition
                .verifier
                .as_ref()
                .map(|v| {
                    let refs: Vec<&str> = v.issues.iter().map(String::as_str).collect();
                    attributed_issues(&refs, &constituents)
                })
                .unwrap_or_default();
            if attributed.is_empty() {
                String::new()
            } else {
                format!("\nAttributed blockers:\n- {}", attributed.join("\n- "))
            }
        } else {
            String::new()
        };
        item.analysis = Some(format!(
            "{}\nAutomatic repair stopped: {reason}{extra}\n\nReview rounds:\n{}",
            item.analysis.unwrap_or_default(),
            summaries(&ticket)
        ));
        failures.push(item);
    }
    tell_brain(state, &ticket, failures).await;
    Ok(())
}

pub(super) async fn reconcile(state: &AppState, id: TicketId) -> Result<(), ApiError> {
    // Held until the message is queued: from then on the repair counts.
    let _admission = state.slots.admission().await;
    let _change = CHANGES.lock().await;
    let mut ticket = crate::orchestrator::ticket_record(state, id).await?;
    if ticket.stage != TicketStage::Review {
        return Ok(());
    }
    let issues = blockers(&ticket);
    if issues.is_empty()
        || control(&ticket).is_some_and(|retry| retry.repair_stopped.is_some())
        || review_open(&ticket)
    {
        return Ok(());
    }
    let worker = match ticket.session_id {
        Some(id) if ticket.machine.is_some() => crate::remote_dispatch::reachable(state, id)
            .await?
            .then_some(id),
        bound => bound.filter(|id| state.chats.get(*id).is_some_and(|chat| chat.running())),
    };
    let Some(worker) = worker else {
        return escalate(state, ticket, "The worker session is gone.".into()).await;
    };
    if let Some(message) = control(&ticket).and_then(|retry| retry.repair_message) {
        let reference = Ref::uuid(RefKind::Message, message);
        match db(state, move |store| store.message_status(&reference))
            .await?
            .as_ref()
            .and_then(|status| status["delivery"].as_str())
        {
            Some("closed" | "uncertain") => {
                return escalate(
                    state,
                    ticket,
                    "The repair message could not reach its worker.".into(),
                )
                .await;
            }
            Some(_) => return Ok(()),
            None => {
                return crate::conversations::routing::queue_review_repair(
                    state,
                    worker,
                    message,
                    repair_job(&ticket, &issues),
                    id,
                )
                .await;
            }
        }
    }
    if ticket.deliverable != Deliverable::Code {
        return escalate(
            state,
            ticket,
            "Automatic review repair applies to code tickets only.".into(),
        )
        .await;
    }
    let attempts = control(&ticket).map_or(0, |retry| retry.repair_attempts);
    let limit = ticket.tier().repair_limit();
    if attempts >= limit {
        return escalate(
            state,
            ticket,
            "The automatic review repair limit was reached.".into(),
        )
        .await;
    }
    // Like a review, a repair queues for a slot; no attempt is spent on it.
    if let Some(wait) = no_slot(state, &ticket).await? {
        crate::scheduler::wait_for_slot(id, wait);
        return Ok(());
    }
    crate::scheduler::release(id);
    let job = repair_job(&ticket, &issues);
    let message = Uuid::new_v4();
    let retry = control_mut(&mut ticket);
    retry.repair_attempts += 1;
    retry.repair_message = Some(message);
    crate::orchestrator::save_ticket(state, ticket).await?;
    crate::conversations::routing::queue_review_repair(state, worker, message, job, id).await
}

pub(crate) async fn worker_reported(
    state: &AppState,
    session: SessionId,
    report: ReportState,
) -> Result<(), ApiError> {
    if !matches!(report, ReportState::Ready | ReportState::Waiting) {
        return Ok(());
    }
    let _change = CHANGES.lock().await;
    let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await? else {
        return Ok(());
    };
    let Some(message) = control(&ticket).and_then(|retry| retry.repair_message) else {
        return Ok(());
    };
    if ticket.stage != TicketStage::Review {
        return Ok(());
    }
    let reference = Ref::uuid(RefKind::Message, message);
    let status = db(state, move |store| store.message_status(&reference)).await?;
    if report == ReportState::Waiting {
        if status
            .as_ref()
            .and_then(|status| status["delivery"].as_str())
            .is_some_and(|delivery| matches!(delivery, "dispatching" | "delivered"))
        {
            let report = db(state, move |store| {
                store.last_report_in_state(session, ReportState::Waiting)
            })
            .await?;
            let reason = report.map_or_else(
                || "The worker declined the repair.".into(),
                |report| {
                    format!(
                        "The worker declined the repair: {}\n{}\n{}",
                        report.summary,
                        report.detail.unwrap_or_default(),
                        report.question.unwrap_or_default()
                    )
                },
            );
            escalate(state, ticket, reason).await?;
        }
    } else {
        control_mut(&mut ticket).repair_message = None;
        for condition in ticket.acceptance.iter_mut().filter(|c| needs_review(c)) {
            let retry = condition.review_retry.get_or_insert_default();
            if !retry.paused {
                retry.requested = true;
            }
        }
        crate::orchestrator::save_ticket(state, ticket).await?;
    }
    Ok(())
}

/// The commit a ticket is delivered at, if a review goes on past its delivery.
/// It asks git, so call it without `CHANGES`.
pub(crate) async fn head_to_deliver(state: &AppState, ticket: &Ticket) -> Option<String> {
    if !ticket.acceptance.iter().any(continues_after_delivery) {
        return None;
    }
    if ticket.machine.is_some() {
        return crate::remote_dispatch::reported_head(state, ticket).await;
    }
    let worker = worker_of(state, ticket).await.ok()?;
    // What is delivered is on the ticket's branch, whatever its worktree is on
    // by now.
    if ticket.isolated
        && let Some(branch) = &worker.checkout_branch
        && let Ok(repo) = crate::root(state, ticket.workspace_id).await
        && let Ok(head) =
            crate::workspace_io::valid_rev(&repo, &format!("refs/heads/{branch}")).await
    {
        return Some(head);
    }
    checkout_head(state, ticket, &worker).await
}

/// Let its open reviews go on after delivery at `head` ([`head_to_deliver`]).
pub(crate) fn preserve_after_delivery(ticket: &mut Ticket, head: Option<&str>) {
    for condition in ticket
        .acceptance
        .iter_mut()
        .filter(|c| continues_after_delivery(c))
    {
        let running = is_running_review(condition);
        let retry = condition.review_retry.get_or_insert_default();
        retry.post_delivery = true;
        retry.delivery_head = head.map(str::to_owned);
        if !running && !retry.paused {
            retry.requested = true;
        }
    }
}

fn continues_after_delivery(condition: &Acceptance) -> bool {
    needs_review(condition)
        && (requested_review(condition)
            || matches!(
                condition.status,
                AcceptanceStatus::Running | AcceptanceStatus::Pending
            ))
}

pub(super) async fn follow_up(state: &AppState, ticket: &Ticket) -> Result<(), ApiError> {
    if ticket.acceptance.iter().any(post_delivery) {
        return Ok(());
    }
    let evidence = ticket
        .acceptance
        .iter()
        .filter_map(|condition| {
            let retry = condition.review_retry.as_ref()?;
            let note = retry.rounds.last()?;
            (retry.delivery_head.is_some() && note.verdict == Verdict::Blocking)
                .then_some((retry.delivery_head.as_deref()?, &note.issues))
        })
        .collect::<Vec<_>>();
    let Some((head, _)) = evidence.first() else {
        return Ok(());
    };
    let id = ticket.id;
    if db(state, move |store| store.follow_up_ticket(id))
        .await?
        .is_some()
    {
        return Ok(());
    }
    let now = Utc::now();
    let new_id = Uuid::new_v4();
    let mut draft = ticket.clone();
    draft.id = new_id;
    draft.codex_fast = false;
    draft.key = format!("FIX-{}", &new_id.simple().to_string()[..8]);
    draft.title = format!("Follow-up fix: {}", ticket.title);
    let issues = evidence
        .iter()
        .flat_map(|(_, issues)| issues.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let constituents = if ticket.integration {
        integration_constituents(state, ticket).await
    } else {
        Vec::new()
    };
    let formatted_issues = attributed_issues(&issues, &constituents);
    let constituent_list = if constituents.is_empty() {
        String::new()
    } else {
        let lines = constituents
            .iter()
            .map(|c| {
                let commits = if c.commits.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", c.commits.join("; "))
                };
                format!("- {}: {}{commits}", c.key, c.title)
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("\n\nConstituent tickets in this integration:\n{lines}")
    };
    draft.task = format!(
        "Fix the post-delivery review blockers of {} [{}]. Start from the delivered commit {head}.{constituent_list}\n\n- {}",
        ticket.key,
        Ref::uuid(RefKind::Ticket, id),
        formatted_issues.join("\n- ")
    );
    draft.integration = false;
    draft.kind = Some("fix".into());
    draft.follow_up_to = Some(id);
    // Tickets are created by a brain or a person; the brain owns this draft.
    draft.created_by = "brain".into();
    draft.stage = TicketStage::Draft;
    draft.session_id = None;
    draft.isolated = true;
    draft.base = Some((*head).into());
    draft.review_base = None;
    draft.review = Some(true);
    draft.depends_on = vec![id];
    draft.push_to.clear();
    draft.stall = None;
    draft.restarts.clear();
    draft.forced = None;
    draft.acceptance = vec![
        Acceptance::person("Confirm the follow-up fixes"),
        Acceptance {
            check: AcceptanceCheck::Review,
            label: "Cross-review".into(),
            ..Acceptance::person("Cross-review")
        },
    ];
    draft.created_at = now;
    draft.updated_at = now;
    db(state, move |store| store.add_ticket(&draft)).await?;
    let (requirement, _) = crate::orchestrator::load(state, ticket.requirement_id).await?;
    crate::scheduler::notify_brain(
        state,
        requirement.brain_session_id,
        Ref::uuid(RefKind::Ticket, new_id),
        format!(
            "\n- Post-delivery review of {} found blockers. Follow-up fix draft [{}].\n  - {}",
            ticket.key,
            Ref::uuid(RefKind::Ticket, new_id),
            formatted_issues.join("\n  - "),
        ),
    );
    Ok(())
}
