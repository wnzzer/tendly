//! Restarting a conversation's client on its endpoint's current configuration.
//!
//! A session pins its endpoint (`endpoint_snapshot`) and environment when it
//! is configured, and a running client keeps the environment and context
//! window it was launched with. Editing the endpoint afterwards changes
//! neither. A restart ends the client, pins the endpoint's configuration as it
//! is now, and starts the client again on the same native conversation
//! (`resume_id`), so the history continues instead of a new one beginning.
//!
//! What the session chose for itself is kept: its model and reasoning depth
//! (a ticket's worker runs the model it was dispatched with), and any
//! environment value it set over the endpoint's. Everything else follows the
//! endpoint: its environment, proxy, address, key, permission mode, and the
//! context window set for it.
//!
//! A turn in progress is not cut by default: the restart waits for it to end
//! ([`run_due`], from the scheduler's pass, which a turn's end wakes). An
//! agent restarting itself always waits, since ending its client would cut
//! off the very call that asked for it.

use super::*;
use commands::{MessageInput, send_now_locked};
use tendly_domain::{EndpointProfile, EnvironmentOverrides};

/// The context window a launch uses, and the window Claude Code is told to
/// compact at (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`), when either is set.
pub(crate) type Window = (Option<u64>, Option<u64>);

/// Who asked for a restart. An agent's restart ends with a short notice sent
/// to the restarted session, so it knows to carry on; the person's shows only
/// in the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Requester {
    Person,
    /// An agent restarting a session it started.
    Agent,
    /// An agent restarting its own session.
    Itself,
}

impl Requester {
    /// An agent's restart ends with a notice the session must see, so it
    /// outranks the person's; the session's own call outranks an agent's.
    fn rank(self) -> u8 {
        match self {
            Requester::Person => 0,
            Requester::Agent => 1,
            Requester::Itself => 2,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Requester::Person => "person",
            Requester::Agent => "agent",
            Requester::Itself => "self",
        }
    }
}

/// A restart waiting for its session's turn to end, or a super agent's
/// handoff to another client, which waits the same way.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    by: Requester,
    /// Set when the brain is to be handed off instead of restarted: the
    /// handoff replaces the client, so a restart queued with it is moot.
    handoff: Option<crate::brain_handoff::Plan>,
}

/// Queue a restart of `id`. When one already waits, the requester that owes
/// the session a notice is kept: a person's later request must not drop an
/// agent's, whose restart ends with the note telling the session to carry on.
fn enqueue(restarts: &mut HashMap<SessionId, Pending>, id: SessionId, by: Requester) {
    let (by, handoff) = match restarts.get(&id) {
        Some(pending) if pending.by.rank() >= by.rank() => (pending.by, pending.handoff.clone()),
        Some(pending) => (by, pending.handoff.clone()),
        None => (by, None),
    };
    restarts.insert(id, Pending { by, handoff });
}

/// Queue the handoff of the brain `id` for when its turn ends. It replaces
/// whatever restart waited: the old client is not started again.
pub(crate) fn enqueue_handoff(
    state: &AppState,
    id: SessionId,
    by: Requester,
    plan: crate::brain_handoff::Plan,
) {
    state.chats.restarts.lock().expect("restarts").insert(
        id,
        Pending {
            by,
            handoff: Some(plan),
        },
    );
}

/// The handoff waiting on `id`'s turn, if one does.
pub(crate) fn pending_handoff(
    state: &AppState,
    id: SessionId,
) -> Option<crate::brain_handoff::Plan> {
    state
        .chats
        .restarts
        .lock()
        .expect("restarts")
        .get(&id)
        .and_then(|pending| pending.handoff.clone())
}

/// Whether a restart of `id` waits for its turn to end.
pub(crate) fn is_pending(state: &AppState, id: SessionId) -> bool {
    state
        .chats
        .restarts
        .lock()
        .expect("restarts")
        .contains_key(&id)
}

