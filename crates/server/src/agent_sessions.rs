//! Agent tools about sessions: start one alongside, follow it, point the
//! person at something, look at the quota.
//!
//! A session may start others -- Codex trying another approach on its own
//! branch while Claude keeps going, say -- and then read their replies and send
//! them messages. It may do that only for sessions it started, and a session
//! it started may not start more, so there is never a tree to lose track of.
//! The first start from a session is confirmed by the person; after that it
//! may start more without asking, at most a few running at once. Other
//! sessions' conversations stay out of reach.
use crate::{
    ApiError, AppState,
    activity::Answer,
    agent::{Caller, live, text},
    agent_config::who,
    db,
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Mutex, time::Duration};
use tendly_domain::{ProviderKind, Ref, RefKind, Session, SessionId};

static STARTING: Mutex<Option<HashSet<SessionId>>> = Mutex::new(None);

/// A session on its way to its task. While this lives nothing else is said to
/// it (`starting`): a message that arrives meanwhile waits for the task.
pub(crate) struct StartingGuard(SessionId);

impl StartingGuard {
    pub(crate) fn acquire(id: SessionId) -> Self {
        STARTING
            .lock()
            .expect("starting sessions")
            .get_or_insert_with(HashSet::new)
            .insert(id);
        Self(id)
    }
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        if let Some(all) = STARTING.lock().expect("starting sessions").as_mut() {
            all.remove(&self.0);
        }
        // What waited for it can go now.
        crate::scheduler::wake();
    }
}

/// What someone is told whose message cannot wait for the task.
pub(crate) const BEING_STARTED: &str =
    "The worker is being started and has not got its task yet. Send this again in a moment.";

/// Whether this was made for a ticket and ended without its task. It is not
/// started any more; what is said to it goes to the ticket's next worker. The
/// store keeps the mark whatever is recorded of the session afterwards.
pub(crate) fn never_briefed(session: &Session) -> bool {
    matches!(session.status, tendly_domain::SessionStatus::Failed)
        && session
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with(tendly_domain::NEVER_BRIEFED))
}

/// A start under way. One that fails, or whose caller went away in the middle,
/// leaves no client running that has no task.
struct Launching {
    state: AppState,
    id: SessionId,
    guard: Option<StartingGuard>,
}

impl Launching {
    fn begin(state: &AppState, id: SessionId) -> Self {
        Self {
            state: state.clone(),
            id,
            guard: Some(StartingGuard::acquire(id)),
        }
    }
    fn done(mut self) {
        self.guard = None;
    }
    async fn failed(self, why: &str) {
        abandon(&self.state, self.id, why).await;
        self.done();
    }
}

impl Drop for Launching {
    fn drop(&mut self) {
        let Some(guard) = self.guard.take() else {
            return;
        };
        let (state, id) = (self.state.clone(), self.id);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                abandon(&state, id, "the start was interrupted").await;
                drop(guard);
            });
        }
    }
}

/// End the client of a session whose start failed. Its record and its worktree
/// stay, for the usual cleaning up.
async fn abandon(state: &AppState, id: SessionId, why: &str) {
    let error = format!("{}: {why}", tendly_domain::NEVER_BRIEFED);
    for _ in 0..3 {
        // The lock a start takes: nobody starts it in between.
        let _guard = state.operations.lock().await;
        let stopped = state.chats.stop(id).await;
        let error = error.clone();
        let marked = db(state, move |store| {
            if store.historical_ticket_id(id)?.is_some() {
                return store.set_session_result(
                    id,
                    tendly_domain::SessionStatus::Failed,
                    Some(&error),
                );
            }
            match store.get_session(id)? {
                Some(session)
                    if !matches!(session.status, tendly_domain::SessionStatus::Failed) =>
                {
                    store.set_session_status(id, tendly_domain::SessionStatus::Stopped)
                }
                _ => Ok(false),
            }
        })
        .await;
        if let Err(error) = marked {
            tracing::warn!(session = %id, "could not record a failed start: {}", error.message);
        }
        crate::activity::session_changed(state, id).await;
        match stopped {
            Ok(()) => return,
            Err(error) => {
                tracing::warn!(session = %id, "a session that got no task is still shutting down: {}", error.message);
            }
        }
    }
}

pub(crate) fn starting(id: SessionId) -> bool {
    STARTING
        .lock()
        .expect("starting sessions")
        .as_ref()
        .is_some_and(|all| all.contains(&id))
}

/// Sessions one session may have running at once.
const RUNNING_CHILDREN: usize = 4;
const LONGEST_WAIT: u64 = 120;
const REPLY_CHARS: usize = 4000;

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

