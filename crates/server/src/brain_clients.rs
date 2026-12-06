//! Moving a super agent to another supported client in place
//! (docs/super-agent.md): the same session, the same ledger, a new native
//! context.
//!
//! The person's side only. A session's own agent token cannot reach these
//! routes, the same as the rest of `/api/orchestrator/*`: a brain cannot move
//! itself, and it has no tool that could.
//!
//! What "supported" means is `ClientAdapter::can_coordinate()` and nothing
//! else, so a client that gains the ability appears here without an edit. What
//! "usable" means is `endpoint_usability`, and what may be idle is the
//! conversation's own `idle()`.
use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Mutex, time::Duration};
use tendly_domain::{AgentRole, ProviderKind, SessionId, SessionStatus};
use tendly_persistence::BrainClientSwitchRequest;
use uuid::Uuid;

/// How many moves a brain's row carries, for a glance at the last one.
const IN_BRAIN_LIST: usize = 5;
/// The record a person opens: enough to see a habit, bounded.
const RECORD_LIMIT: usize = 20;
const RECORD_LIMIT_MAX: usize = 100;
/// How long an interrupted turn may take to come to rest before the switch is
/// refused; the brain is not moved under a turn that will not end.
const INTERRUPT_WAIT: Duration = Duration::from_secs(15);

/// Sessions with a switch in flight, claimed before anything is read and held
/// until the answer is built. Two concurrent requests therefore cannot both
/// move one brain: the second is told one is already switching.
static SWITCHING: Mutex<Option<HashSet<SessionId>>> = Mutex::new(None);

struct Claim(SessionId);
impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut claimed) = SWITCHING.lock()
            && let Some(claimed) = claimed.as_mut()
        {
            claimed.remove(&self.0);
        }
    }
}

fn claim(id: SessionId) -> Option<Claim> {
    let mut claimed = SWITCHING.lock().ok()?;
    // Not `bool::then_some`: it builds the guard it would return, and dropping
    // that guard locks this mutex again on the same thread.
    if claimed.get_or_insert_with(HashSet::new).insert(id) {
        Some(Claim(id))
    } else {
        None
    }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/orchestrator/brains/{id}/client", put(switch_client))
        .route(
            "/api/orchestrator/brains/{id}/client-switches",
            get(list_switches),
        )
}

