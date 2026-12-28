//! What a view or an agent asks of a conversation: open it, send or steer a
//! message, interrupt, answer an approval, choose the model, the permission
//! mode or the endpoint.

use super::*;

pub(crate) const MAX_MESSAGE_BYTES: usize = 32_768;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/sessions/{id}/conversation/agent-queue",
            get(agent_queue::view),
        )
        .route(
            "/api/sessions/{id}/conversation/open",
            post(open_conversation),
        )
        .route("/api/sessions/{id}/conversation/message", post(message))
        .route(
            "/api/sessions/{id}/conversation/message/{message}",
            get(message_state),
        )
        .route(
            "/api/sessions/{id}/conversation/message/{message}/release",
            post(release_message),
        )
        .route("/api/sessions/{id}/conversation/steer", post(steer))
        .route("/api/sessions/{id}/conversation/interrupt", post(interrupt))
        .route("/api/sessions/{id}/conversation/approval", post(approval))
        .route("/api/sessions/{id}/conversation/model", post(select_model))
        .route(
            "/api/sessions/{id}/conversation/speed",
            get(speed::read).put(speed::set),
        )
        .route(
            "/api/sessions/{id}/conversation/permission",
            post(select_permission),
        )
        .route("/api/sessions/{id}/configuration", patch(configuration))
}