pub fn tools() -> Vec<Value> {
    vec![
        crate::agent::tool(
            "tendly_spawn",
            "Start another Claude Code, Codex, Pi or Gemini session in your workspace, with a first message. It runs on its own; follow it with tendly_session. Use it for independent work worth doing in parallel, not for quick questions. If it will change files while you or anyone else also does, make it isolated: it then works in a new Git worktree on a new branch started from yours, so neither of you overwrites the other, and the person reviews and merges that branch when it is done. Do not make worktrees or switch branches yourself for this. The first start is confirmed by the person; a started session cannot start more.",
            object(
                json!({
                    "provider": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()) },
                    "prompt": { "type": "string", "description": "The first message: a complete, self-contained task." },
                    "title": { "type": "string" },
                    "isolated": { "type": "boolean", "description": "Work in a new worktree of its own, on a new branch started from the one you are on. Default false: it shares your directory and sees your uncommitted changes." },
                    "branch": { "type": "string", "description": "With isolated: the new branch's name. Default: one named for the title. It must not be checked out anywhere already." },
                    "endpoint_id": { "type": "string", "description": "Endpoint profile id, one tendly_list endpoints shows as usable. There is no default: it may be left out only when the client has exactly one usable endpoint." },
                    "model": { "type": "string" },
                    "keep": { "type": "boolean", "description": "Keep it in the session list afterwards. Default false: a temporary session." }
                }),
                &["provider", "prompt"],
            ),
        ),
        crate::agent::tool(
            "tendly_session",
            "Follow the sessions you started (list, result, wait until its turn ends, message it), or manage your own session (rename, keep). Result and wait return a bounded last_reply by default. Set full_reply: true to read it in full. For a local ticket, pass its ticket id to result, wait or message to target its current worker. You cannot read sessions you did not start. restart ends a session's client and starts it again on its endpoint's current configuration (environment, proxy, context window; its model and depth stay), continuing the same conversation: a session you started or a ticket's worker (id), or your own session (no id). By default it waits for the session's turn to end; immediate cuts that turn. Your own session always restarts after your current turn ends, and then gets a short notice to carry on. handoff (super agent only) moves you to another client: a new super agent starts on provider and endpoint_id, takes over your open requirements, tickets and inbox, and gets your recent conversation; you stop after this turn. The person confirms it in the Tendly window.",
            object(
                json!({
                    "action": { "type": "string", "enum": ["list", "result", "wait", "message", "rename", "keep", "restart", "handoff"] },
                    "provider": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()), "description": "For handoff: the client to move to (another one than yours)." },
                    "endpoint_id": { "type": "string", "description": "For handoff: a usable endpoint of that client, from tendly_list endpoints." },
                    "model": { "type": "string", "description": "For handoff: optional model." },
                    "id": { "type": "string", "description": "A session you started or a local ticket you own, for result, wait, message and restart. Leave it out of restart to restart your own session." },
                    "immediate": { "type": "boolean", "description": "For restart of a session you started: restart now, cutting its current turn. Default false: after the turn ends. Not for your own session." },
                    "full_reply": { "type": "boolean", "description": "For result or wait: return the entire last_reply." },
                    "seconds": { "type": "integer", "minimum": 1, "maximum": LONGEST_WAIT, "description": "For wait. Default 60." },
                    "text": { "type": "string", "description": "For message." },
                    "mode": { "type": "string", "enum": ["queue", "steer"], "default": "queue", "description": "For message. Queue while busy, or steer the active turn where supported." },
                    "target_ref": { "description": "An owned ticket or session reference, as kind:id or {kind,id}. Use a ticket to deliver across worker restarts." },
                    "message_id": { "type": "string", "format": "uuid", "description": "Reuse this ID when retrying the same message." },
                    "caused_by": { "description": "Optional owned object or event that prompted the message." },
                    "title": { "type": "string", "description": "For rename: your own session's new title." }
                }),
                &["action"],
            ),
        ),
        crate::agent::tool(
            "tendly_show",
            "Show the person something in the Tendly window: a file (at a line), your working directory's Git changes, or your session (or one you started).",
            object(
                json!({
                    "file": { "type": "string", "description": "Path relative to your working directory, or absolute inside it." },
                    "line": { "type": "integer", "minimum": 1 },
                    "changes": { "type": "boolean", "description": "Open the Git changes view." },
                    "session_id": { "type": "string" }
                }),
                &[],
            ),
        ),
        crate::agent::tool(
            "tendly_usage",
            "The quota your session's official account last reported (Claude or ChatGPT sign-in managed in Tendly). Nothing is known for API-key endpoints.",
            object(json!({}), &[]),
        ),
    ]
}

async fn own_session(state: &AppState, caller: Caller, tool: &str) -> Result<Session, ApiError> {
    let Caller::Session(id) = caller else {
        return Err(ApiError::bad(format!(
            "{tool} works only from a session Tendly launched"
        )));
    };
    db(state, move |s| s.get_session(id))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))
}

pub(crate) fn session_id(arguments: &Value) -> Result<SessionId, ApiError> {
    text(arguments, "id")
        .or_else(|| text(arguments, "session_id"))
        .ok_or_else(|| ApiError::bad("id is required"))?
        .parse()
        .map_err(|_| ApiError::bad("id is not a session or ticket id"))
}

/// A session the caller started, or an error that says it is not one.
async fn child(state: &AppState, parent: SessionId, id: SessionId) -> Result<Session, ApiError> {
    if db(state, move |s| s.agent_parent(id)).await? != Some(parent) {
        return Err(ApiError::bad("That is not a session you started"));
    }
    db(state, move |s| s.get_session(id))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))
}

pub(crate) fn activity(state: &AppState, id: SessionId) -> &'static str {
    state
        .chats
        .get(id)
        .map_or("stopped", |runtime| runtime.activity())
}

/// Read backward until the latest reply's first part and the latest turn are found.
async fn latest_conversation(
    state: &AppState,
    session: SessionId,
) -> Result<(Option<String>, Option<String>), ApiError> {
    db(state, move |store| {
        let mut before = None;
        let mut turn = None;
        let mut message_id = None;
        let mut parts = Vec::new();
        let mut complete = false;
        loop {
            let page = store.conversation_page(session, before, 1_000)?;
            for event in page.events.into_iter().rev() {
                if turn.is_none() && event["type"] == "turn" {
                    turn = event["status"].as_str().map(str::to_owned);
                }
                if !complete && event["type"] == "message" && event["role"] == "assistant" {
                    let id = event["id"].as_str().unwrap_or_default();
                    if message_id.as_deref().is_some_and(|latest| latest != id) {
                        complete = true;
                    } else {
                        message_id.get_or_insert_with(|| id.to_owned());
                        parts.push(event["text"].as_str().unwrap_or_default().to_owned());
                        complete = event["delta"] != true;
                    }
                }
                if complete && turn.is_some() {
                    break;
                }
            }
            if (complete && turn.is_some()) || page.older.is_none() {
                break;
            }
            before = page.older;
        }
        parts.reverse();
        Ok((turn, message_id.map(|_| parts.concat())))
    })
    .await
}

