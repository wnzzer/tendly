//! Handing a super agent off to another client.
//!
//! Unlike an in-place switch, a handoff starts a new brain on the chosen client and
//! endpoint instead, and moves the work over to it: every requirement not
//! done or cancelled (with its tickets, their workers and reports), the
//! sessions the old brain started and its report cursor. Worker reports and
//! the inbox follow the requirements, so from then on they reach the new
//! brain. The old conversation is copied into the new session, and its recent
//! text (bounded, as for any carried conversation) goes ahead of the first
//! message, which lists the open requirements and tickets. The old brain is
//! stopped and marked handed off (superseded), not deleted.
//!
//! A turn in progress is not cut: the handoff waits for it to end in the same
//! queue a restart uses ([`super::restart`]). A message that waited behind it
//! is delivered to the new brain.

use super::*;
use commands::{MessageInput, send_now_locked};
use restart::Requester;
use uuid::Uuid;

/// The most bytes of open work listed in the new brain's first message.
const BRIEF_BYTES: usize = 12 * 1024;

/// Where a brain is to be handed off to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub provider: ProviderKind,
    pub endpoint_profile_id: Uuid,
    pub model: Option<String>,
    pub title: Option<String>,
}

impl Plan {
    pub(crate) fn view(&self) -> Value {
        json!({
            "provider": self.provider,
            "endpoint_profile_id": self.endpoint_profile_id,
            "model": self.model,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffInput {
    provider: ProviderKind,
    endpoint_profile_id: Uuid,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

/// The brain `id` could be handed off to `plan`: refused with what is wrong.
async fn check(state: &AppState, session: &Session, plan: &Plan) -> Result<()> {
    let id = session.id;
    let (role, (successor, _)) = db(state, move |store| {
        Ok((store.session_role(id)?, store.brain_handoff_links(id)?))
    })
    .await?;
    if role != Some(tendly_domain::AgentRole::Brain) {
        return Err(ApiError::bad("Only a super agent can be handed off"));
    }
    if session.archived_at.is_some() {
        return Err(ApiError::conflict("This super agent is archived"));
    }
    if successor.is_some() {
        return Err(ApiError::conflict(
            "This super agent was already handed off",
        ));
    }
    if crate::adapters::adapter(plan.provider).is_none() {
        return Err(ApiError::bad(format!(
            "{} cannot be the brain: only an agent client can.",
            plan.provider.label()
        )));
    }
    if plan.provider == session.provider {
        return Err(ApiError::bad(
            "Choose another client; the endpoint menu changes the endpoint on the same client",
        ));
    }
    crate::endpoint_usability::require(
        state,
        Some(plan.endpoint_profile_id),
        plan.provider,
        plan.model.as_deref(),
    )
    .await?;
    if let Some(model) = &plan.model
        && (model.len() > 200 || model.chars().any(char::is_control))
    {
        return Err(ApiError::bad("Invalid model identifier"));
    }
    Ok(())
}

/// Hand the brain `id` off to `plan`: now when its client is idle or stopped,
/// otherwise once its turn ends. The brain's own request always waits, since
/// stopping its client would cut off the very call that asked for it.
pub(crate) async fn request(
    state: &AppState,
    id: SessionId,
    plan: Plan,
    by: Requester,
) -> Result<Value> {
    let _guard = state.operations.lock().await;
    let session = session_record(state, id).await?;
    brain_switch::ensure_available(state, id)?;
    check(state, &session, &plan).await?;
    let runtime = state.chats.get(id).filter(|r| r.running());
    let busy = runtime.as_ref().is_some_and(|r| !r.idle());
    if busy || (by == Requester::Itself && runtime.is_some()) {
        restart::enqueue_handoff(state, id, by, plan.clone());
        crate::scheduler::wake();
        return Ok(json!({
            "handoff": "queued",
            "to": plan.view(),
            "message": if by == Requester::Itself {
                "This super agent will be handed off when this turn ends. End your turn now; the new one gets your recent conversation and the open work."
            } else {
                "The super agent will be handed off when its current turn ends."
            },
        }));
    }
    let successor = perform_locked(state, id, plan).await?;
    Ok(json!({ "handoff": "done", "session": successor }))
}

/// Do the handoff. The caller holds operations. The new brain is made first:
/// when that fails the old one is left exactly as it was.
pub(crate) async fn perform_locked(
    state: &AppState,
    from: SessionId,
    plan: Plan,
) -> Result<Session> {
    let source = session_record(state, from).await?;
    check(state, &source, &plan).await?;
    let title = plan.title.clone().or_else(|| Some(source.title.clone()));
    let successor = crate::orchestrator::new_brain(
        state,
        plan.provider,
        Some(plan.endpoint_profile_id),
        plan.model.clone(),
        title,
        Some(from),
    )
    .await?;
    let to = successor.id;
    let moved = db(state, move |store| store.hand_off_brain(from, to)).await?;
    crate::preferences::remember_endpoint(state, plan.provider, plan.endpoint_profile_id).await;

    if state.chats.get(from).is_some_and(|r| r.running()) {
        state.chats.stop(from).await?;
    }
    db(state, move |store| {
        store.set_session_status(from, SessionStatus::Stopped)
    })
    .await?;
    restart::end_dangling_turn(state, from).await?;
    persist(
        state,
        from,
        json!({
            "type": "handed_off",
            "to": to,
            "provider": plan.provider,
            "title": successor.title,
            "requirements": moved.len(),
        }),
    )
    .await?;

    let input = MessageInput {
        id: Uuid::new_v4().to_string(),
        content: brief(state, &source, to).await?,
        configuration_revision: None,
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    if let Err(error) = send_now_locked(state, &successor, input, true, None).await {
        // The work has moved; the new brain shows why it did not start and
        // the person starts it from there.
        tracing::warn!(session = %to, error = %error.message, "handed-off brain did not start");
        let _ = persist(
            state,
            to,
            json!({"type":"error","message":format!("The handed-off super agent did not start: {}", error.message)}),
        )
        .await;
    }
    crate::scheduler::wake();
    session_record(state, to).await
}

/// The new brain's first message: where it came from, and the open work it
/// now owns. The earlier conversation's recent text goes ahead of it.
pub(super) async fn brief(state: &AppState, source: &Session, to: SessionId) -> Result<String> {
    let requirements = db(state, move |store| {
        let mut open = Vec::new();
        for requirement in store.requirements_of(to)? {
            use tendly_domain::RequirementStatus::{Cancelled, Done};
            if matches!(requirement.status, Done | Cancelled) {
                continue;
            }
            let tickets = store.tickets_of(requirement.id)?;
            open.push((requirement, tickets));
        }
        Ok(open)
    })
    .await?;
    let mut text = if source.id == to {
        format!(
            "[Tendly] You continue as the same super agent after switching from {}. Your recent conversation is above. You still own the open work, worker reports and inbox. Check tendly_ticket list before acting. Do not repeat work or dispatch duplicate workers.\n",
            source.provider.label()
        )
    } else {
        format!(
            "[Tendly] You take over as the super agent from \"{}\" ({}), which was handed off to you and has stopped. Its recent conversation is above. The requirements and tickets below are now yours: worker reports and the inbox come to you from here on. Check them with tendly_ticket list before acting; do not redo work already handed out.\n",
            source.title,
            source.provider.label(),
        )
    };
    if requirements.is_empty() {
        text.push_str("\nNo requirement was open.\n");
    }
    for (requirement, tickets) in requirements {
        let line = format!(
            "\n- Requirement {} [{}] {}\n",
            requirement.id,
            serde_json::to_value(requirement.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            requirement.title
        );
        if !push_bounded(&mut text, &line) {
            break;
        }
        for ticket in tickets {
            let line = format!(
                "  - {} [{}] {} ({})\n",
                ticket.key,
                serde_json::to_value(ticket.stage)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                ticket.title,
                ticket.id,
            );
            if !push_bounded(&mut text, &line) {
                break;
            }
        }
    }
    Ok(text)
}

/// Append `line` while the brief stays within its bound; say so once when not.
fn push_bounded(text: &mut String, line: &str) -> bool {
    const MORE: &str = "\n(More open work; see tendly_ticket list.)\n";
    if text.ends_with(MORE) {
        return false;
    }
    if text.len() + line.len() + MORE.len() > BRIEF_BYTES {
        text.push_str(MORE);
        return false;
    }
    text.push_str(line);
    true
}

/// A handoff whose turn has ended, done from the restart queue. A failure is
/// told in the old brain's conversation, which keeps running as it was.
pub(crate) async fn perform_due_locked(
    state: &AppState,
    from: SessionId,
    plan: Plan,
) -> Option<Session> {
    match perform_locked(state, from, plan).await {
        Ok(successor) => Some(successor),
        Err(error) => {
            tracing::warn!(session = %from, error = %error.message, "queued handoff failed");
            let _ = persist(
                state,
                from,
                json!({"type":"error","message":format!("Handoff failed: {}", error.message)}),
            )
            .await;
            None
        }
    }
}

/// `POST /api/orchestrator/brains/{id}/handoff`: the person hands a super
/// agent off to another client.
async fn handoff_route(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<HandoffInput>,
) -> Result<Json<Value>> {
    let plan = Plan {
        provider: input.provider,
        endpoint_profile_id: input.endpoint_profile_id,
        model: input
            .model
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty()),
        title: input.title,
    };
    request(&state, id, plan, Requester::Person).await.map(Json)
}

/// `GET /api/orchestrator/brains/{id}/handoff`: the brain it was handed off
/// to, the one it took over from, and a handoff still waiting for its turn.
async fn handoff_status(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Value>> {
    session_record(&state, id).await?;
    let (to, from) = db(&state, move |store| store.brain_handoff_links(id)).await?;
    Ok(Json(json!({
        "switch_supported": true,
        "switch_pending": brain_switch::pending(&state,id),
        "handed_off_to": to,
        "taken_over_from": from,
        "pending": restart::pending_handoff(&state, id).map(|plan| plan.view()),
    })))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/orchestrator/brains/{id}/handoff",
        get(handoff_status).post(handoff_route),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_stays_within_its_bound() {
        let mut text = String::from("head\n");
        let line = "x".repeat(1000) + "\n";
        let mut added = 0;
        while push_bounded(&mut text, &line) {
            added += 1;
        }
        assert!(added > 5 && text.len() <= BRIEF_BYTES);
        assert!(text.ends_with("see tendly_ticket list.)\n"));
        assert!(!push_bounded(&mut text, "short\n"));
    }
}
