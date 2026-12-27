//! Durable next-turn messages from supervising agents.
use super::*;
use commands::{MessageInput, send_locked, steer_locked, validate_message};
use std::{fs, io::ErrorKind, path::PathBuf};

#[derive(Deserialize, serde::Serialize)]
struct Pending {
    id: uuid::Uuid,
    text: String,
    #[serde(default)]
    reopen: bool,
    #[serde(default)]
    live_only: bool,
}

impl Pending {
    fn input(&self) -> MessageInput {
        MessageInput {
            id: self.id.to_string(),
            content: self.text.clone(),
            configuration_revision: None,
            target_ref: None,
            mentions: Vec::new(),
            mentioned: Vec::new(),
            routed_ref: None,
            automated: true,
        }
    }
}

fn directory(state: &AppState) -> PathBuf {
    state.state_dir.join("agent-message-queue")
}

fn load(state: &AppState, id: SessionId) -> Result<Option<Pending>> {
    match fs::read(directory(state).join(id.to_string())) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(ApiError::internal),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ApiError::internal(error)),
    }
}

fn save(state: &AppState, id: SessionId, pending: &Pending) -> Result<()> {
    let dir = directory(state);
    fs::create_dir_all(&dir).map_err(ApiError::internal)?;
    let path = dir.join(id.to_string());
    let staging = path.with_extension("tmp");
    let bytes = serde_json::to_vec(pending).map_err(ApiError::internal)?;
    fs::write(&staging, bytes).map_err(ApiError::internal)?;
    fs::rename(staging, path).map_err(ApiError::internal)
}

/// Whether a supervising agent's message waits here for this session.
pub(crate) fn has_pending(state: &AppState, id: SessionId) -> bool {
    directory(state).join(id.to_string()).exists()
}

fn remove(state: &AppState, id: SessionId) -> Result<()> {
    fs::remove_file(directory(state).join(id.to_string())).map_err(ApiError::internal)
}

pub(crate) async fn agent_message(
    state: &AppState,
    id: SessionId,
    text: String,
    mode: &str,
) -> Result<Value> {
    let mut pending = Pending {
        id: uuid::Uuid::new_v4(),
        text,
        reopen: false,
        live_only: false,
    };
    validate_message(&pending.input())?;
    if !crate::agent_sessions::starting(id) {
        crate::worktree_setup::ready_for(state, id).await;
    }
    let _guard = state.operations.lock().await;
    let session = session_record(state, id).await?;
    if crate::agent_sessions::starting(id) {
        merge_pending(state, id, &mut pending).await?;
        save(state, id, &pending)?;
        return Ok(json!({
            "id":id,"sent":false,"delivery":"queued",
            "reason":"The session is being started; this follows its task",
        }));
    }
    let running = state.chats.get(id).filter(|r| r.running());
    let busy = running.as_ref().is_some_and(|r| !r.idle());
    let supports_steer = crate::adapters::capabilities(session.provider).is_some_and(|c| c.steer);
    if mode == "steer"
        && supports_steer
        && let Some(runtime) = running.filter(|r| r.busy.load(Ordering::Acquire))
    {
        let _ = steer_locked(state, id, &runtime, pending.input()).await?;
        return Ok(json!({"id":id,"sent":true,"delivery":"steered"}));
    }

    let already_queued = merge_pending(state, id, &mut pending).await?;
    // A restart waiting for the turn's end comes first: the scheduler's pass
    // runs it before delivering, so the message reaches the restarted client.
    if busy
        || already_queued
        || super::restart::is_pending(state, id)
        || brain_switch::pending(state, id).is_some()
    {
        save(state, id, &pending)?;
        crate::scheduler::wake();
        let mut result = json!({"id":id,"sent":false,"delivery":"queued"});
        if mode == "steer" {
            result["reason"] = json!(if supports_steer {
                "There is no active turn available to steer"
            } else {
                "This client does not support steering"
            });
        }
        return Ok(result);
    }
    let _ = send_locked(state, &session, pending.input(), true).await?;
    Ok(json!({"id":id,"sent":true,"delivery":"delivered"}))
}

// Called with the operations lock held, so recovery and ordinary messages
// share the same durable queue and cannot race delivery.
pub(super) async fn enqueue_locked(
    state: &AppState,
    id: SessionId,
    text: String,
    reopen: bool,
    handoff: Option<&crate::scheduler::Handoff>,
) -> Result<()> {
    let mut pending = Pending {
        id: uuid::Uuid::new_v4(),
        text,
        reopen,
        live_only: !reopen,
    };
    merge_pending(state, id, &mut pending).await?;
    if let Some(handoff) = handoff {
        let budget = super::MAX_MESSAGE_BYTES.saturating_sub(pending.text.len());
        pending.text.push_str(&crate::progress_notes::handoff_text(
            handoff.note.as_ref(),
            handoff.git.as_deref(),
            budget,
        ));
    }
    validate_message(&pending.input())?;
    save(state, id, &pending)?;
    crate::scheduler::wake();
    Ok(())
}