async fn summary(
    state: &AppState,
    session: &Session,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let (turn, mut reply) = latest_conversation(state, session.id).await?;
    let mut result = json!({
        "id": session.id,
        "ref": Ref::uuid(RefKind::Session, session.id),
        "title": session.title,
        "provider": session.provider,
        "worktree": session.checkout_path,
        "branch": session.checkout_branch,
        "activity": activity(state, session.id),
        "last_turn": turn,
    });
    if let Some(unsent) = crate::conversations::fast_unsent(state, session.id).await? {
        result["codex_fast_unsent"] = unsent;
    }
    if arguments["full_reply"] != true
        && let Some(reply) = &mut reply
    {
        let total = reply.chars().count();
        let mut escaped_bytes = 0;
        let start = reply
            .char_indices()
            .rev()
            .take(REPLY_CHARS)
            .take_while(|&(_, ch)| {
                escaped_bytes += match ch {
                    '"' | '\\' => 2,
                    '\0'..='\u{1f}' => 6,
                    _ => ch.len_utf8(),
                };
                escaped_bytes <= 8_000
            })
            .last()
            .map_or(0, |(index, _)| index);
        if start > 0 {
            *reply = format!("…{}", &reply[start..]);
            result["last_reply_chars"] = json!(total);
            result["last_reply_full"] =
                json!({ "action": "result", "id": session.id, "full_reply": true });
        }
    }
    result["last_reply"] = json!(reply);
    Ok(result)
}

fn provider_of(arguments: &Value) -> Result<ProviderKind, ApiError> {
    text(arguments, "provider")
        .and_then(ProviderKind::parse_agent)
        .ok_or_else(|| ApiError::bad(format!("provider must be {}", ProviderKind::agent_names())))
}

/// A start someone asked for: what to run, and where in the workspace.
pub(crate) struct Start {
    pub(crate) provider: ProviderKind,
    pub(crate) prompt: String,
    pub(crate) title: String,
    pub(crate) isolated: bool,
    pub(crate) branch: Option<String>,
    pub(crate) keep: bool,
    pub(crate) endpoint_id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    /// Work in this checkout another session made, rather than the
    /// workspace or a new worktree: a ticket restarted on a new worker.
    pub(crate) checkout: Option<Reused>,
    pub(crate) ticket_git: Option<crate::checkouts::TicketCheckout>,
}

/// A checkout taken over from an earlier session: its path, branch and the
/// base it was made from.
pub(crate) struct Reused {
    pub(crate) path: String,
    pub(crate) branch: Option<String>,
    pub(crate) base: Option<String>,
}

/// Read a `tendly_spawn` call; `keep` is its default when the call says nothing.
pub(crate) fn start_of(arguments: &Value, keep: bool) -> Result<Start, ApiError> {
    let provider = provider_of(arguments)?;
    let prompt = text(arguments, "prompt")
        .ok_or_else(|| ApiError::bad("prompt is required"))?
        .to_owned();
    if prompt.len() > 32768 {
        return Err(ApiError::bad("The prompt is longer than 32768 bytes"));
    }
    let title = text(arguments, "title")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let first: String = prompt
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(48)
                .collect();
            format!("↳ {first}")
        });
    let branch = text(arguments, "branch").map(str::to_owned);
    let isolated = branch.is_some()
        || arguments
            .get("isolated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    Ok(Start {
        provider,
        prompt,
        title,
        isolated,
        branch,
        keep: arguments
            .get("keep")
            .and_then(Value::as_bool)
            .unwrap_or(keep),
        endpoint_id: text(arguments, "endpoint_id").map(str::to_owned),
        model: text(arguments, "model").map(str::to_owned),
        effort: None,
        checkout: None,
        ticket_git: None,
    })
}

/// The endpoint a session started with `tendly_spawn` gets when the call
/// names none. There is no default endpoint: only when exactly one of this
/// client's endpoints can run it now is that one taken; otherwise the call
/// is refused, saying which to name (tendly_list endpoints shows `usable`).
pub(crate) async fn sole_usable_endpoint(
    state: &AppState,
    provider: ProviderKind,
) -> Result<uuid::Uuid, ApiError> {
    let profiles: Vec<_> = db(state, |s| s.list_endpoint_profiles())
        .await?
        .into_iter()
        .filter(|profile| profile.provider == provider)
        .collect();
    let judged = crate::endpoint_usability::all(state, &profiles).await?;
    let usable: Vec<uuid::Uuid> = profiles
        .iter()
        .filter(|profile| judged.get(&profile.id).is_some_and(|u| u.usable()))
        .map(|profile| profile.id)
        .collect();
    match usable.as_slice() {
        [only] => Ok(*only),
        [] => Err(ApiError::bad(format!(
            "{} has no usable endpoint profile. Ask the person to add one, or fix one, in Settings → Endpoint profiles.",
            provider.label()
        ))),
        _ => Err(ApiError::bad(
            "Several endpoint profiles could start this; name one with endpoint_id (tendly_list endpoints shows them, with usable).",
        )),
    }
}

