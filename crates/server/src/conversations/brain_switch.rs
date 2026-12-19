//! Change the native client of a brain, preserving its identity. Like a
//! restart, a queued switch can become due before the scheduler gets the lock.
use super::*;
use commands::{MessageInput, send_now_locked};
use tendly_domain::{AgentRole, EndpointProfile};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    provider: ProviderKind,
    endpoint_profile_id: Uuid,
    configuration_revision: u64,
    confirmed: bool,
}

pub(super) fn pending(state: &AppState, id: SessionId) -> Option<Plan> {
    state
        .chats
        .switches
        .lock()
        .expect("switches")
        .get(&id)
        .copied()
}

pub(super) fn ensure_available(state: &AppState, id: SessionId) -> Result<()> {
    if pending(state, id).is_some() {
        return Err(ApiError::conflict("Cancel the pending client switch first"));
    }
    Ok(())
}

async fn check(state: &AppState, session: &Session, plan: Plan) -> Result<EndpointProfile> {
    let id = session.id;
    let (role, (successor, _)) = db(state, move |store| {
        Ok((store.session_role(id)?, store.brain_handoff_links(id)?))
    })
    .await?;
    if role != Some(AgentRole::Brain)
        || session.interaction_mode != InteractionMode::Structured
        || crate::adapters::adapter(plan.provider).is_none()
    {
        return Err(ApiError::bad("Choose a super agent and an agent client"));
    }
    if session.archived_at.is_some()
        || successor.is_some()
        || session.configuration_revision != plan.configuration_revision
        || session.endpoint_profile_id == Some(plan.endpoint_profile_id)
        || restart::is_pending(state, id)
        || state
            .runtime
            .get(&id.to_string())
            .is_some_and(|r| r.running())
    {
        return Err(ApiError::conflict(
            "The super agent or its configuration changed, or a restart or handoff is pending",
        ));
    }
    let target = crate::endpoint_usability::require(
        state,
        Some(plan.endpoint_profile_id),
        plan.provider,
        None,
    )
    .await?;
    crate::providers::validate_profile(&target)?;
    if target.permission_mode == "blocked" {
        return Err(ApiError::bad("This profile blocks session launch"));
    }
    crate::environment::validate(&target.environment)?;
    if let Some(reference) = &target.native_config {
        crate::native_config::validate_reference(state, &target.provider, reference)?;
    }
    Ok(target)
}

async fn request(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(plan): Json<Plan>,
) -> Result<Json<Value>> {
    if !plan.confirmed {
        return Err(ApiError::bad("Confirm switching the client in this chat"));
    }
    let _guard = state.operations.lock().await;
    ensure_available(&state, id)?;
    let session = session_record(&state, id).await?;
    let target = check(&state, &session, plan).await?;
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        if !runtime.approvals.lock().expect("approvals").is_empty() {
            return Err(ApiError::conflict(
                "Resolve approvals and questions before switching clients",
            ));
        }
        if !runtime.idle() {
            state
                .chats
                .switches
                .lock()
                .expect("switches")
                .insert(id, plan);
            crate::scheduler::wake();
            return Ok(Json(json!({"switch":"queued","to":plan})));
        }
    }
    perform_locked(&state, &session, target).await.map(Json)
}

async fn perform_locked(
    state: &AppState,
    source: &Session,
    target: EndpointProfile,
) -> Result<Value> {
    let id = source.id;
    let revision = source.configuration_revision;
    let content = handoff::brief(state, source, id).await?;
    let provider = target.provider;
    let endpoint = target.id;
    // Even an exiting client may still be writing events. Wait for its
    // supervisor's final exit before the boundary and the next launch.
    if let Some(runtime) = state.chats.get(id) {
        if runtime.running() && !runtime.idle() {
            return Err(ApiError::conflict("Wait for this turn and its approvals"));
        }
        state.chats.stop(id).await?;
        db(state, move |s| {
            s.set_session_status(id, SessionStatus::Stopped)
        })
        .await?;
    }
    restart::end_dangling_turn(state, id).await?;
    if !db(state, move |s| s.switch_brain_client(id, revision, &target)).await? {
        return Err(ApiError::conflict(
            "The session or endpoint changed during the switch",
        ));
    }
    state
        .chats
        .permissions
        .lock()
        .expect("chat permissions")
        .remove(&id);
    crate::preferences::remember_endpoint(state, provider, endpoint).await;
    publish_snapshot(state, id).await;
    let session = session_record(state, id).await?;
    // This is the only attempt. A transport failure after submission has an
    // uncertain outcome; neither the scheduler nor a retry may replay it.
    let input = MessageInput {
        id: Uuid::new_v4().to_string(),
        content,
        configuration_revision: Some(revision + 1),
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    let failure = if let Err(error) = send_now_locked(state, &session, input, true, None).await {
        let message = format!(
            "Client switched. Could not confirm startup or delivery of the work summary. Check the conversation, then start the client or switch again. {}",
            error.message
        );
        if !state.chats.get(id).is_some_and(|r| r.running()) {
            let reason = message.clone();
            db(state, move |s| {
                s.set_session_result(id, SessionStatus::Failed, Some(&reason))
            })
            .await?;
        }
        persist(state, id, json!({"type":"error","message":message})).await?;
        Some(message)
    } else {
        None
    };
    crate::scheduler::wake();
    Ok(json!({"switch":"done","session":session_record(state,id).await?,"error":failure}))
}

/// Called under operations. Claim once, revalidate before stopping, and let
/// queued messages wait for the summary turn (or an explicit recovery).
pub(super) async fn flush_locked(state: &AppState, id: SessionId) -> bool {
    if pending(state, id).is_none()
        || state
            .chats
            .get(id)
            .is_some_and(|r| r.running() && !r.idle())
    {
        return false;
    }
    let Some(plan) = state.chats.switches.lock().expect("switches").remove(&id) else {
        return false;
    };
    let outcome = async {
        let source = session_record(state, id).await?;
        let target = check(state, &source, plan).await?;
        perform_locked(state, &source, target).await
    }
    .await;
    if let Err(error) = outcome {
        let _ = persist(
            state,
            id,
            json!({"type":"error","message":format!("Client switch failed: {}",error.message)}),
        )
        .await;
        crate::scheduler::wake();
    }
    true
}

pub(super) async fn run_due(state: &AppState) {
    let ids: Vec<_> = state
        .chats
        .switches
        .lock()
        .expect("switches")
        .keys()
        .copied()
        .collect();
    for id in ids {
        let _guard = state.operations.lock().await;
        flush_locked(state, id).await;
    }
}

async fn cancel(State(state): State<AppState>, Path(id): Path<SessionId>) -> Result<Json<Value>> {
    let _guard = state.operations.lock().await;
    let cancelled = state
        .chats
        .switches
        .lock()
        .expect("switches")
        .remove(&id)
        .is_some();
    Ok(Json(json!({"cancelled":cancelled})))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/orchestrator/brains/{id}/switch",
        post(request).delete(cancel),
    )
}