/// The clients that can be the brain, from the one registry that decides it,
/// with whether each is installed here. The page reads this instead of
/// keeping a list of its own.
pub(super) fn coordinators(state: &AppState) -> Value {
    json!(
        crate::adapters::coordinating()
            .map(|client| {
                let provider = client.kind();
                let (_, source) = crate::clients::resolve(&state.state_dir, &provider);
                json!({
                    "provider": provider,
                    "label": provider.label(),
                    "present": source != crate::clients::ProgramSource::Missing,
                    "source": source,
                    "capabilities": crate::adapters::capabilities(provider),
                })
            })
            .collect::<Vec<_>>()
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientSwitchInput {
    provider: ProviderKind,
    /// No default endpoint, exactly like creating a super agent.
    #[serde(default)]
    endpoint_profile_id: Option<Uuid>,
    /// A model or depth chosen for the new client, overriding its endpoint's.
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    /// Required: a switch starts a new native context and only carries text.
    #[serde(default)]
    confirmed: bool,
    /// Stop a turn that is still running first. Never implied: the person says
    /// so, knowing the turn is interrupted.
    #[serde(default)]
    interrupt: bool,
}

async fn switch_client(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<ClientSwitchInput>,
) -> Result<Json<Value>, ApiError> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm the new native conversation before switching clients: the earlier conversation goes to the new client as text only, without its tool calls or permissions",
        ));
    }
    if input
        .model
        .as_ref()
        .is_some_and(|model| model.len() > 200 || model.chars().any(char::is_control))
    {
        return Err(ApiError::bad("Invalid model identifier"));
    }
    crate::providers::validate_effort(input.effort.as_deref())?;
    if input
        .reason
        .as_ref()
        .is_some_and(|reason| reason.chars().count() > 500)
    {
        return Err(ApiError::bad(
            "A reason is at most 500 characters of why the client changed",
        ));
    }
    // Claimed synchronously, before the first await: two requests arriving
    // together cannot both get past this line.
    let _claim = claim(id).ok_or_else(|| {
        ApiError::conflict(
            "This super agent is already switching clients. Wait for that to finish; nothing else changed.",
        )
    })?;
    let _guard = state.operations.lock().await;
    let session = crate::session_record(&state, id).await?;
    if db(&state, move |store| store.session_role(id)).await? != Some(AgentRole::Brain) {
        return Err(ApiError::conflict(
            "Only a super agent switches its client here; an ordinary session keeps its client",
        ));
    }
    if session.archived_at.is_some() {
        return Err(ApiError::conflict(
            "Restore this super agent before switching its client",
        ));
    }
    if session.interaction_mode != tendly_domain::InteractionMode::Structured {
        return Err(ApiError::conflict(
            "This super agent uses the native terminal interface; open it as a conversation before switching its client",
        ));
    }
    // The one judgement of what may coordinate (adapters/mod.rs).
    if !crate::adapters::adapter(input.provider).is_some_and(|client| client.can_coordinate()) {
        return Err(cannot_coordinate(input.provider));
    }
    let model = input.model.filter(|model| !model.trim().is_empty());
    let profile = crate::endpoint_usability::require(
        &state,
        input.endpoint_profile_id,
        input.provider,
        model.as_deref(),
    )
    .await?;
    if let Some(reference) = &profile.native_config {
        crate::native_config::validate_reference(&state, &input.provider, reference)?;
    }
    // Nothing to change: say so before anything is stopped, so a rejected
    // request never leaves the brain without its client.
    let effort = input.effort.filter(|effort| !effort.trim().is_empty());
    if session.provider == input.provider
        && session.endpoint_profile_id == Some(profile.id)
        && model.is_none()
        && effort.is_none()
    {
        return Err(ApiError::bad(
            "The super agent already runs on this client and endpoint",
        ));
    }
    if state
        .runtime
        .get(&id.to_string())
        .is_some_and(|runtime| runtime.running())
    {
        return Err(ApiError::conflict(
            "End the native terminal session before switching the super agent's client",
        ));
    }
    // Approvals survive an interrupt, so a switch would strand the person's
    // decision: they are resolved first, for every case.
    if !crate::conversations::pending_permissions(&state, id).is_empty() {
        return Err(ApiError::conflict(
            "Resolve the super agent's pending approvals before switching its client",
        ));
    }
    if let Some(runtime) = state.chats.get(id).filter(|runtime| runtime.running()) {
        if !runtime.idle() {
            if !input.interrupt {
                return Err(ApiError::conflict(
                    "The super agent is in the middle of a turn. Interrupt it first, or send this switch again with interrupt to stop it, after confirming.",
                ));
            }
            runtime.send(json!({"type":"interrupt"})).await?;
            let rested = tokio::time::timeout(INTERRUPT_WAIT, async {
                loop {
                    if !state
                        .chats
                        .get(id)
                        .is_some_and(|runtime| runtime.running() && !runtime.idle())
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .is_ok();
            if !rested {
                return Err(ApiError::conflict(
                    "The super agent's turn did not stop in time; nothing changed. Interrupt it and try again.",
                ));
            }
        }
        // An idle client is safe to end, as an endpoint change ends it.
        state.chats.stop(id).await?;
        db(&state, move |store| {
            store.set_session_status(id, SessionStatus::Stopped)
        })
        .await?;
    }
    let request = BrainClientSwitchRequest {
        provider: input.provider,
        profile_id: Some(profile.id),
        model,
        effort,
        reason: input.reason.filter(|reason| !reason.trim().is_empty()),
        by: "person".into(),
    };
    let Some(switched) = db(&state, move |store| store.switch_brain_client(id, &request)).await?
    else {
        return Err(ApiError::conflict(
            "The super agent must be stopped and idle before its client changes; nothing changed",
        ));
    };
    crate::preferences::remember_endpoint(&state, input.provider, profile.id).await;
    crate::conversations::publish_snapshot(&state, id).await;
    // Start the new native context now, so reports and the person's next
    // message are not held back. A start that fails keeps the new client and
    // says why; nothing rolls back on its own.
    let (started, start_error) =
        match crate::conversations::start_locked(&state, &crate::session_record(&state, id).await?)
            .await
        {
            Ok(_) => (true, None),
            Err(error) => (false, Some(error.message)),
        };
    crate::scheduler::wake();
    Ok(Json(json!({
        "session": crate::session_record(&state, id).await?,
        "switch": switched,
        "started": started,
        "start_error": start_error,
    })))
}

fn cannot_coordinate(provider: ProviderKind) -> ApiError {
    ApiError::bad(format!(
        "{} cannot be the brain: its own tools cannot be taken away. {} can coordinate.",
        provider.label(),
        crate::adapters::coordinating_names(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchQuery {
    #[serde(default)]
    limit: Option<usize>,
}

/// Every client move of one super agent, newest first.
async fn list_switches(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Query(query): Query<SwitchQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::session_record(&state, id).await?;
    let limit = query
        .limit
        .unwrap_or(RECORD_LIMIT)
        .clamp(1, RECORD_LIMIT_MAX);
    let switches = db(&state, move |store| store.brain_client_switches(id, limit)).await?;
    Ok(Json(json!({ "switches": switches })))
}

/// The moves a brain's row carries: the latest few, newest first.
pub(super) async fn recent_switches(
    state: &AppState,
    id: SessionId,
) -> Result<Vec<tendly_domain::BrainClientSwitch>, ApiError> {
    db(state, move |store| {
        store.brain_client_switches(id, IN_BRAIN_LIST)
    })
    .await
}