/// Sessions started by a session, or by another machine, start no more.
pub(crate) async fn started_by_another(state: &AppState, id: SessionId) -> Result<bool, ApiError> {
    Ok(state.peers.started_by_peer(id) || db(state, move |s| s.agent_parent(id)).await?.is_some())
}

pub async fn spawn(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let parent = own_session(state, caller, "tendly_spawn").await?;
    let parent_id = parent.id;
    if started_by_another(state, parent_id).await? {
        return Err(ApiError::bad(
            "A session started by another session cannot start more",
        ));
    }
    let running = db(state, move |s| s.agent_children(parent_id))
        .await?
        .into_iter()
        .filter(|id| live(state, *id))
        .count();
    if running >= RUNNING_CHILDREN {
        return Err(ApiError::conflict(format!(
            "{RUNNING_CHILDREN} sessions you started are still running; wait for one to finish"
        )));
    }
    let start = start_of(arguments, false)?;
    let who = who(state, caller).await;
    if !state.agents.may_spawn(parent_id) {
        let label = start.provider.label();
        let excerpt: String = start.prompt.chars().take(300).collect();
        let mut rows = vec![("Task", excerpt)];
        if start.isolated {
            rows.push((
                "Worktree",
                start
                    .branch
                    .clone()
                    .unwrap_or_else(|| "A new branch named for the task".into()),
            ));
        }
        let answer = state
            .activity
            .ask(
                who.clone(),
                "Start a {client} session",
                json!({ "client": label }),
                rows,
                vec!["It runs on its own. This session may then start more without asking, read their replies and message them."],
                None,
            )
            .await?;
        if !matches!(answer, Answer::Approved { .. }) {
            return Err(ApiError::conflict(
                "The person declined. No session was started.",
            ));
        }
        state.agents.allow_spawning(parent_id);
    }
    // From the branch this session is on, wherever that is checked out.
    let base = if parent.checkout_path.is_some() {
        parent.checkout_branch.clone()
    } else {
        None
    };
    let notice_from = (crate::agent_roles::role_of(state, caller).await?
        != Some(tendly_domain::AgentRole::Brain))
    .then_some(who);
    start_in(
        state,
        parent.workspace_id,
        start,
        base,
        notice_from,
        |id| async move { db(state, move |s| s.set_agent_parent(id, parent_id)).await },
    )
    .await
}

/// Create the session, put it in its own worktree if asked, and send the
/// task. `adopt` records who started it before anything else can see it.
pub(crate) async fn start_in<F, Fut>(
    state: &AppState,
    workspace: tendly_domain::WorkspaceId,
    start: Start,
    base: Option<String>,
    notice_from: Option<Value>,
    adopt: F,
) -> Result<Value, ApiError>
where
    F: FnOnce(SessionId) -> Fut,
    Fut: std::future::Future<Output = Result<(), ApiError>>,
{
    let Start {
        provider,
        prompt,
        title,
        isolated,
        branch,
        keep,
        endpoint_id,
        model,
        effort,
        checkout: reused,
        ticket_git,
    } = start;
    let endpoint_id = match endpoint_id {
        Some(id) => Some(id),
        None => Some(sole_usable_endpoint(state, provider).await?.to_string()),
    };
    let input: crate::CreateSession = serde_json::from_value(json!({
        "interaction_mode": "structured",
        "provider": provider,
        "title": title,
        "endpoint_profile_id": endpoint_id,
        "model": model,
        "effort": effort,
        "ephemeral": !keep,
    }))
    .map_err(|error| ApiError::bad(error.to_string()))?;
    let (_, axum::Json(created)) = crate::create_session(
        axum::extract::State(state.clone()),
        axum::extract::Path(workspace),
        axum::Json(input),
    )
    .await?;
    let id = created.id;
    let launching = Launching::begin(state, id);
    let mut checkout = (None, None, None);
    if let Some(reused) = reused {
        let label = reused
            .branch
            .clone()
            .unwrap_or_else(|| "Detached HEAD".into());
        let moved = (
            reused.path.clone(),
            reused.branch.clone(),
            reused.base.clone(),
        );
        let set = db(state, move |s| {
            s.set_session_checkout(
                id,
                Some(&moved.0),
                moved.1.as_deref(),
                moved.2.as_deref(),
                &label,
            )
        })
        .await;
        if !matches!(set, Ok(true)) {
            let error = set.err().unwrap_or_else(|| {
                ApiError::conflict("The new session could not take over the checkout")
            });
            launching.failed(&error.message).await;
            let _ = db(state, move |s| s.delete_session(id)).await;
            return Err(error);
        }
        checkout = (Some(reused.path), reused.branch, reused.base);
    }
    if let Err(error) = adopt(id).await {
        launching.failed(&error.message).await;
        return Err(error);
    }
    if checkout.0.is_none() && isolated {
        let moved = match crate::checkouts::isolate_child(state, id, branch, base, ticket_git).await
        {
            Ok(moved) => moved,
            Err(error) => {
                launching.failed(&error.message).await;
                let _ = db(state, move |s| s.delete_session(id)).await;
                return Err(error);
            }
        };
        checkout = (
            moved.checkout_path,
            moved.checkout_branch,
            moved.checkout_base,
        );
    }
    // Pin the commit after checkout creation and before the worker sees its task.
    if let Err(error) = crate::verifier::pin_baseline(state, id).await {
        launching.failed(&error.message).await;
        return Err(error);
    }
    let preparing = checkout
        .0
        .as_deref()
        .is_some_and(|path| crate::worktree_setup::preparing(state, path));
    if preparing {
        // The worktree's setup may take minutes; the task is sent once it is
        // done rather than holding this call open that long.
        let (state, path) = (state.clone(), checkout.0.clone());
        tokio::spawn(async move {
            crate::worktree_setup::ready(&state, path.as_deref()).await;
            #[cfg(test)]
            before_task::reached(&state, id).await;
            let started = async {
                let worker = db(&state, move |store| store.session_role(id)).await?
                    == Some(tendly_domain::AgentRole::Worker);
                let _dispatch = if worker {
                    // While setup ran, the ticket may have been cancelled, reassigned,
                    // or deleted with the brain. Check before the first message starts it.
                    let guard = crate::scheduler::PASS.lock().await;
                    let current = db(&state, move |store| store.ticket_of_session(id)).await?;
                    if current.is_none_or(|t| t.stage != tendly_domain::TicketStage::Running) {
                        return Ok(());
                    }
                    Some(guard)
                } else {
                    None
                };
                crate::conversations::first_message(&state, id, uuid::Uuid::new_v4(), prompt).await
            };
            let started = started.await;
            match &started {
                Ok(()) => launching.done(),
                Err(error) => launching.failed(&error.message).await,
            }
            if let Err(error) = started {
                let _ = crate::conversations::persist(
                    &state,
                    id,
                    json!({ "type": "error", "message": error.message }),
                )
                .await;
            }
        });
    } else {
        #[cfg(test)]
        before_task::reached(state, id).await;
        let sent =
            crate::conversations::first_message(state, id, uuid::Uuid::new_v4(), prompt).await;
        if let Err(error) = sent {
            launching.failed(&error.message).await;
            return Err(error);
        }
        launching.done();
    }
    if let Some(who) = notice_from {
        state.activity.notify_with(
            who,
            "Started session “{title}”",
            json!({ "title": created.title }),
            None,
            Some(json!({ "session_id": id })),
        );
    }
    Ok(json!({
        "started": {
            "id": id, "title": created.title, "provider": created.provider, "temporary": !keep,
            "worktree": checkout.0, "branch": checkout.1, "base": checkout.2,
            "preparing": preparing,
        },
        "next": if preparing {
            "Its worktree is being prepared; the task is sent when that is done. Call tendly_session with action wait or result and this id to follow it."
        } else {
            "Call tendly_session with action wait or result and this id to follow it."
        },
    }))
}