/// An explicit stop takes precedence over a recovery message already queued.
/// Leave any merged agent messages parked for the next explicit start.
pub(super) fn prevent_reopen_locked(state: &AppState, id: SessionId) -> Result<()> {
    if let Some(mut pending) = load(state, id)?
        && pending.reopen
    {
        pending.reopen = false;
        save(state, id, &pending)?;
    }
    Ok(())
}

async fn merge_pending(state: &AppState, id: SessionId, pending: &mut Pending) -> Result<bool> {
    if let Some(previous) = load(state, id)? {
        // A restart can happen after submission and before queue removal.
        let mid = previous.id.to_string();
        let content = previous.text.clone();
        if db(state, move |s| s.chat_submission(id, &mid, &content))
            .await?
            .is_some()
        {
            remove(state, id)?;
        } else {
            pending.text = format!("{}\n\n{}", previous.text, pending.text);
            pending.live_only &= previous.live_only;
            pending.reopen |= previous.reopen;
            // Only one client turn will be sent, so apply its existing size limit.
            validate_message(&pending.input())?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn view(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Value>> {
    session_record(&state, id).await?;
    let mut view = json!(load(&state, id)?);
    if view.is_object()
        && !state.chats.get(id).is_some_and(|r| r.running())
        && crate::scheduler::dispatch_paused(&state)
    {
        view["held"] = json!(crate::scheduler::PAUSED_START);
    }
    Ok(Json(view))
}

pub(crate) async fn drain_agent_queue(state: &AppState) {
    if let Err(error) = routing::drain(state).await {
        tracing::warn!(error = %error.message, "could not drain routed messages");
    }
    let entries = match fs::read_dir(directory(state)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(%error, "could not read agent message queue");
            return;
        }
    };
    for entry in entries.flatten() {
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<SessionId>().ok())
        else {
            continue;
        };
        if let Err(error) = deliver(state, id).await {
            tracing::warn!(%id, error = %error.message, "could not deliver queued agent message");
        }
    }
}

async fn deliver(state: &AppState, id: SessionId) -> Result<()> {
    if crate::agent_sessions::starting(id) {
        return Ok(());
    }
    crate::worktree_setup::ready_for(state, id).await;
    let _guard = state.operations.lock().await;
    if crate::agent_sessions::starting(id) {
        return Ok(());
    }
    let Some(pending) = load(state, id)? else {
        return Ok(());
    };
    if pending.live_only {
        let current = db(state, move |store| store.ticket_of_session(id)).await?;
        let Some(runtime) = state.chats.get(id).filter(|runtime| runtime.running()) else {
            return remove(state, id);
        };
        if current.is_none_or(|ticket| {
            ticket.stage != tendly_domain::TicketStage::Running || ticket.stall.is_some()
        }) {
            return remove(state, id);
        }
        if runtime.idle() && !crate::scheduler::dispatch_paused(state) {
            let session = session_record(state, id).await?;
            let _ = send_locked(state, &session, pending.input(), false).await?;
            return remove(state, id);
        }
        return Ok(());
    }
    let ticket = db(state, move |store| store.historical_ticket_id(id)).await?;
    if let Some(ticket) = ticket {
        if pending.reopen
            && db(state, move |store| store.ticket_of_session(id))
                .await?
                .is_some_and(|ticket| {
                    ticket.stage == tendly_domain::TicketStage::Running && ticket.stall.is_none()
                })
        {
            if state
                .chats
                .get(id)
                .is_some_and(|runtime| runtime.running() && !runtime.idle())
            {
                return Ok(());
            }
            // Resuming a worker reopens its native conversation: never on
            // Tendly's own while the person has paused dispatch.
            if held_while_paused(state, id, "worker resume") {
                return Ok(());
            }
            let session = session_record(state, id).await?;
            let _ = send_locked(state, &session, pending.input(), true).await?;
            return remove(state, id);
        }
        let mid = pending.id.to_string();
        let content = pending.text.clone();
        if db(state, move |store| {
            store.chat_submission(id, &mid, &content)
        })
        .await?
        .is_none()
        {
            routing::import(state, id, pending.id, pending.text, ticket).await?;
            crate::scheduler::wake();
        }
        return remove(state, id);
    }
    let session = match session_record(state, id).await {
        Ok(session) => session,
        Err(error) if error.status == StatusCode::NOT_FOUND => return remove(state, id),
        Err(error) => return Err(error),
    };
    if state
        .chats
        .get(id)
        .is_some_and(|r| r.running() && !r.idle())
    {
        return Ok(());
    }
    if held_while_paused(state, id, "queued agent message") {
        return Ok(());
    }
    let _ = send_locked(state, &session, pending.input(), true).await?;
    remove(state, id)
}

/// A stopped session stays stopped while dispatch is paused: the message
/// waits in the queue, and the first pass after resuming delivers it. A
/// running session still gets it, since nothing has to start.
fn held_while_paused(state: &AppState, id: SessionId, what: &str) -> bool {
    if state.chats.get(id).is_some_and(|r| r.running()) || !crate::scheduler::dispatch_paused(state)
    {
        return false;
    }
    crate::scheduler::held_start(id, what);
    true
}