/// What [`flush_locked`] did: the session was restarted before a message.
pub(crate) struct Flushed {
    /// The brain was handed off instead: the message goes to this session.
    pub handed_off_to: Option<SessionId>,
    /// What an agent's restart owes its session (see [`notice`]), to go ahead
    /// of the message that triggered the restart in the same turn. None for a
    /// person's restart, or when the message cannot carry it.
    pub notice: Option<String>,
}

/// A restart waiting on `id` whose turn has already ended, done now, so a
/// message reaches the restarted client rather than the one about to be
/// replaced. The caller holds operations; every delivery goes through
/// `send_locked`, which calls this, so no route or queue can reach the old
/// client first.
///
/// An agent's restart ends with a notice that starts the session's next turn;
/// here that turn is the message's, so the notice rides ahead of it
/// (`carries`) instead of being sent alone, which would leave the client busy
/// and the message refused. A message that cannot carry it (a slash command
/// has to reach the client as the command alone) is sent without: the restart
/// is recorded in the conversation either way.
pub(crate) async fn flush_locked(
    state: &AppState,
    id: SessionId,
    carries: bool,
) -> Option<Flushed> {
    if !is_pending(state, id) {
        return None;
    }
    let runtime = state.chats.get(id).filter(|r| r.running());
    if runtime.as_ref().is_some_and(|r| !r.idle()) {
        return None;
    }
    let (by, handoff) = state
        .chats
        .restarts
        .lock()
        .expect("restarts")
        .get(&id)
        .map_or((Requester::Person, None), |pending| {
            (pending.by, pending.handoff.clone())
        });
    if runtime.is_none() && handoff.is_none() {
        // The client ended before its turn did; the next start uses whatever
        // its session pins, and a restart now would start it.
        state.chats.restarts.lock().expect("restarts").remove(&id);
        return None;
    }
    if let Some(plan) = handoff {
        // A handoff is due whether or not the old client still runs.
        state.chats.restarts.lock().expect("restarts").remove(&id);
        return crate::brain_handoff::perform_due_locked(state, id, plan)
            .await
            .map(|to| Flushed {
                handed_off_to: Some(to.id),
                notice: None,
            });
    }
    let outcome = match session_record(state, id).await {
        Ok(session) => perform_locked(state, &session, by, Tell::WithMessage).await,
        Err(error) => Err(error),
    };
    match outcome {
        Ok(changes) => Some(Flushed {
            handed_off_to: None,
            notice: (carries && by != Requester::Person).then(|| notice(&changes)),
        }),
        Err(error) => {
            tracing::warn!(session = %id, error = %error.message, "queued restart failed");
            Some(Flushed {
                handed_off_to: None,
                notice: None,
            })
        }
    }
}

/// Whether a restart tells the session itself, as a message of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tell {
    /// Send the notice: nothing else is waiting to start the session's turn.
    Alone,
    /// A message is about to be delivered and carries the notice.
    WithMessage,
}

/// The windows a launch of `session` would use now.
pub(crate) fn window(state: &AppState, session: &Session) -> Window {
    window_of(
        &state.state_dir,
        session,
        crate::model_limits::launch_model(state, session),
    )
}

/// `window` for a known launch model (None: fall back to the `default` key).
fn window_of(state_dir: &std::path::Path, session: &Session, model: Option<String>) -> Window {
    let Some(model) =
        crate::model_limits::window_key(state_dir, session.endpoint_profile_id, model)
    else {
        return (None, None);
    };
    let main = crate::model_limits::window_for(state_dir, session.endpoint_profile_id, &model);
    let compact = match (session.provider, session.endpoint_profile_id) {
        (ProviderKind::ClaudeCode, Some(endpoint)) => {
            crate::model_limits::auto_compact_window(state_dir, endpoint, &model)
        }
        _ => None,
    };
    (main, compact)
}

/// The configuration a restart pins, and what differs from the pinned one.
#[derive(Debug)]
pub(crate) struct Refresh {
    /// None when there is nothing to pin: no endpoint, or a conversation
    /// loaded from the client's own history, which launches as it was found.
    pub snapshot: Option<EndpointProfile>,
    pub environment: EnvironmentOverrides,
    /// `environment`, `proxy`, `endpoint` (address, key, protocol or
    /// permission mode). The context window is compared separately, against
    /// the running client.
    pub changes: Vec<&'static str>,
}