/// One line about a started session, for a list of them.
pub(crate) fn child_view(state: &AppState, session: &Session) -> Value {
    json!({
        "id": session.id, "ref": Ref::uuid(RefKind::Session, session.id), "title": session.title, "provider": session.provider,
        "worktree": session.checkout_path, "branch": session.checkout_branch,
        "activity": activity(state, session.id),
    })
}

/// `result`, `wait` and `message` on a session the caller may follow.
pub(crate) async fn follow(
    state: &AppState,
    target: Session,
    action: &str,
    arguments: &Value,
) -> Result<Value, ApiError> {
    match action {
        "result" => summary(state, &target, arguments).await,
        "wait" => {
            let seconds = arguments
                .get("seconds")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .clamp(1, LONGEST_WAIT);
            let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
            let mut done = false;
            // A turn just sent may not have begun: give it a moment to start
            // before an idle client is taken to mean a finished one.
            tokio::time::sleep(Duration::from_millis(500)).await;
            while tokio::time::Instant::now() < until {
                if matches!(
                    activity(state, target.id),
                    "idle" | "stopped" | "waiting_for_approval"
                ) {
                    done = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(750)).await;
            }
            let mut result = summary(state, &target, arguments).await?;
            result["finished_waiting"] = json!(done);
            Ok(result)
        }
        "message" => {
            let body = text(arguments, "text").ok_or_else(|| ApiError::bad("text is required"))?;
            let mode = match arguments.get("mode") {
                None => "queue",
                Some(Value::String(mode)) if matches!(mode.as_str(), "queue" | "steer") => mode,
                _ => return Err(ApiError::bad("mode must be queue or steer")),
            };
            crate::conversations::agent_message(state, target.id, body.to_owned(), mode).await
        }
        _ => Err(ApiError::bad(
            "action must be list, result, wait or message",
        )),
    }
}

/// Resolve either an owned ticket's current worker or an explicit child session.
async fn follow_target(
    state: &AppState,
    parent: SessionId,
    id: SessionId,
) -> Result<(Session, Option<tendly_domain::Ticket>), ApiError> {
    let (target, ticket) = db(state, move |store| {
        if let Some(ticket) = store.ticket(id)?
            && store
                .requirement(ticket.requirement_id)?
                .is_some_and(|requirement| requirement.brain_session_id == parent)
        {
            return Ok((ticket.session_id, Some(ticket)));
        }
        if store.agent_parent(id)? != Some(parent) {
            return Ok((Some(id), None));
        }
        Ok((Some(id), worker_ticket(store, parent, id)?))
    })
    .await?;
    let target =
        target.ok_or_else(|| ApiError::conflict("That ticket has no worker session yet"))?;
    Ok((child(state, parent, target).await?, ticket))
}

fn worker_ticket(
    store: &tendly_persistence::Store,
    parent: SessionId,
    id: SessionId,
) -> Result<Option<tendly_domain::Ticket>, tendly_persistence::DbError> {
    if store.agent_parent(id)? != Some(parent) {
        return Ok(None);
    }
    let current = store.ticket_of_session(id)?;
    if current.is_some() || store.session_role(id)? != Some(tendly_domain::AgentRole::Worker) {
        return Ok(current);
    }
    match store.historical_ticket_id(id)? {
        Some(ticket) => store.ticket(ticket),
        None => Ok(None),
    }
}