/// For the agent tools: send a message, exactly as the composer does.
pub(crate) async fn say(state: &AppState, id: SessionId, content: String) -> Result<()> {
    let input = MessageInput {
        id: uuid::Uuid::new_v4().to_string(),
        content,
        configuration_revision: None,
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    send_message(state, id, input, true).await.map(|_| ())
}

/// The task a new session is started for. Whoever starts it holds everything
/// else back until this is sent (`agent_sessions::starting`).
pub(crate) async fn first_message(
    state: &AppState,
    id: SessionId,
    message: uuid::Uuid,
    content: String,
) -> Result<()> {
    let input = MessageInput {
        id: message.to_string(),
        content,
        configuration_revision: None,
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    validate_message(&input)?;
    crate::worktree_setup::ready_for(state, id).await;
    let _guard = state.operations.lock().await;
    let session = session_record(state, id).await?;
    // Past the check of `send_now_locked`, and no restart is done first: one
    // asked for meanwhile waits for the turn this starts.
    dispatch_locked(state, &session, input, true, None)
        .await
        .map(|_| ())
}

/// A session that is being started takes nothing before its task.
pub(super) fn refuse_before_task(id: SessionId) -> Result<()> {
    if crate::agent_sessions::starting(id) {
        return Err(ApiError::conflict(crate::agent_sessions::BEING_STARTED));
    }
    Ok(())
}

/// Say something under an id of the caller's, starting the client if need be.
/// However often it is called with that id, the client gets it once.
pub(crate) async fn say_once(
    state: &AppState,
    id: SessionId,
    message: uuid::Uuid,
    content: String,
) -> Result<()> {
    let input = MessageInput {
        id: message.to_string(),
        content,
        configuration_revision: None,
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    send_message(state, id, input, true).await.map(|_| ())
}
/// Send a reminder to an existing client without reopening a stopped worker.
#[cfg(test)]
pub(crate) async fn say_if_running(state: &AppState, id: SessionId, content: String) -> Result<()> {
    say_to_running(state, id, content).await.map(|_| ())
}

/// Deliver an inbox only to a running client. False leaves it queued.
pub(crate) async fn say_to_running(
    state: &AppState,
    id: SessionId,
    content: String,
) -> Result<bool> {
    send_message(
        state,
        id,
        MessageInput {
            id: uuid::Uuid::new_v4().to_string(),
            content,
            configuration_revision: None,
            target_ref: None,
            mentions: Vec::new(),
            mentioned: Vec::new(),
            routed_ref: None,
            automated: true,
        },
        false,
    )
    .await
    .map(|response| response.1["id"].is_string())
}

/// Send an urgent system notice (such as a review budget reminder) to a running
/// session: steer if a turn is active, otherwise send if idle. Never starts a
/// stopped session.
pub(crate) async fn nudge_running(
    state: &AppState,
    id: SessionId,
    content: String,
) -> Result<bool> {
    let input = MessageInput {
        id: uuid::Uuid::new_v4().to_string(),
        content,
        configuration_revision: None,
        target_ref: None,
        mentions: Vec::new(),
        mentioned: Vec::new(),
        routed_ref: None,
        automated: true,
    };
    validate_message(&input)?;
    let _guard = state.operations.lock().await;
    refuse_before_task(id)?;
    let Some(runtime) = state.chats.get(id).filter(|r| r.running()) else {
        return Ok(false);
    };
    if runtime.busy.load(Ordering::Acquire) {
        return steer_locked(state, id, &runtime, input)
            .await
            .map(|response| response.1["id"].is_string());
    }
    if runtime.idle() {
        let session = session_record(state, id).await?;
        return send_locked(state, &session, input, false)
            .await
            .map(|response| response.1["id"].is_string());
    }
    Ok(false)
}
async fn open_conversation(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Session>> {
    crate::worktree_setup::ready_for(&state, id).await;
    let _guard = state.operations.lock().await;
    let session = session_record(&state, id).await?;
    if session.provider == ProviderKind::Terminal {
        return Err(ApiError::bad(
            "Terminals do not support structured conversations",
        ));
    }
    if session.interaction_mode != InteractionMode::Structured {
        if state
            .runtime
            .get(&id.to_string())
            .is_some_and(|r| r.running())
            || !matches!(
                session.status,
                SessionStatus::Stopped | SessionStatus::Failed
            )
        {
            return Err(ApiError::conflict(
                "End the original terminal session before enabling chat; it will not be taken over",
            ));
        }
        if !db(&state, move |s| {
            s.set_interaction_mode(id, InteractionMode::Structured)
        })
        .await?
        {
            return Err(ApiError::conflict("Session state changed"));
        }
    }
    start_locked(&state, &session_record(&state, id).await?).await?;
    Ok(Json(session_record(&state, id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MessageInput {
    pub(super) id: String,
    pub(super) content: String,
    pub(super) configuration_revision: Option<u64>,
    pub(super) target_ref: Option<tendly_domain::Ref>,
    /// Tickets or requirements the message is about; the recipient stays
    /// `target_ref`. Only a super agent's conversation takes them.
    #[serde(default)]
    pub(super) mentions: Vec<tendly_domain::Ref>,
    /// The ledger's snapshot of `mentions`, resolved when it was routed.
    #[serde(skip)]
    pub(super) mentioned: Vec<tendly_persistence::Mention>,
    #[serde(skip)]
    pub(super) routed_ref: Option<tendly_domain::Ref>,
    #[serde(skip)]
    pub(super) automated: bool,
}
/// How much of the earlier conversation goes ahead of the first message after
/// an endpoint or checkout change: the most recent turns, about 16k tokens.
const CARRIED_BYTES: usize = 64 * 1024;
pub(super) type CommandAck = (StatusCode, Json<Value>);
pub(super) fn accepted(id: Option<&str>, duplicate: bool) -> CommandAck {
    (
        StatusCode::ACCEPTED,
        Json(json!({"accepted":true,"id":id,"duplicate":duplicate})),
    )
}
async fn message(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<MessageInput>,
) -> Result<CommandAck> {
    validate_message(&input)?;
    if let Some(ack) = routing::person(&state, id, &input, false).await? {
        return Ok((StatusCode::ACCEPTED, Json(ack)));
    }
    send_message(&state, id, input, true).await
}

pub(crate) async fn resume_hanging(
    state: &AppState,
    id: SessionId,
    turn_seq: u64,
    content: &str,
) -> Result<()> {
    crate::worktree_setup::ready_for(state, id).await;
    let _guard = state.operations.lock().await;
    let activity = crate::agent_sessions::activity(state, id);
    if !matches!(activity, "stopped" | "idle") {
        return Ok(());
    }
    let page = db(state, move |store| store.conversation_page(id, None, 200)).await?;
    let Some(turn) = page
        .events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn")
        .filter(|turn| turn["status"] == "running" && turn["seq"].as_u64() == Some(turn_seq))
    else {
        return Ok(());
    };
    let Some(ticket) = db(state, move |store| store.ticket_of_session(id))
        .await?
        .filter(|ticket| {
            ticket.stage == tendly_domain::TicketStage::Running && ticket.stall.is_none()
        })
    else {
        return Ok(());
    };
    if !crate::worker_watchdog::claim_resume(state, id).await? {
        return Ok(());
    }
    let session = session_record(state, id).await?;
    let directory = match session.checkout_path {
        Some(path) => Some(std::path::PathBuf::from(path)),
        None => crate::root(state, ticket.workspace_id).await.ok(),
    };
    let handoff = crate::progress_notes::load_handoff(state, ticket.id, directory).await;
    agent_queue::enqueue_locked(state, id, content.to_owned(), true, Some(&handoff)).await?;
    persist(
        state,
        id,
        json!({"type":"turn","id":turn["id"],"status":"interrupted"}),
    )
    .await?;
    Ok(())
}

/// The explicit Stop route holds operations, so a watchdog cannot recover
/// the dangling turn left by a client which shut down without ending it.
pub(crate) async fn record_worker_manual_stop(state: &AppState, id: SessionId) -> Result<()> {
    let page = db(state, move |store| {
        if store.ticket_of_session(id)?.is_some() || store.remote_run_of_session(id)?.is_some() {
            return store.conversation_page(id, None, 1).map(Some);
        }
        Ok(None)
    })
    .await?;
    let Some(page) = page else {
        return Ok(());
    };
    agent_queue::prevent_reopen_locked(state, id)?;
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

/// Called with operations held, after the watchdog rechecks the active turn.
pub(crate) async fn interrupt_and_continue(
    state: &AppState,
    id: SessionId,
    content: &str,
) -> Result<()> {
    let Some(runtime) = state
        .chats
        .get(id)
        .filter(|runtime| runtime.activity() == "working")
    else {
        return Ok(());
    };
    runtime.send(json!({"type":"interrupt"})).await?;
    agent_queue::enqueue_locked(state, id, content.to_owned(), false, None).await
}

async fn send_message(
    state: &AppState,
    id: SessionId,
    input: MessageInput,
    start_if_stopped: bool,
) -> Result<CommandAck> {
    validate_message(&input)?;
    refuse_before_task(id)?;
    crate::worktree_setup::ready_for(state, id).await;
    let _guard = state.operations.lock().await;
    refuse_before_task(id)?;
    let session = session_record(state, id).await?;
    send_locked(state, &session, input, start_if_stopped).await
}

pub(super) fn validate_message(input: &MessageInput) -> Result<()> {
    if uuid::Uuid::parse_str(&input.id).is_err()
        || input.content.trim().is_empty()
        || input.content.len() > MAX_MESSAGE_BYTES
        || input.content.contains('\0')
    {
        return Err(ApiError::bad(
            "A message needs a UUID and 1–32768 bytes of text without NUL",
        ));
    }
    Ok(())
}

/// Deliver a message to the session's client. A restart waiting on a turn
/// that has just ended is done first, whoever sends (a person, a routed
/// message, the queue, a nudge): the message must not reach the client the
/// restart is about to replace. The caller holds operations.
pub(super) async fn send_locked(
    state: &AppState,
    session: &Session,
    input: MessageInput,
    start_if_stopped: bool,
) -> Result<CommandAck> {
    if brain_switch::flush_locked(state, session.id).await {
        // A queue retains its own message until the summary has completed.
        return Err(ApiError::conflict("Wait for the client switch to finish"));
    }
    let carries = !input.content.trim_start().starts_with('/');
    let Some(flushed) = restart::flush_locked(state, session.id, carries).await else {
        return send_now_locked(state, session, input, start_if_stopped, None).await;
    };
    if let Some(to) = flushed.handed_off_to {
        // The super agent moved to another client while this message waited
        // for its turn: the brain that now owns the work gets it.
        // It is busy with the first message the handoff sent, most likely:
        // then the message waits in its queue for that turn to end.
        if state
            .chats
            .get(to)
            .is_some_and(|r| r.running() && !r.idle())
        {
            agent_queue::enqueue_locked(state, to, input.content, true, None).await?;
            return Ok(accepted(None, false));
        }
        let successor = session_record(state, to).await?;
        let input = MessageInput {
            configuration_revision: None,
            ..input
        };
        return send_now_locked(state, &successor, input, true, None).await;
    }
    let restarted = session_record(state, session.id).await?;
    let result = send_now_locked(
        state,
        &restarted,
        input,
        start_if_stopped,
        flushed.notice.clone(),
    )
    .await;
    // The notice rode with the message; one that did not go out (refused,
    // or already delivered earlier) leaves the session unaware of its restart.
    if let Some(notice) = flushed.notice
        && !result
            .as_ref()
            .is_ok_and(|(_, ack)| ack["id"].is_string() && ack["duplicate"] == false)
    {
        let alone = MessageInput {
            id: uuid::Uuid::new_v4().to_string(),
            content: notice,
            configuration_revision: None,
            target_ref: None,
            mentions: Vec::new(),
            mentioned: Vec::new(),
            routed_ref: None,
            automated: true,
        };
        let _ = send_now_locked(state, &restarted, alone, false, None).await;
    }
    result
}

/// What is known of a message before it is delivered, by whichever way: one
/// taken before is answered as a repeat, whatever has changed since, and only
/// a new one is held to the configuration it was written under. The caller
/// holds operations, as a change of configuration does, and delivers before
/// letting go of it: nothing can move the session in between.
async fn settled_before(
    state: &AppState,
    session: &Session,
    input: &MessageInput,
) -> Result<Option<CommandAck>> {
    let (id, mid, content) = (session.id, input.id.clone(), input.content.clone());
    match db(state, move |s| s.chat_submission(id, &mid, &content)).await? {
        Some(true) => return Ok(Some(accepted(Some(&input.id), true))),
        Some(false) => {
            return Err(ApiError::conflict(
                "This message ID was already used for different text",
            ));
        }
        None => {}
    }
    if input
        .configuration_revision
        .is_some_and(|expected| expected != session.configuration_revision)
    {
        return Err(ApiError::conflict(
            "The session configuration changed. Refresh the selected endpoint before sending; this message was not dispatched.",
        ));
    }
    Ok(None)
}

/// `send_locked` without the restart check: for the restart's own notice,
/// which is sent once the restart has been done. Every message but a session's
/// task goes through here or `steer_locked`, and both refuse one that would
/// reach the client ahead of the task.
pub(super) async fn send_now_locked(
    state: &AppState,
    session: &Session,
    input: MessageInput,
    start_if_stopped: bool,
    preamble: Option<String>,
) -> Result<CommandAck> {
    refuse_before_task(session.id)?;
    dispatch_locked(state, session, input, start_if_stopped, preamble).await
}

/// Hand a message to the client. Only for `send_now_locked` and
/// `first_message`.
async fn dispatch_locked(
    state: &AppState,
    session: &Session,
    input: MessageInput,
    start_if_stopped: bool,
    preamble: Option<String>,
) -> Result<CommandAck> {
    let id = session.id;
    if let Some(ack) = settled_before(state, session, &input).await? {
        return Ok(ack);
    }
    let runtime = if start_if_stopped {
        start_locked(state, session).await?
    } else {
        // Read under the same operations lock used to stop a session.
        let Some(runtime) = state.chats.get(id).filter(|runtime| runtime.running()) else {
            return Ok(accepted(None, false));
        };
        runtime
    };
    if !runtime.idle() {
        return Err(ApiError::conflict(
            "Wait for the active turn and its approvals before sending another message",
        ));
    }
    // Read before the message is stored: storing it is what marks the new
    // context as spoken to. `/clear` carries nothing: it has to reach the
    // client as the command alone, and what it would carry is what it drops.
    let carried = if crate::native_chat::is_clear(&input.content) {
        None
    } else {
        db(state, move |s| s.carried_transcript(id, CARRIED_BYTES)).await?
    };
    let mid = input.id.clone();
    let content = input.content.clone();
    match submit(state, id, &input, mid, content, false).await? {
        MessageSubmission::Conflict => {
            return Err(ApiError::conflict(
                "This message ID was already used for different text",
            ));
        }
        MessageSubmission::Duplicate => return Ok(accepted(Some(&input.id), true)),
        MessageSubmission::New(event) => state.chats.publish(id, event),
    }
    if session.provider == ProviderKind::Codex && !crate::native_chat::is_clear(&input.content) {
        let mut speed = runtime.speed.lock().expect("Codex speed");
        speed.queued = Some(speed.fast);
        speed.sent_fast = None;
        speed.failed = false;
    }
    runtime.busy.store(true, Ordering::Release);
    crate::activity::session_changed(state, id).await;
    // What the client is told ahead of the message, which is stored as sent.
    let content = carried.unwrap_or_default()
        + &preamble.map(|text| text + "\n\n").unwrap_or_default()
        + &native_content(&input);
    if let Err(error) = runtime
        .send(json!({"type":"message","id":input.id,"content":content}))
        .await
    {
        // try_send failed before the value entered the queue. Keep the durable
        // receipt to prevent replay, but do not leave an imaginary active turn.
        runtime.busy.store(false, Ordering::Release);
        crate::activity::session_changed(state, id).await;
        persist(state,id,json!({"type":"error","message":"Message dispatch failed. Inspect conversation state before resending; the message is never replayed automatically."})).await?;
        persist(
            state,
            id,
            json!({"type":"turn","id":input.id,"status":"failed"}),
        )
        .await?;
        return Err(error);
    }
    Ok(accepted(Some(&input.id), false))
}
/// What became of a message the page has no answer for, by its ID: `arrived`,
/// `closed` (the ledger turned it down) or `absent`. Only ever reads, so one
/// that is absent may still be on its way.
async fn message_state(
    State(state): State<AppState>,
    Path((id, message)): Path<(SessionId, uuid::Uuid)>,
) -> Result<Json<Value>> {
    session_record(&state, id).await?;
    find_message(&state, id, message).await.map(Json)
}

/// The same, before the page lets the words go again under another ID. One the
/// server does not have is given up here: should its request still come, it is
/// refused, so the two can never both be delivered.
async fn release_message(
    State(state): State<AppState>,
    Path((id, message)): Path<(SessionId, uuid::Uuid)>,
) -> Result<Json<Value>> {
    let _guard = state.operations.lock().await;
    session_record(&state, id).await?;
    let found = find_message(&state, id, message).await?;
    if found["state"] == "absent" {
        db(&state, move |s| {
            s.void_chat_submission(id, &message.to_string())
        })
        .await?;
    }
    Ok(Json(found))
}

async fn find_message(state: &AppState, id: SessionId, message: uuid::Uuid) -> Result<Value> {
    let reference = tendly_domain::Ref::uuid(tendly_domain::RefKind::Message, message);
    let (submitted, routed) = db(state, move |s| {
        Ok((
            s.chat_submitted(id, &message.to_string())?,
            s.message_status_in(id, &reference)?,
        ))
    })
    .await?;
    let delivery = routed
        .as_ref()
        .and_then(|status| status["delivery"].as_str());
    let known = match delivery {
        _ if submitted => "arrived",
        Some("closed") => "closed",
        Some(_) => "arrived",
        None => "absent",
    };
    Ok(json!({
        "id": message,
        "state": known,
        "delivery": delivery,
        "reason": routed.as_ref().map(|status| &status["reason"]),
    }))
}

/// A message for the turn that is running: the client reads it at its next
/// step instead of after the turn. With no turn running it is an ordinary
/// message, so a turn that ended while it was being written loses nothing.
async fn steer(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<MessageInput>,
) -> Result<CommandAck> {
    validate_message(&input)?;
    if let Some(ack) = routing::person(&state, id, &input, true).await? {
        return Ok((StatusCode::ACCEPTED, Json(ack)));
    }
    {
        let _guard = state.operations.lock().await;
        session_record(&state, id).await?;
        refuse_before_task(id)?;
        if let Some(runtime) = state
            .chats
            .get(id)
            .filter(|r| r.running() && r.busy.load(Ordering::Acquire))
        {
            return steer_locked(&state, id, &runtime, input).await;
        }
    }
    message(State(state), Path(id), Json(input)).await
}

pub(super) async fn steer_locked(
    state: &AppState,
    id: SessionId,
    runtime: &ChatRuntime,
    input: MessageInput,
) -> Result<CommandAck> {
    refuse_before_task(id)?;
    let session = session_record(state, id).await?;
    if let Some(ack) = settled_before(state, &session, &input).await? {
        return Ok(ack);
    }
    let mid = input.id.clone();
    let content = input.content.clone();
    match submit(state, id, &input, mid, content, true).await? {
        MessageSubmission::Conflict => {
            return Err(ApiError::conflict(
                "This message ID was already used for different text",
            ));
        }
        MessageSubmission::Duplicate => return Ok(accepted(Some(&input.id), true)),
        MessageSubmission::New(event) => state.chats.publish(id, event),
    }
    runtime
        .send(json!({"type":"steer","id":input.id,"content":native_content(&input)}))
        .await?;
    Ok(accepted(Some(&input.id), false))
}

fn native_content(input: &MessageInput) -> std::borrow::Cow<'_, str> {
    if input.routed_ref.is_none() || input.content.trim_start().starts_with('/') {
        return input.content.as_str().into();
    }
    let mut prefix = refs_header(&input.mentioned);
    if let Some(target) = input
        .target_ref
        .as_ref()
        .filter(|target| target.kind == tendly_domain::RefKind::Requirement)
    {
        prefix += &format!("[target_ref: {target}]\n");
    }
    if prefix.is_empty() {
        return input.content.as_str().into();
    }
    (prefix + &input.content).into()
}

/// The lines ahead of a message which say exactly which tickets and
/// requirements the person means; empty when the message names none.
pub(crate) fn refs_header(mentions: &[tendly_persistence::Mention]) -> String {
    if mentions.is_empty() {
        return String::new();
    }
    let mut header = String::from("Tendly refs:\n");
    for mention in mentions {
        header += &format!("- {}", mention.reference);
        if let Some(key) = &mention.key {
            header += &format!(" {}", one_line(key));
        }
        header += &format!(" \"{}\" · {}", one_line(&mention.title), mention.state);
        if let Some(requirement) = &mention.requirement_ref {
            header += &format!(" · in {requirement}");
            if let Some(title) = &mention.requirement_title {
                header += &format!(" \"{}\"", one_line(title));
            }
        }
        header.push('\n');
    }
    header + "\n"
}

/// A name on one line of a header, quoted, and not much longer than a title.
fn one_line(text: &str) -> String {
    const MAX_CHARS: usize = 120;
    let flat: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('"', "'");
    if flat.chars().count() <= MAX_CHARS {
        return flat;
    }
    flat.chars().take(MAX_CHARS).collect::<String>() + "…"
}

async fn submit(
    state: &AppState,
    id: SessionId,
    input: &MessageInput,
    mid: String,
    content: String,
    steered: bool,
) -> Result<MessageSubmission> {
    let reference = input.routed_ref.clone();
    let source = if input.automated {
        tendly_domain::Ref::system()
    } else {
        tendly_domain::Ref::person()
    };
    db(state, move |store| match reference {
        Some(reference) => store.submit_routed_message(id, &mid, &content, steered, &reference),
        None => store.submit_chat_message_from(id, &mid, &content, steered, &source),
    })
    .await
}

async fn interrupt(State(state): State<AppState>, Path(id): Path<SessionId>) -> Result<CommandAck> {
    let _guard = state.operations.lock().await;
    session_record(&state, id).await?;
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        runtime.send(json!({"type":"interrupt"})).await?;
    }
    Ok(accepted(None, false))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PermissionInput {
    mode: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelInput {
    #[serde(default)]
    model: Option<String>,
    /// Empty puts the session back to the default depth.
    #[serde(default)]
    effort: Option<String>,
}
/// Choose the model for a running session.
///
/// This is deliberately not an endpoint change: it neither bumps the
/// configuration revision nor restarts the bridge, because both native clients
/// switch models in place and the conversation's context must survive it. The
/// client validates the name and refuses one it cannot serve.
async fn select_model(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<ModelInput>,
) -> Result<CommandAck> {
    let lost = {
        let session = session_record(&state, id).await?;
        let model = input.model.as_deref().map(str::trim);
        match (&session.endpoint_snapshot, model.filter(|m| !m.is_empty())) {
            (Some(profile), Some(model)) => {
                speed::lost_on(&state, &session, profile, Some(model), false).await?
            }
            _ => None,
        }
    };
    let _guard = state.operations.lock().await;
    let session = session_record(&state, id).await?;
    let model = input
        .model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty());
    if let Some(model) = model.as_deref()
        && (model.len() > 128 || model.chars().any(char::is_control))
    {
        return Err(ApiError::bad("Choose a model the client offers."));
    }
    if let Some(effort) = input.effort.as_deref()
        && !effort.is_empty()
        && !providers::EFFORT_LEVELS.contains(&effort)
    {
        return Err(ApiError::bad("Unsupported reasoning effort."));
    }
    // As when the session was made: no depth of its own means the endpoint's,
    // as it is set now, and the client's where the endpoint sets none.
    let depth = match input.effort {
        Some(effort) if effort.is_empty() => {
            let endpoint = match session.endpoint_profile_id {
                Some(profile) => {
                    db(&state, move |store| store.get_endpoint_profile(profile)).await?
                }
                None => None,
            };
            Some(Depth::Default(endpoint.and_then(|p| p.effort)))
        }
        effort => effort.map(Depth::Level),
    };
    if model.is_none() && depth.is_none() {
        return Err(ApiError::bad("Choose a model or a thinking depth."));
    }
    let runtime = state
        .chats
        .get(id)
        .filter(|r| r.running())
        .ok_or_else(|| ApiError::conflict("Start the session before choosing a model"))?;
    if depth.is_some() {
        *runtime.depth.lock().expect("chosen depth") = depth.clone();
    }
    runtime
        .send(model_command(model.as_deref(), depth.as_ref()))
        .await?;
    // A client refuses another model in the middle of a turn.
    if let Some(why) = lost.filter(|_| runtime.idle()) {
        speed::turn_off(&state, id, why).await?;
    }
    Ok(accepted(None, false))
}
/// How tools get approved, for a session that is already running.
///
/// The names are Tendly's and each bridge translates them, because the two
/// clients do not model this the same way: Claude Code switches a session-wide
/// mode, Codex decides per command. `danger` is the one that stops asking, and
/// it is named for what it costs rather than for what it saves.
///
/// Which modes a session actually offers comes from the client, in the same
/// settings event as its model list — Codex has no plan or accept-edits, and a
/// control that errors when used would be worse than one that is not there.
const PERMISSION_MODES: [&str; 4] = ["ask", "plan", "accept_edits", "danger"];

async fn select_permission(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<PermissionInput>,
) -> Result<CommandAck> {
    let _guard = state.operations.lock().await;
    session_record(&state, id).await?;
    if !PERMISSION_MODES.contains(&input.mode.as_str()) {
        return Err(ApiError::bad("Unsupported permission mode."));
    }
    state.chats.choose_permission(id, &input.mode);
    let Some(runtime) = state.chats.get(id).filter(|r| r.running()) else {
        // Stopped, or exited after a failed turn: the next start applies it.
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({"accepted":true,"id":null,"duplicate":false,"pending":true})),
        ));
    };
    runtime
        .send(json!({"type": "permission", "mode": input.mode}))
        .await?;
    Ok(accepted(None, false))
}

/// Absent means "leave the depth as it is". A `null` would reach the bridge as a
/// present-but-unusable value and be rejected, so the field is omitted entirely.
pub(super) fn model_command(model: Option<&str>, depth: Option<&Depth>) -> Value {
    let mut command = json!({"type": "model"});
    if let Some(model) = model {
        command["model"] = Value::from(model);
    }
    match depth {
        Some(Depth::Level(level)) => command["effort"] = Value::from(level.as_str()),
        Some(Depth::Default(endpoint)) => {
            command["effort"] = Value::from("default");
            if let Some(level) = endpoint {
                command["endpoint_effort"] = Value::from(level.as_str());
            }
        }
        None => {}
    }
    command
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalInput {
    request_id: String,
    decision: String,
    #[serde(default)]
    answers: HashMap<String, Vec<String>>,
}
async fn approval(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<ApprovalInput>,
) -> Result<CommandAck> {
    let _guard = state.operations.lock().await;
    session_record(&state, id).await?;
    let runtime = state
        .chats
        .get(id)
        .filter(|r| r.running())
        .ok_or_else(|| ApiError::conflict("The native request is no longer active"))?;
    if input.answers.len() > 16
        || input.answers.iter().any(|(k, v)| {
            k.len() > 200 || v.len() > 20 || v.iter().any(|s| s.len() > 8192 || s.contains('\0'))
        })
    {
        return Err(ApiError::bad("Approval answers exceed supported limits"));
    }
    if serde_json::to_vec(&input.answers)
        .map_err(ApiError::internal)?
        .len()
        > 128 * 1024
    {
        return Err(ApiError::bad(
            "Approval answers exceed the total size limit",
        ));
    }
    let allowed = runtime
        .approvals
        .lock()
        .expect("approvals")
        .get(&input.request_id)
        .is_some_and(|choices| {
            choices["choices"].as_array().is_some_and(|choices| {
                choices
                    .iter()
                    .any(|choice| choice.as_str() == Some(&input.decision))
            })
        });
    if !allowed {
        return Err(ApiError::conflict(
            "The request expired or does not support this decision",
        ));
    }
    runtime.send(json!({"type":"approval","request_id":input.request_id,"decision":input.decision,"answers":input.answers})).await?;
    let request = input.request_id.clone();
    if let Err(error) = db(&state, move |store| {
        store.finish_native_approval(id, &request, Some(&input.decision))
    })
    .await
    {
        tracing::warn!(session = %id, error = %error.message, "could not record approval decision");
    }
    Ok(accepted(Some(&input.request_id), false))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigurationInput {
    endpoint_profile_id: Option<uuid::Uuid>,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    confirmed: bool,
}
async fn configuration(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<ConfigurationInput>,
) -> Result<Json<Session>> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm a new native conversation before switching endpoints; displayed history is not forwarded",
        ));
    }
    if input
        .model
        .as_ref()
        .is_some_and(|m| m.len() > 200 || m.chars().any(char::is_control))
    {
        return Err(ApiError::bad("Invalid model identifier"));
    }
    crate::providers::validate_effort(input.effort.as_deref())?;
    // Another endpoint clears Fast by itself; another model of this one does
    // where it is known to be without it.
    let lost = {
        let session = session_record(&state, id).await?;
        match input.endpoint_profile_id {
            Some(pid) if Some(pid) == session.endpoint_profile_id => {
                match db(&state, move |s| s.get_endpoint_profile(pid)).await? {
                    Some(profile) => {
                        let model = input.model.as_deref().filter(|m| !m.trim().is_empty());
                        let model = model.or(profile.model.as_deref());
                        speed::lost_on(&state, &session, &profile, model, true).await?
                    }
                    None => None,
                }
            }
            _ => None,
        }
    };
    let _guard = state.operations.lock().await;
    brain_switch::ensure_available(&state, id)?;
    let session = session_record(&state, id).await?;
    if session.provider == ProviderKind::Terminal {
        return Err(ApiError::bad(
            "Terminal sessions do not use endpoint profiles",
        ));
    }
    let model = input.model.filter(|s| !s.trim().is_empty());
    let effort = input.effort.filter(|s| !s.trim().is_empty());
    // No switching to "no endpoint" -- a blank home with no sign-in. A
    // session that never had one (loaded from the client's own history, or
    // made before endpoints were required) keeps running as it is.
    if input.endpoint_profile_id.is_none() && session.endpoint_profile_id.is_some() {
        return Err(ApiError::bad(
            "Choose an endpoint profile to switch to; a session cannot switch to no endpoint",
        ));
    }
    let switching = input
        .endpoint_profile_id
        .filter(|pid| Some(*pid) != session.endpoint_profile_id);
    if let Some(pid) = input.endpoint_profile_id {
        let profile = db(&state, move |s| s.get_endpoint_profile(pid))
            .await?
            .ok_or_else(|| ApiError::missing("Profile"))?;
        if profile.provider != session.provider {
            return Err(ApiError::bad("Choose an endpoint for the same CLI"));
        }
        crate::providers::validate_profile(&profile)?;
        // Moving to another endpoint: only to one that can run it now.
        if switching.is_some() {
            crate::endpoint_usability::refuse_unusable(&state, &profile, model.as_deref()).await?;
        }
        if let Some(reference) = &profile.native_config {
            // A model and a depth are launch choices the client still resolves
            // against its own account, so an official account accepts them —
            // and for a model whose live switch the upstream refuses, choosing
            // it at launch is the only way through.
            crate::native_config::validate_reference(&state, &session.provider, reference)?;
        }
    }
    if state
        .runtime
        .get(&id.to_string())
        .is_some_and(|r| r.running())
    {
        return Err(ApiError::conflict(
            "End the native terminal session before changing its endpoint",
        ));
    }
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        if !runtime.idle() {
            return Err(ApiError::conflict(
                "Finish or interrupt the active turn and resolve approvals before switching",
            ));
        }
        state.chats.stop(id).await?;
        db(&state, move |s| {
            s.set_session_status(id, SessionStatus::Stopped)
        })
        .await?;
    }
    if !db(&state, move |s| {
        s.switch_session_configuration_with_effort(id, input.endpoint_profile_id, model, effort)
    })
    .await?
    {
        return Err(ApiError::conflict(
            "The session must be idle or stopped before changing its endpoint",
        ));
    }
    if let Some(why) = lost.filter(|_| switching.is_none()) {
        speed::turn_off(&state, id, why).await?;
    }
    if let Some(pid) = switching {
        crate::preferences::remember_endpoint(&state, session.provider, pid).await;
    }
    state.chats.publish(id, snapshot(&state, id).await?);
    Ok(Json(session_record(&state, id).await?))
}

/// Stop a structured session that is idle, before moving it; refuse one mid-turn
/// or waiting on an approval. A session not running needs nothing.
pub async fn stop_if_idle(state: &AppState, id: SessionId) -> Result<()> {
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        if !runtime.idle() {
            return Err(ApiError::conflict(
                "Finish or interrupt the active turn and resolve approvals before switching",
            ));
        }
        state.chats.stop(id).await?;
        db(state, move |s| {
            s.set_session_status(id, SessionStatus::Stopped)
        })
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod refs_tests {
    use super::*;
    use tendly_domain::{Ref, RefKind};
    use tendly_persistence::Mention;

    fn routed(content: &str, target: Option<Ref>, mentioned: Vec<Mention>) -> MessageInput {
        MessageInput {
            id: uuid::Uuid::new_v4().to_string(),
            content: content.into(),
            configuration_revision: None,
            target_ref: target,
            mentions: Vec::new(),
            mentioned,
            routed_ref: Some(Ref::uuid(RefKind::Message, uuid::Uuid::new_v4())),
            automated: false,
        }
    }

    fn ticket(requirement: uuid::Uuid) -> (Ref, Mention) {
        let reference = Ref::uuid(RefKind::Ticket, uuid::Uuid::new_v4());
        let mention = Mention {
            reference: reference.clone(),
            key: Some("A-2".into()),
            title: "Integration \"doc\"\nsecond line".into(),
            state: "review".into(),
            requirement_ref: Some(Ref::uuid(RefKind::Requirement, requirement)),
            requirement_title: Some("Feishu".into()),
        };
        (reference, mention)
    }

    #[test]
    fn the_header_names_each_reference_from_the_ledger_snapshot() {
        let requirement = uuid::Uuid::new_v4();
        let (reference, mention) = ticket(requirement);
        let whole = Mention {
            reference: Ref::uuid(RefKind::Requirement, requirement),
            key: None,
            title: "Feishu".into(),
            state: "active".into(),
            requirement_ref: None,
            requirement_title: None,
        };
        let header = refs_header(&[mention, whole]);
        assert_eq!(
            header,
            format!(
                "Tendly refs:\n- {reference} A-2 \"Integration 'doc' second line\" · review · in requirement:{requirement} \"Feishu\"\n- requirement:{requirement} \"Feishu\" · active\n\n"
            )
        );
        assert_eq!(refs_header(&[]), "");
    }

    #[test]
    fn the_brain_reads_the_refs_ahead_of_the_message() {
        let requirement = uuid::Uuid::new_v4();
        let (_, mention) = ticket(requirement);
        let input = routed("Write it", None, vec![mention.clone()]);
        let content = native_content(&input);
        assert!(content.starts_with("Tendly refs:\n- ticket:"), "{content}");
        assert!(content.ends_with("\n\nWrite it"), "{content}");

        // A requirement recipient keeps its marker after the refs.
        let target = Ref::uuid(RefKind::Requirement, requirement);
        let input = routed("Write it", Some(target.clone()), vec![mention.clone()]);
        let content = native_content(&input);
        assert!(
            content.contains(&format!("\n\n[target_ref: {target}]\nWrite it")),
            "{content}"
        );

        // A command goes alone, and so does a message without refs.
        assert_eq!(
            native_content(&routed("/clear", None, vec![mention])),
            "/clear"
        );
        assert_eq!(native_content(&routed("Plain", None, Vec::new())), "Plain");
    }

    #[test]
    fn a_long_title_is_cut_on_one_line() {
        let title = "x".repeat(300);
        let cut = one_line(&title);
        assert_eq!(cut.chars().count(), 121);
        assert!(cut.ends_with('…'));
    }
}