/// The endpoint `current` as `session` would launch on it now, keeping the
/// session's own model, depth and environment values. An error says why the
/// conversation could not continue there.
pub(crate) fn refresh(
    session: &Session,
    current: Option<&EndpointProfile>,
) -> std::result::Result<Refresh, String> {
    let unchanged = || Refresh {
        snapshot: None,
        environment: session.environment.clone(),
        changes: Vec::new(),
    };
    let (Some(old), Some(_)) = (
        session.endpoint_snapshot.as_ref(),
        session.endpoint_profile_id,
    ) else {
        return Ok(unchanged());
    };
    if session.native_source_id.is_some() {
        return Ok(unchanged());
    }
    let Some(current) = current else {
        return Err(
            "This session's endpoint no longer exists; switch it to another endpoint instead"
                .into(),
        );
    };
    if current.provider != session.provider {
        return Err("This session's endpoint is now for another client".into());
    }
    // The client keeps its conversations in the home its configuration names:
    // another home has no conversation to resume.
    if current.native_config != old.native_config {
        return Err("The endpoint now uses another client configuration, where this conversation cannot be resumed; switch the session's endpoint instead, which starts a new conversation".into());
    }
    let mut snapshot = current.clone();
    snapshot.model = old.model.clone();
    snapshot.effort = old.effort.clone();
    // What the session set over the endpoint's environment is what differs
    // from the endpoint's values it was pinned with.
    let mut environment = current.environment.clone();
    environment.extend(
        session
            .environment
            .iter()
            .filter(|(key, value)| old.environment.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    let mut changes = Vec::new();
    if environment != session.environment {
        changes.push("environment");
    }
    if current.proxy_url != old.proxy_url {
        changes.push("proxy");
    }
    if current.endpoint_url != old.endpoint_url
        || current.secret_ref != old.secret_ref
        || current.api != old.api
        || current.permission_mode != old.permission_mode
        || current.model_aliases != old.model_aliases
        || current.key_header != old.key_header
    {
        changes.push("endpoint");
    }
    Ok(Refresh {
        snapshot: Some(snapshot),
        environment,
        changes,
    })
}

/// Whether the session's conversation can be continued by a new client: a
/// structured conversation whose client named its native session, or one
/// that has nothing to continue yet.
async fn resumable(state: &AppState, session: &Session) -> std::result::Result<(), String> {
    if session.provider == ProviderKind::Terminal
        || session.interaction_mode != InteractionMode::Structured
    {
        return Err(
            "Only chat sessions can be restarted; end this terminal session and start it again"
                .into(),
        );
    }
    if state
        .runtime
        .get(&session.id.to_string())
        .is_some_and(|runtime| runtime.running())
    {
        return Err("End the session's native terminal before restarting it".into());
    }
    if session
        .provider_session_id
        .as_deref()
        .is_some_and(crate::native_history::valid_id)
    {
        return Ok(());
    }
    let id = session.id;
    let spoken = db(state, move |store| store.conversation_page(id, None, 1))
        .await
        .map(|page| !page.events.is_empty())
        .unwrap_or(true);
    if spoken {
        return Err(
            "The client has not named its native session for this conversation, so a restarted client could not continue it"
                .into(),
        );
    }
    Ok(())
}

async fn endpoint(state: &AppState, session: &Session) -> Result<Option<EndpointProfile>> {
    let Some(profile) = session.endpoint_profile_id else {
        return Ok(None);
    };
    db(state, move |store| store.get_endpoint_profile(profile)).await
}

/// What a restart of `session` would change now, the running client's
/// context window included.
async fn changes(
    state: &AppState,
    session: &Session,
) -> std::result::Result<Vec<&'static str>, String> {
    let current = endpoint(state, session)
        .await
        .map_err(|error| error.message)?;
    let mut changes = refresh(session, current.as_ref())?.changes;
    if let Some(runtime) = state.chats.get(session.id).filter(|r| r.running())
        && let Some(launched) = *runtime.launch_window.lock().expect("launch window")
        && launched != window(state, session)
    {
        changes.push("context_window");
    }
    Ok(changes)
}

/// `GET /api/sessions/{id}/restart`: whether the session can be restarted,
/// whether one is waiting for its turn, and what a restart would change.
async fn status(State(state): State<AppState>, Path(id): Path<SessionId>) -> Result<Json<Value>> {
    let session = session_record(&state, id).await?;
    Ok(Json(view(&state, &session).await))
}

async fn view(state: &AppState, session: &Session) -> Value {
    let runtime = state.chats.get(session.id).filter(|r| r.running());
    let pending = state
        .chats
        .restarts
        .lock()
        .expect("restarts")
        .contains_key(&session.id);
    let blocked = resumable(state, session).await.err();
    let (changes, refused) = match changes(state, session).await {
        Ok(changes) => (changes, None),
        Err(reason) => (Vec::new(), Some(reason)),
    };
    let reason = blocked.or(refused);
    let handoff = pending_handoff(state, session.id);
    json!({
        "running": runtime.is_some(),
        "busy": runtime.as_ref().is_some_and(|r| !r.idle()),
        "pending": pending && handoff.is_none(),
        "handoff_pending": handoff.map(|plan| plan.view()),
        "supported": reason.is_none(),
        "reason": reason,
        "changes": changes,
    })
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RestartInput {
    #[serde(default)]
    immediate: bool,
}

/// `POST /api/sessions/{id}/restart`: restart now when idle, else after the
/// turn (`immediate` cuts the turn instead).
async fn restart_route(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    input: Option<Json<RestartInput>>,
) -> Result<Json<Value>> {
    let input = input.map(|Json(input)| input).unwrap_or_default();
    request(&state, id, Requester::Person, input.immediate)
        .await
        .map(Json)
}

/// `DELETE /api/sessions/{id}/restart`: drop a restart still waiting.
async fn cancel_route(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Value>> {
    let _guard = state.operations.lock().await;
    let session = session_record(&state, id).await?;
    state.chats.restarts.lock().expect("restarts").remove(&id);
    Ok(Json(view(&state, &session).await))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/sessions/{id}/restart",
        get(status).post(restart_route).delete(cancel_route),
    )
}

/// Restart `id` on its endpoint's current configuration: now when its client
/// is idle or stopped, or with `immediate`; otherwise once its turn ends. An
/// agent's own session always waits for its turn.
pub(crate) async fn request(
    state: &AppState,
    id: SessionId,
    by: Requester,
    immediate: bool,
) -> Result<Value> {
    crate::worktree_setup::ready_for(state, id).await;
    let _guard = state.operations.lock().await;
    let session = session_record(state, id).await?;
    brain_switch::ensure_available(state, id)?;
    resumable(state, &session)
        .await
        .map_err(ApiError::conflict)?;
    // Refused now rather than after the turn: an endpoint the conversation
    // cannot continue on is worth knowing while the person is still there.
    let current = endpoint(state, &session).await?;
    refresh(&session, current.as_ref()).map_err(ApiError::conflict)?;
    let runtime = state.chats.get(id).filter(|r| r.running());
    let busy = runtime.as_ref().is_some_and(|r| !r.idle());
    if by == Requester::Itself || (busy && !immediate) {
        if runtime.is_none() {
            // Nothing is running to wait for: an agent calls from its turn,
            // so this is a client that has already gone.
            return Err(ApiError::conflict("The session is not running"));
        }
        enqueue(&mut state.chats.restarts.lock().expect("restarts"), id, by);
        crate::scheduler::wake();
        return Ok(json!({
            "restart": "queued",
            "message": if by == Requester::Itself {
                "This session will restart on its endpoint's current configuration after this turn ends. End your turn now; a short notice starts the next one."
            } else {
                "The session will restart on its endpoint's current configuration when its current turn ends."
            },
            "status": view(state, &session).await,
        }));
    }
    let changes = perform_locked(state, &session, by, Tell::Alone).await?;
    Ok(json!({
        "restart": "done",
        "changes": changes,
        "message": "Restarted on the endpoint's current configuration; the conversation continues.",
    }))
}

/// Restarts waiting for a turn whose turn has ended. Called by the
/// scheduler's pass, before queued messages are delivered, so a message
/// waiting for the same turn reaches the restarted client.
pub(crate) async fn run_due(state: &AppState) {
    brain_switch::run_due(state).await;
    let waiting: Vec<SessionId> = state
        .chats
        .restarts
        .lock()
        .expect("restarts")
        .keys()
        .copied()
        .collect();
    for id in waiting {
        let _guard = state.operations.lock().await;
        let runtime = state.chats.get(id).filter(|r| r.running());
        if runtime.as_ref().is_some_and(|r| !r.idle()) {
            continue;
        }
        if runtime.is_none() && pending_handoff(state, id).is_none() {
            // The client ended before its turn did; the next start uses
            // whatever its session pins, and a restart now would start it.
            state.chats.restarts.lock().expect("restarts").remove(&id);
            continue;
        }
        let Some(pending) = state.chats.restarts.lock().expect("restarts").remove(&id) else {
            continue;
        };
        if let Some(plan) = pending.handoff {
            crate::brain_handoff::perform_due_locked(state, id, plan).await;
            continue;
        }
        let outcome = match session_record(state, id).await {
            Ok(session) => perform_locked(state, &session, pending.by, Tell::Alone)
                .await
                .map(|_| ()),
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            tracing::warn!(session = %id, error = %error.message, "queued restart failed");
        }
    }
}

/// End the client, pin the endpoint's current configuration and start the
/// client again on the same conversation. The caller holds operations.
async fn perform_locked(
    state: &AppState,
    session: &Session,
    by: Requester,
    tell: Tell,
) -> Result<Vec<&'static str>> {
    let id = session.id;
    // Whatever waited for the turn's end is done by this restart: left behind
    // it would restart the new client again at the scheduler's next pass.
    state.chats.restarts.lock().expect("restarts").remove(&id);
    let current = endpoint(state, session).await?;
    let refreshed = refresh(session, current.as_ref()).map_err(ApiError::conflict)?;
    // Before the client is stopped: an environment that cannot launch must
    // leave the running session as it is.
    if refreshed.snapshot.is_some() {
        crate::environment::validate(&refreshed.environment)?;
    }
    let changes = {
        let mut changes = refreshed.changes.clone();
        if let Some(runtime) = state.chats.get(id).filter(|r| r.running())
            && let Some(launched) = *runtime.launch_window.lock().expect("launch window")
            && launched != window(state, session)
        {
            changes.push("context_window");
        }
        changes
    };
    if state.chats.get(id).is_some_and(|r| r.running()) {
        state.chats.stop(id).await?;
    }
    db(state, move |store| {
        store.set_session_status(id, SessionStatus::Stopped)
    })
    .await?;
    end_dangling_turn(state, id).await?;
    if let Some(snapshot) = refreshed.snapshot {
        let environment = refreshed.environment;
        if !db(state, move |store| {
            store.refresh_session_endpoint(id, &snapshot, &environment)
        })
        .await?
        {
            return Err(ApiError::conflict(
                "The session changed while restarting; try again",
            ));
        }
    }
    let session = session_record(state, id).await?;
    if let Err(error) = start_locked(state, &session).await {
        let _ = persist(
            state,
            id,
            json!({"type":"error","message":format!("Restart failed: {}", error.message)}),
        )
        .await;
        return Err(error);
    }
    persist(
        state,
        id,
        json!({"type":"restarted","by":by.as_str(),"changes":changes}),
    )
    .await?;
    if by != Requester::Person && tell == Tell::Alone {
        let input = MessageInput {
            id: uuid::Uuid::new_v4().to_string(),
            content: notice(&changes),
            configuration_revision: None,
            target_ref: None,
            mentions: Vec::new(),
            mentioned: Vec::new(),
            routed_ref: None,
            automated: true,
        };
        let _ = send_now_locked(state, &session, input, false, None).await?;
    }
    Ok(changes)
}

/// The note an agent's restarted session starts its next turn with.
pub(crate) fn notice(changes: &[&str]) -> String {
    let changed = if changes.is_empty() {
        String::new()
    } else {
        format!(
            " (changed: {})",
            changes
                .iter()
                .map(|change| change.replace('_', " "))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    format!(
        "[Tendly] This session was restarted on its endpoint's current configuration{changed}. The conversation continues; carry on where you left off."
    )
}

/// A turn the stopped client left running is over: otherwise the watchdog
/// would take it for one that hangs.
pub(crate) async fn end_dangling_turn(state: &AppState, id: SessionId) -> Result<()> {
    let page = db(state, move |store| store.conversation_page(id, None, 50)).await?;
    if let Some(turn) = page
        .events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn")
        && turn["status"] == "running"
    {
        persist(
            state,
            id,
            json!({"type":"turn","id":turn["id"],"status":"interrupted"}),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tendly_domain::EnvironmentValue;

    fn literal(value: &str) -> EnvironmentValue {
        EnvironmentValue::Literal {
            value: value.into(),
        }
    }

    fn profile(environment: &[(&str, &str)]) -> EndpointProfile {
        EndpointProfile {
            environment: environment
                .iter()
                .map(|(key, value)| ((*key).into(), literal(value)))
                .collect(),
            id: uuid::Uuid::nil(),
            name: "e".into(),
            provider: ProviderKind::ClaudeCode,
            endpoint_url: Some("https://a.example".into()),
            model: Some("opus".into()),
            permission_mode: "native".into(),
            secret_ref: None,
            proxy_url: None,
            effort: Some("medium".into()),
            model_aliases: Default::default(),
            models: Vec::new(),
            api: None,
            key_header: None,
            native_config: None,
            disabled: None,
            created_at: chrono::Utc::now(),
        }
    }

    fn session(snapshot: EndpointProfile, environment: &[(&str, &str)]) -> Session {
        let now = chrono::Utc::now();
        Session {
            interaction_mode: InteractionMode::Structured,
            configuration_revision: 0,
            environment: environment
                .iter()
                .map(|(key, value)| ((*key).into(), literal(value)))
                .collect(),
            id: uuid::Uuid::new_v4(),
            workspace_id: uuid::Uuid::new_v4(),
            provider: ProviderKind::ClaudeCode,
            title: "t".into(),
            status: SessionStatus::Running,
            created_at: now,
            updated_at: now,
            archived_at: None,
            endpoint_profile_id: Some(snapshot.id),
            provider_session_id: Some("11111111-1111-4111-8111-111111111111".into()),
            error: None,
            endpoint_snapshot: Some(snapshot),
            native_source_id: None,
            native_config_dir: None,
            resume_source_id: None,
            resume_configuration_revision: None,
            checkout_path: None,
            checkout_branch: None,
            checkout_base: None,
            preview: None,
            stop_reason: None,
            ephemeral: false,
        }
    }

    fn windows(dir: &std::path::Path, endpoint: uuid::Uuid, entries: &[(&str, u64)]) {
        crate::model_limits::save_endpoint(
            dir,
            endpoint,
            entries
                .iter()
                .map(|(model, window)| {
                    (
                        (*model).to_owned(),
                        crate::model_limits::EndpointLimit {
                            context_window: *window,
                            auto_compact: true,
                        },
                    )
                })
                .collect(),
        )
        .unwrap();
    }

    #[test]
    fn a_session_without_a_model_reports_the_default_window() {
        let dir = std::env::temp_dir().join(format!("tendly-restart-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let session = session(profile(&[]), &[]);
        let endpoint = session.endpoint_profile_id.unwrap();
        // No default key, no model: nothing.
        assert_eq!(window_of(&dir, &session, None), (None, None));
        windows(&dir, endpoint, &[("default", 150_000), ("opus", 90_000)]);
        assert_eq!(
            window_of(&dir, &session, None),
            (Some(150_000), Some(150_000))
        );
        // A named model still uses its own key.
        assert_eq!(
            window_of(&dir, &session, Some("Opus".into())),
            (Some(90_000), Some(90_000))
        );
        // A named model without an entry does not borrow the default.
        assert_eq!(
            window_of(&dir, &session, Some("haiku".into())),
            (None, None)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unchanged_endpoint_changes_nothing() {
        let old = profile(&[("A", "1")]);
        let session = session(old.clone(), &[("A", "1")]);
        let refreshed = refresh(&session, Some(&old)).unwrap();
        assert!(refreshed.changes.is_empty());
        assert_eq!(refreshed.environment, session.environment);
    }

    #[test]
    fn the_endpoints_environment_is_taken_and_the_sessions_own_values_kept() {
        let old = profile(&[("A", "1"), ("GONE", "x")]);
        // B is the session's own value; A came from the endpoint.
        let session = session(old.clone(), &[("A", "1"), ("GONE", "x"), ("B", "mine")]);
        let mut current = profile(&[("A", "2"), ("C", "3")]);
        current.proxy_url = Some("http://127.0.0.1:7890".into());
        let refreshed = refresh(&session, Some(&current)).unwrap();
        assert_eq!(refreshed.changes, vec!["environment", "proxy"]);
        let keys: Vec<_> = refreshed.environment.keys().cloned().collect();
        assert_eq!(keys, vec!["A", "B", "C"]);
        assert!(refreshed.environment["A"] == literal("2"));
        assert!(refreshed.environment["B"] == literal("mine"));
    }

    #[test]
    fn the_sessions_model_and_depth_stay_its_own() {
        let mut old = profile(&[]);
        old.model = Some("sonnet".into());
        old.effort = Some("high".into());
        let session = session(old, &[]);
        let mut current = profile(&[]);
        current.endpoint_url = Some("https://b.example".into());
        let refreshed = refresh(&session, Some(&current)).unwrap();
        assert_eq!(refreshed.changes, vec!["endpoint"]);
        let snapshot = refreshed.snapshot.unwrap();
        assert_eq!(snapshot.model.as_deref(), Some("sonnet"));
        assert_eq!(snapshot.effort.as_deref(), Some("high"));
        assert_eq!(snapshot.endpoint_url.as_deref(), Some("https://b.example"));
    }

    #[test]
    fn an_endpoint_that_cannot_continue_the_conversation_is_refused() {
        let old = profile(&[]);
        let session = session(old.clone(), &[]);
        assert!(refresh(&session, None).is_err());
        let mut other_home = old.clone();
        other_home.native_config = Some(tendly_domain::NativeConfigReference {
            source_id: "host".into(),
            config_dir: "/tmp/home".into(),
            config_env: None,
        });
        assert!(refresh(&session, Some(&other_home)).is_err());
        let mut other_client = old;
        other_client.provider = ProviderKind::Codex;
        assert!(refresh(&session, Some(&other_client)).is_err());
    }

    #[test]
    fn a_session_without_an_endpoint_has_nothing_to_refresh() {
        let mut session = session(profile(&[]), &[]);
        session.endpoint_profile_id = None;
        let refreshed = refresh(&session, None).unwrap();
        assert!(refreshed.snapshot.is_none() && refreshed.changes.is_empty());
    }

    #[test]
    fn the_notice_names_what_changed() {
        assert!(notice(&["environment", "context_window"]).contains("environment, context window"));
        assert!(!notice(&[]).contains("changed"));
    }

    #[test]
    fn a_later_request_keeps_the_requester_that_owes_a_notice() {
        let id = uuid::Uuid::new_v4();
        let mut restarts = HashMap::new();
        enqueue(&mut restarts, id, Requester::Itself);
        enqueue(&mut restarts, id, Requester::Person);
        assert_eq!(restarts[&id].by, Requester::Itself);
        enqueue(&mut restarts, id, Requester::Agent);
        assert_eq!(restarts[&id].by, Requester::Itself);

        let mut restarts = HashMap::new();
        enqueue(&mut restarts, id, Requester::Person);
        enqueue(&mut restarts, id, Requester::Agent);
        assert_eq!(restarts[&id].by, Requester::Agent);
        enqueue(&mut restarts, id, Requester::Person);
        assert_eq!(restarts[&id].by, Requester::Agent);
        enqueue(&mut restarts, id, Requester::Itself);
        assert_eq!(restarts[&id].by, Requester::Itself);
    }
}