fn add_ticket_links(view: &mut Value, ticket: &tendly_domain::Ticket, session: SessionId) {
    view["ticket_id"] = json!(ticket.id);
    view["ticket_ref"] = json!(Ref::uuid(RefKind::Ticket, ticket.id));
    view["requirement_id"] = json!(ticket.requirement_id);
    view["current_session_id"] = json!(ticket.session_id);
    if let Some(restart) = ticket
        .restarts
        .iter()
        .find(|restart| restart.to_session_id == session)
    {
        view["previous_session_id"] = json!(restart.from_session_id);
        view["replaces"] = json!(
            restart
                .from_session_id
                .map(|id| Ref::uuid(RefKind::Session, id))
        );
    }
    if let Some(restart) = ticket
        .restarts
        .iter()
        .find(|restart| restart.from_session_id == Some(session))
    {
        view["next_session_id"] = json!(restart.to_session_id);
        view["superseded_by"] = json!(Ref::uuid(RefKind::Session, restart.to_session_id));
    }
}

pub async fn session(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let me = own_session(state, caller, "tendly_session").await?;
    match text(arguments, "action") {
        Some("list") => {
            let parent = me.id;
            let mut list = Vec::new();
            for id in db(state, move |s| s.agent_children(parent)).await? {
                if let Some(session) = db(state, move |s| s.get_session(id)).await? {
                    let mut view = child_view(state, &session);
                    if let Some(ticket) =
                        db(state, move |store| worker_ticket(store, parent, id)).await?
                    {
                        add_ticket_links(&mut view, &ticket, id);
                    }
                    list.push(view);
                }
            }
            Ok(json!(list))
        }
        Some("message")
            if db(state, move |store| store.session_role(me.id)).await?
                == Some(tendly_domain::AgentRole::Brain) =>
        {
            brain_message(state, me.id, arguments).await
        }
        Some(action @ ("result" | "wait" | "message")) => {
            let id = if let Some(value) = arguments.get("target_ref") {
                let target = message_target(value)?;
                target
                    .uuid_id()
                    .ok_or_else(|| ApiError::bad("Invalid target_ref"))?
            } else {
                session_id(arguments)?
            };
            let (target, ticket) = follow_target(state, me.id, id).await?;
            let session = target.id;
            let mut view = follow(state, target, action, arguments).await?;
            if let Some(ticket) = ticket {
                add_ticket_links(&mut view, &ticket, session);
            }
            Ok(view)
        }
        Some("rename") => {
            let title = crate::bounded_name(text(arguments, "title").unwrap_or(""))?;
            let id = me.id;
            let saved = title.clone();
            db(state, move |s| s.update_session_title(id, &saved))
                .await?
                .ok_or_else(|| ApiError::missing("Session"))?;
            state.chats.session_renamed(id);
            Ok(json!({ "renamed": title }))
        }
        Some("keep") => {
            let id = me.id;
            db(state, move |s| s.keep_session(id)).await?;
            Ok(json!({ "kept": true }))
        }
        Some("restart") => restart(state, &me, arguments).await,
        Some("handoff") => handoff(state, caller, &me, arguments).await,
        _ => Err(ApiError::bad(
            "action must be list, result, wait, message, rename, keep, restart or handoff",
        )),
    }
}

/// `restart`: the caller's own session (no id, or its own id), after its
/// turn; or a session it started, or its ticket's worker.
async fn restart(state: &AppState, me: &Session, arguments: &Value) -> Result<Value, ApiError> {
    let immediate = match arguments.get("immediate") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(immediate)) => *immediate,
        Some(_) => return Err(ApiError::bad("immediate must be true or false")),
    };
    let id = match arguments.get("id").or_else(|| arguments.get("session_id")) {
        None | Some(Value::Null) => None,
        Some(_) => Some(session_id(arguments)?),
    };
    let (target, by) = match id {
        None => (me.id, crate::conversations::RestartRequester::Itself),
        Some(id) if id == me.id => (me.id, crate::conversations::RestartRequester::Itself),
        Some(id) => {
            let (target, _) = follow_target(state, me.id, id).await?;
            (target.id, crate::conversations::RestartRequester::Agent)
        }
    };
    if immediate && by == crate::conversations::RestartRequester::Itself {
        return Err(ApiError::bad(
            "Your own session restarts only after your current turn ends; leave out immediate",
        ));
    }
    let mut result = crate::conversations::request_restart(state, target, by, immediate).await?;
    result["id"] = json!(target);
    Ok(result)
}

fn message_target(value: &Value) -> Result<Ref, ApiError> {
    let target: Ref =
        serde_json::from_value(value.clone()).map_err(|_| ApiError::bad("Invalid target_ref"))?;
    if !matches!(target.kind, RefKind::Ticket | RefKind::Session) {
        return Err(ApiError::bad("Use a ticket or session reference"));
    }
    Ok(target)
}

async fn brain_message(
    state: &AppState,
    brain: SessionId,
    arguments: &Value,
) -> Result<Value, ApiError> {
    use crate::conversations::routing::{StartRecipient, from_brain};

    let Some(value) = arguments.get("target_ref") else {
        let (session, ticket) = follow_target(state, brain, session_id(arguments)?).await?;
        let target = if let Some(ticket) = &ticket
            && ticket.session_id == Some(session.id)
        {
            Ref::uuid(RefKind::Ticket, ticket.id)
        } else {
            Ref::uuid(RefKind::Session, session.id)
        };
        let mut receipt = from_brain(
            state,
            brain,
            target,
            Some(session.id),
            StartRecipient::LegacySessionId,
            arguments,
        )
        .await?;
        // A ticket route can resolve to a replacement between lookup and delivery.
        let recipient = receipt["session_ref"]["id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .unwrap_or(session.id);
        receipt["id"] = json!(recipient);
        if let Some(ticket) = ticket {
            let ticket = if recipient == session.id {
                ticket
            } else {
                let id = ticket.id;
                db(state, move |store| store.ticket(id))
                    .await?
                    .unwrap_or(ticket)
            };
            add_ticket_links(&mut receipt, &ticket, recipient);
        }
        return Ok(receipt);
    };
    let target = message_target(value)?;
    let id = target
        .uuid_id()
        .ok_or_else(|| ApiError::bad("Invalid target_ref"))?;
    let (requested, start_recipient) = match target.kind {
        RefKind::Ticket => {
            let reference = target.clone();
            if !db(state, move |store| store.object_owned_by(&reference, brain)).await? {
                return Err(ApiError::missing("Target"));
            }
            let session = db(state, move |store| store.ticket(id))
                .await?
                .and_then(|ticket| ticket.session_id);
            (session, StartRecipient::Never)
        }
        _ => {
            child(state, brain, id).await?;
            let standalone = db(state, move |store| store.historical_ticket_id(id))
                .await?
                .is_none();
            let start = if standalone {
                StartRecipient::BestEffort
            } else {
                StartRecipient::Never
            };
            (Some(id), start)
        }
    };
    from_brain(state, brain, target, requested, start_recipient, arguments).await
}

/// Resolve a `tendly_show` file path for a worker: it must stay inside the
/// worker's own checkout (its worktree, or the workspace directory if not
/// isolated), never follow a symlink out of it, avoid protected paths, and
/// name an existing regular file. Returns the normalized checkout-relative
/// path with `/` separators.
fn resolve_worker_file(root: &std::path::Path, raw: &str, place: &str) -> Result<String, ApiError> {
    use std::path::{Component, Path};

    if raw.as_bytes().contains(&0) {
        return Err(ApiError::bad("File path contains NUL"));
    }
    let canonical_root = dunce::canonicalize(root)
        .map_err(|_| ApiError::conflict(format!("Worker {place} directory is unavailable")))?;
    if !canonical_root.is_dir() {
        return Err(ApiError::conflict(format!(
            "Worker {place} directory is unavailable"
        )));
    }

    let requested = Path::new(raw);
    let candidate = if requested.is_absolute() {
        if requested
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(ApiError::bad(format!(
                "Path traversal (..) is not allowed; file must be inside your {place}"
            )));
        }
        requested.to_path_buf()
    } else {
        let rel = crate::workspace_io::safe_relative(raw).map_err(|_| {
            ApiError::bad(format!(
                "File path is outside your {place} (path traversal is not allowed)"
            ))
        })?;
        if rel.as_os_str().is_empty() {
            return Err(ApiError::bad(format!(
                "File path must name a file inside your {place}"
            )));
        }
        canonical_root.join(rel)
    };

    let canonical = match dunce::canonicalize(&candidate) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Check the nearest existing ancestor first so out-of-bounds paths
            // always report a scope error rather than "not found".
            let mut ancestor = candidate.as_path();
            while !ancestor.exists() {
                let Some(parent) = ancestor.parent() else {
                    return Err(ApiError::bad(format!("File path is outside your {place}")));
                };
                if parent == ancestor {
                    return Err(ApiError::bad(format!("File path is outside your {place}")));
                }
                ancestor = parent;
            }
            let canonical_ancestor = dunce::canonicalize(ancestor)
                .map_err(|_| ApiError::bad(format!("File path is outside your {place}")))?;
            if !canonical_ancestor.starts_with(&canonical_root) {
                return Err(ApiError::bad(format!("File path is outside your {place}")));
            }
            if std::fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err(ApiError::bad(format!(
                    "Symlink target does not exist or is outside your {place}"
                )));
            }
            return Err(ApiError::bad(format!(
                "File not found in your {place}: {raw}"
            )));
        }
        Err(_) => {
            return Err(ApiError::bad(format!("File path is outside your {place}")));
        }
    };

    if !canonical.starts_with(&canonical_root) {
        return Err(ApiError::bad(format!("File path is outside your {place}")));
    }
    let relative = canonical
        .strip_prefix(&canonical_root)
        .map_err(|_| ApiError::bad(format!("File path is outside your {place}")))?;
    if relative.as_os_str().is_empty() {
        return Err(ApiError::bad("File path must name a file, not a directory"));
    }
    if crate::workspace_io::is_protected_path(relative) {
        return Err(ApiError::bad("Protected path cannot be opened"));
    }
    if let Ok(lexical_rel) = candidate.strip_prefix(&canonical_root)
        && crate::workspace_io::is_protected_path(lexical_rel)
    {
        return Err(ApiError::bad("Protected path cannot be opened"));
    }
    if !canonical.is_file() {
        return Err(ApiError::bad("File path must name a file, not a directory"));
    }

    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub async fn show(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let me = own_session(state, caller, "tendly_show").await?;
    let is_worker =
        crate::agent_roles::role_of(state, caller).await? == Some(tendly_domain::AgentRole::Worker);
    let target = if let Some(file) = text(arguments, "file") {
        let line = arguments.get("line").and_then(Value::as_u64);
        if is_worker {
            let workspace_id = me.workspace_id;
            let (root, place) = match me.checkout_path.as_deref().filter(|path| !path.is_empty()) {
                Some(checkout) => (std::path::PathBuf::from(checkout), "worktree"),
                None => {
                    let workspace = db(state, move |s| s.get_workspace(workspace_id))
                        .await?
                        .ok_or_else(|| ApiError::missing("Workspace"))?;
                    (std::path::PathBuf::from(workspace.root_path), "workspace")
                }
            };
            let raw = file.to_owned();
            let resolved =
                tokio::task::spawn_blocking(move || resolve_worker_file(&root, &raw, place))
                    .await
                    .map_err(ApiError::internal)??;
            json!({
                "kind": "file",
                "workspace_id": me.workspace_id,
                "path": resolved,
                "line": line,
                "checkout": me.checkout_path,
                "exact": true,
            })
        } else {
            json!({ "kind": "file", "workspace_id": me.workspace_id, "path": file, "line": line, "checkout": me.checkout_path })
        }
    } else if arguments.get("changes").and_then(Value::as_bool) == Some(true) {
        json!({ "kind": "changes", "workspace_id": me.workspace_id, "checkout": me.checkout_path })
    } else if text(arguments, "session_id").is_some() {
        let id = session_id(arguments)?;
        if id != me.id {
            if is_worker {
                return Err(ApiError::bad("A worker can only open its own session"));
            }
            child(state, me.id, id).await?;
        }
        json!({ "kind": "session", "session_id": id })
    } else {
        return Err(ApiError::bad("Give file, changes or session_id"));
    };
    state.activity.show(who(state, caller).await, target)?;
    Ok(json!({ "shown": true }))
}

pub async fn usage(state: &AppState, caller: Caller) -> Result<Value, ApiError> {
    let me = own_session(state, caller, "tendly_usage").await?;
    let Some(profile) = me
        .endpoint_profile_id
        .or(me.endpoint_snapshot.as_ref().map(|p| p.id))
    else {
        return Ok(
            json!({ "known": false, "why": "This session uses the client's own sign-in, which Tendly does not manage." }),
        );
    };
    let axum::Json(accounts) = crate::accounts::list(axum::extract::State(state.clone())).await?;
    let Some(account) = accounts
        .into_iter()
        .find(|account| account.profile_id == profile)
    else {
        return Ok(
            json!({ "known": false, "why": "Quota is known only for official accounts managed in Tendly, not API-key endpoints." }),
        );
    };
    let mut quota = crate::accounts::quota_summary(&account);
    quota["known"] = json!(true);
    Ok(quota)
}

/// `handoff`: the super agent asks to move itself to another client. The
/// person confirms; the handoff then waits for this turn to end.
async fn handoff(
    state: &AppState,
    caller: Caller,
    me: &Session,
    arguments: &Value,
) -> Result<Value, ApiError> {
    if crate::agent_roles::role_of(state, caller).await? != Some(tendly_domain::AgentRole::Brain) {
        return Err(ApiError::bad("Only a super agent can hand itself off"));
    }
    let provider: ProviderKind = serde_json::from_value(
        arguments
            .get("provider")
            .cloned()
            .ok_or_else(|| ApiError::bad("provider is required"))?,
    )
    .map_err(|_| ApiError::bad("provider is not a known client"))?;
    let endpoint_profile_id: uuid::Uuid = text(arguments, "endpoint_id")
        .ok_or_else(|| ApiError::bad("endpoint_id is required"))?
        .parse()
        .map_err(|_| ApiError::bad("endpoint_id is not an endpoint id"))?;
    let model = text(arguments, "model")
        .map(|model| model.trim().to_owned())
        .filter(|model| !model.is_empty());
    let profile = db(state, move |s| s.get_endpoint_profile(endpoint_profile_id))
        .await?
        .ok_or_else(|| ApiError::bad(format!("No endpoint profile {endpoint_profile_id}")))?;
    let mut rows = vec![
        ("From", format!("{} · {}", me.provider.label(), me.title)),
        ("To", format!("{} · {}", provider.label(), profile.name)),
    ];
    if let Some(model) = &model {
        rows.push(("Model", model.clone()));
    }
    let answer = state
        .activity
        .ask(
            who(state, caller).await,
            "Hand this super agent off to {client}",
            json!({ "client": provider.label() }),
            rows,
            vec!["A new super agent takes over its open requirements, tickets and inbox, with its recent conversation. This one stops after its current turn and stays, marked handed off."],
            None,
        )
        .await?;
    if !matches!(answer, Answer::Approved { .. }) {
        return Err(ApiError::conflict(
            "The person declined. Nothing was handed off.",
        ));
    }
    crate::brain_handoff::request(
        state,
        me.id,
        crate::brain_handoff::Plan {
            provider,
            endpoint_profile_id,
            model,
            title: None,
        },
        crate::conversations::RestartRequester::Itself,
    )
    .await
}

/// Lets a test act between a session being bound to its ticket and its task.
#[cfg(test)]
pub(crate) mod before_task {
    use std::{collections::HashMap, path::PathBuf, sync::Arc, sync::Mutex};
    use tokio::sync::{Semaphore, oneshot};

    type Held = (oneshot::Sender<uuid::Uuid>, Arc<Semaphore>);
    static HELD: Mutex<Option<HashMap<PathBuf, Held>>> = Mutex::new(None);

    /// Hold the next start under this state directory: the receiver says which
    /// session it is, and a permit lets it go on.
    pub(crate) fn hold(state: &crate::AppState) -> (oneshot::Receiver<uuid::Uuid>, Arc<Semaphore>) {
        let (reached, there) = oneshot::channel();
        let go = Arc::new(Semaphore::new(0));
        HELD.lock()
            .unwrap()
            .get_or_insert_default()
            .insert(state.state_dir.clone(), (reached, go.clone()));
        (there, go)
    }

    pub(super) async fn reached(state: &crate::AppState, id: uuid::Uuid) {
        let held = HELD
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|held| held.remove(&state.state_dir));
        if let Some((reached, go)) = held {
            let _ = reached.send(id);
            let _ = go.acquire().await;
        }
    }
}
