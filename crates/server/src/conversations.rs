//! Structured native-client transport. The CLI owns the Agent loop and tool
//! execution; this module only supervises JSONL, persistence and UI decisions.
//!
//! This file holds the state of each running conversation ([`ChatRuntime`]),
//! the registry of them ([`ChatManager`]) and the routes. `commands.rs` has
//! the handlers that act on a conversation (open, message, steer, interrupt,
//! approvals, model, permission and endpoint), `history.rs` the stored
//! conversation (appending, pages, snapshots and search), `supervisor.rs`
//! starting a client and supervising it, `events.rs` what a client may report
//! and what each event changes, and `socket.rs` the stream a view follows.
use crate::chat_adapter::{ChatCommand, ChatInit, ClientAdapter, Depth, dispatch};
use crate::{ApiError, AppState, Result, db, providers, session_record};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::Response,
    routing::{get, patch, post},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};
use tendly_domain::{InteractionMode, ProviderKind, Session, SessionId, SessionStatus};
use tendly_persistence::MessageSubmission;
use tokio::sync::{Notify, broadcast, mpsc};

mod agent_queue;
mod brain_switch;
mod commands;
mod events;
pub(crate) mod handoff;
mod history;
mod restart;
pub(crate) mod routing;
mod socket;
mod speed;
pub(crate) use speed::fast_unsent;
mod supervisor;
#[cfg(test)]
mod tests;

pub(crate) use agent_queue::{agent_message, drain_agent_queue, has_pending as has_agent_message};
pub use commands::*;
pub(crate) use events::*;
pub use history::*;
pub(crate) use restart::{
    Requester as RestartRequester, request as request_restart, run_due as run_due_restarts,
};
pub use supervisor::*;

#[derive(Clone, Default)]
pub struct ChatManager {
    sessions: Arc<Mutex<HashMap<SessionId, Arc<ChatRuntime>>>>,
    channels: Arc<Mutex<HashMap<SessionId, broadcast::Sender<Value>>>>,
    /// The permission mode last chosen for each session. The clients forget
    /// it on every restart -- and a session whose turns keep failing restarts
    /// on every message -- so it is reapplied at each start, ahead of the
    /// saved preference. A choice made while the client is stopped waits here
    /// instead of being refused.
    permissions: Arc<Mutex<HashMap<SessionId, String>>>,
    /// When a start was last refused because the limit was reached; cleared
    /// by the next start the limit lets through. What the panel warns about.
    refused: Arc<Mutex<Option<Instant>>>,
    /// In-place switches have their own cancellation route.
    switches: Arc<Mutex<HashMap<SessionId, brain_switch::Plan>>>,
    restarts: Arc<Mutex<HashMap<SessionId, restart::Pending>>>,
}
/// How long stopping a conversation waits for it to end. Its supervisor may
/// still be starting the client (an in-process adapter allows 5 s for that)
/// and then stops it (6 s for the client's task), so a shorter wait reports
/// "still shutting down" for a conversation that is ending normally.
const STOP_WAIT: Duration = Duration::from_secs(12);

/// The most native chat processes that may run at once, unless the person
/// set another number (`native_chat_limit` in the scheduling settings). It is
/// what a host is expected to carry, so a conversation that leaks its place
/// keeps everything after it from starting.
pub(crate) const CHAT_LIMIT: usize = 32;
/// The range the person may move that limit in. The floor leaves room for a
/// super agent, its default four workers, a reviewer and a session or two of
/// the person's own; the ceiling is past what one machine's memory carries
/// in native clients. Neither end switches the protection off.
pub(crate) const MIN_CHAT_LIMIT: usize = 8;
pub(crate) const MAX_CHAT_LIMIT: usize = 128;

/// How long a registration that never named a process may stand before what
/// was starting it is counted as gone. Longer than every adapter's own start
/// allowance (30 s here, 5 s in process, 6 s to stop), so nothing that is
/// still coming up is released by it.
const START_STALE: Duration = Duration::from_secs(120);

/// What the native-chat limit counts, and what a panel may show beside the
/// slots: one number, with what the conversations behind it are doing. The
/// limit check and the panel read this from the same place, so a refusal and
/// a displayed count can never disagree.
#[derive(Debug, Clone, Serialize)]
pub struct ChatLoad {
    /// Conversations with a supervisor and a client behind them.
    pub running: usize,
    pub limit: usize,
    /// Of `running`, by what each is doing (`starting`, `working`, `idle`,
    /// `waiting_for_approval`).
    pub activity: BTreeMap<&'static str, usize>,
    /// Registrations this look released, because nothing was behind them.
    pub released: usize,
    /// Seconds since a start was last refused because the limit was reached.
    /// None when none was, or when a later start got its place.
    pub refused_secs_ago: Option<u64>,
}

impl ChatLoad {
    /// The detail a refusal carries and the panel shows: `3 working, 2 idle`.
    pub fn detail(&self) -> String {
        if self.activity.is_empty() {
            return "none running".into();
        }
        self.activity
            .iter()
            .map(|(activity, count)| {
                let activity = match *activity {
                    "waiting_for_approval" => "waiting for approval",
                    activity => activity,
                };
                format!("{count} {activity}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The native-chat count against the limit the person set.
pub(crate) fn chat_load(state: &AppState) -> ChatLoad {
    state.chats.load(crate::scheduler::native_chat_limit(state))
}

/// Whether one more native chat may start now, under the limit the person
/// set; the refusing count otherwise.
pub(crate) fn admit_chat(state: &AppState) -> std::result::Result<ChatLoad, ChatLoad> {
    state
        .chats
        .admit(crate::scheduler::native_chat_limit(state))
}

pub(crate) fn pending_permissions(state: &AppState, session: SessionId) -> Vec<Value> {
    let Some(runtime) = state.chats.get(session).filter(|runtime| runtime.running()) else {
        return Vec::new();
    };
    runtime
        .approvals
        .lock()
        .expect("approvals")
        .values()
        .filter(|event| event["questions"].as_array().is_none_or(Vec::is_empty))
        .map(|event| {
            let mut event = event.clone();
            event["session_id"] = json!(session);
            event
        })
        .collect()
}

pub struct ChatRuntime {
    speed: crate::codex_chat::SharedSpeed,
    commands: mpsc::Sender<Value>,
    stop: Notify,
    changed: Notify,
    done: Notify,
    running: AtomicBool,
    finished: AtomicBool,
    ready: AtomicBool,
    busy: AtomicBool,
    last_turn_ended: Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    /// When the client last said anything, in milliseconds; 0 before that.
    heard: AtomicI64,
    quota_exhausted: AtomicBool,
    endpoint: Option<(crate::endpoint_health::Key, Option<String>)>,
    turn_health: Mutex<Option<(Instant, Option<crate::endpoint_health::TurnFailure>)>>,
    approvals: Mutex<std::collections::BTreeMap<String, Value>>,
    /// The process this conversation owns: the bridge, with the native client
    /// beneath it, or the native client itself. Known once it has started.
    pid: Mutex<Option<u32>>,
    /// The running turn and its reminders, for a worker's reports
    /// (agent_roles.rs).
    pub(crate) worker: Mutex<crate::agent_roles::TurnWatch>,
    /// The task that answers for this conversation, once it has one. A task
    /// that ended -- normally, by panicking, or because nothing could start
    /// it -- leaves no one to clear the flag, so this, not the flag, is what
    /// says whether the conversation is still there.
    supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// When it was registered. The evidence for the one case liveness cannot
    /// answer: nothing was ever recorded for it.
    registered: Instant,
    /// The context window (and Claude Code's compaction window) it was
    /// launched with, to tell when the endpoint's setting has moved since.
    launch_window: Mutex<Option<crate::model_limits::LaunchWindow>>,
    /// The depth last asked of the client, until it reports running at it and
    /// the session keeps it for its next launch.
    depth: Mutex<Option<Depth>>,
}
impl ChatRuntime {
    pub(crate) fn launch_window(&self) -> Option<crate::model_limits::LaunchWindow> {
        *self.launch_window.lock().expect("launch window")
    }
    /// Whether this conversation holds one of the limit's places: it is meant
    /// to be running, and the task that supervises it is still there.
    pub fn running(&self) -> bool {
        self.running.load(Ordering::Acquire) && self.supervised()
    }
    fn supervised(&self) -> bool {
        self.supervisor
            .lock()
            .expect("chat supervisor")
            .as_ref()
            .is_none_or(|task| !task.is_finished())
    }
    /// The task that supervises it, kept so its end can be seen.
    pub(crate) fn supervised_by(&self, task: tokio::task::JoinHandle<()>) {
        *self.supervisor.lock().expect("chat supervisor") = Some(task);
    }
    /// Let go of this conversation's place. Idempotent, and every ending path
    /// may reach it: an entry that outlived its client must never keep the
    /// next start out.
    pub(crate) fn retire(&self) {
        self.running.store(false, Ordering::Release);
        self.ready.store(false, Ordering::Release);
        self.busy.store(false, Ordering::Release);
        self.changed.notify_waiters();
        // A supervisor still waiting somewhere is told to go, too.
        self.stop.notify_one();
        if !self.finished.swap(true, Ordering::AcqRel) {
            self.done.notify_waiters();
        }
    }
    /// Whether nothing is left behind this registration any more: its
    /// supervisor is gone, the process it owned has exited, or it never named
    /// a process and has been waiting longer than any start takes.
    fn orphaned(&self) -> bool {
        !self.supervised() || self.client_gone() || self.stalled_start()
    }
    /// The client this conversation started is no longer a process.
    fn client_gone(&self) -> bool {
        self.client_pid()
            .is_some_and(|pid| !tendly_runtime::process::alive(pid))
    }
    /// Whether anything of the client it started is still a process. A start
    /// that failed while one was up keeps its place until that one is gone:
    /// starting another over it would put two clients on one conversation.
    pub(crate) fn has_client(&self) -> bool {
        self.client_pid()
            .is_some_and(tendly_runtime::process::alive)
    }
    fn client_pid(&self) -> Option<u32> {
        *self.pid.lock().expect("chat pid")
    }
    fn stalled_start(&self) -> bool {
        !self.ready.load(Ordering::Acquire)
            && self.client_pid().is_none()
            && self.registered.elapsed() > START_STALE
    }
    /// Release a registration nothing stands behind any more, and say whether
    /// it did. The check runs before the limit is applied, so a leaked place
    /// is reclaimed by the next attempt instead of needing a restart. The
    /// entry stays in the registry, marked stopped, so every reader of the
    /// session keeps seeing it as stopped rather than as never seen.
    pub(crate) fn reclaim(&self) -> bool {
        if !self.running.load(Ordering::Acquire) || !self.orphaned() {
            return false;
        }
        tracing::warn!(
            registered_secs = self.registered.elapsed().as_secs(),
            "released a native chat registration nothing stood behind"
        );
        self.retire();
        true
    }
    pub(crate) fn quota_exhausted(&self) -> bool {
        self.quota_exhausted.load(Ordering::Acquire)
            && (!self.running() || !self.busy.load(Ordering::Acquire))
    }
    pub(crate) fn last_turn_ended(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        *self.last_turn_ended.lock().unwrap()
    }
    /// When its client last said anything.
    pub(crate) fn heard_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        chrono::DateTime::from_timestamp_millis(self.heard.load(Ordering::Acquire))
            .filter(|at| at.timestamp_millis() > 0)
    }
    /// When the turn now running began, if one is.
    pub(crate) fn turn_started_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        if !self.running() || !self.busy.load(Ordering::Acquire) {
            return None;
        }
        self.worker.lock().expect("worker turn").started()
    }
    /// Since when it has had nothing to do: the end of its last turn, or its
    /// start when it has not had one. None while it is not idle.
    pub(crate) fn idle_since(
        &self,
        turn_ended: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        if !self.running() || !self.idle() {
            return None;
        }
        Some(turn_ended.unwrap_or_else(|| {
            chrono::Utc::now()
                - chrono::Duration::from_std(self.registered.elapsed()).unwrap_or_default()
        }))
    }
    pub(crate) fn idle(&self) -> bool {
        self.ready.load(Ordering::Acquire)
            && !self.busy.load(Ordering::Acquire)
            && self.approvals.lock().expect("approvals").is_empty()
    }
    /// What the client is doing, for an agent following a session it started.
    pub(crate) fn activity(&self) -> &'static str {
        if !self.running() {
            "stopped"
        } else if !self.approvals.lock().expect("approvals").is_empty() {
            "waiting_for_approval"
        } else if !self.ready.load(Ordering::Acquire) {
            "starting"
        } else if self.busy.load(Ordering::Acquire) {
            "working"
        } else {
            "idle"
        }
    }
    async fn ready(&self) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(15),async {
            loop {
                // Registered before the flags are read: a waiter that arrives
                // after `notify_waiters` on the change it is waiting for would
                // wait out the whole timeout for a client that is already up.
                let changed=self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if !self.running(){return Err(ApiError::conflict("Native chat could not initialize; check the client installation and configuration"));}
                if self.ready.load(Ordering::Acquire){return Ok(());}changed.await;}
        }).await.map_err(|_|ApiError::conflict("Native chat initialization timed out"))?
    }
    pub(crate) async fn send(&self, value: Value) -> Result<()> {
        if !self.running() {
            return Err(ApiError::conflict(
                "Native chat is disconnected; reconnect before sending",
            ));
        }
        self.commands.try_send(value).map_err(|_|ApiError::conflict("Native chat command queue is unavailable; inspect the current state before retrying"))
    }
    async fn stop(&self) {
        // As in `ready`: registered first, so an end that lands between the
        // check and the wait is not waited out for the whole allowance.
        let done = self.done.notified();
        tokio::pin!(done);
        done.as_mut().enable();
        if self.finished.load(Ordering::Acquire) {
            return;
        }
        self.stop.notify_one();
        let _ = tokio::time::timeout(STOP_WAIT, done).await;
    }
}
impl ChatManager {
    /// The native-chat count against `limit`, after releasing every
    /// registration nothing stands behind any more. The limit check and the
    /// panel both read it here (through [`chat_load`] and [`admit_chat`]), so
    /// the number a refusal names is the number the panel shows.
    pub fn load(&self, limit: usize) -> ChatLoad {
        let mut released = 0;
        let mut activity: BTreeMap<&'static str, usize> = BTreeMap::new();
        let sessions = self.sessions.lock().expect("chat sessions");
        for runtime in sessions.values() {
            if runtime.reclaim() {
                released += 1;
                continue;
            }
            if !runtime.running() {
                continue;
            }
            let what = runtime.activity();
            if what != "stopped" {
                *activity.entry(what).or_insert(0) += 1;
            }
        }
        ChatLoad {
            running: activity.values().sum(),
            limit,
            activity,
            released,
            refused_secs_ago: self
                .refused
                .lock()
                .expect("chat refusals")
                .map(|at| at.elapsed().as_secs()),
        }
    }
    /// Whether one more native chat may start under `limit`: the count it was
    /// let through at, or the count that refused it. A refusal is remembered
    /// for the panel until a later start gets its place.
    pub fn admit(&self, limit: usize) -> std::result::Result<ChatLoad, ChatLoad> {
        let mut load = self.load(limit);
        let mut refused = self.refused.lock().expect("chat refusals");
        if load.running >= load.limit {
            *refused = Some(Instant::now());
            load.refused_secs_ago = Some(0);
            return Err(load);
        }
        *refused = None;
        load.refused_secs_ago = None;
        Ok(load)
    }
    /// Process ids of the conversations still running, for resource reporting.
    pub fn process_ids(&self) -> Vec<(SessionId, u32)> {
        self.sessions
            .lock()
            .expect("chat sessions")
            .iter()
            .filter(|(_, runtime)| runtime.running())
            .filter_map(|(id, runtime)| runtime.pid.lock().expect("chat pid").map(|pid| (*id, pid)))
            .collect()
    }
    /// A snapshot of registered runtimes.
    pub(crate) fn sessions(&self) -> Vec<(SessionId, Arc<ChatRuntime>)> {
        self.sessions
            .lock()
            .expect("chat sessions")
            .iter()
            .map(|(id, runtime)| (*id, Arc::clone(runtime)))
            .collect()
    }
    pub fn get(&self, id: SessionId) -> Option<Arc<ChatRuntime>> {
        self.sessions
            .lock()
            .expect("chat sessions")
            .get(&id)
            .cloned()
    }
    fn chosen_permission(&self, id: SessionId) -> Option<String> {
        self.permissions
            .lock()
            .expect("chat permissions")
            .get(&id)
            .cloned()
    }
    fn choose_permission(&self, id: SessionId, mode: &str) {
        self.permissions
            .lock()
            .expect("chat permissions")
            .insert(id, mode.to_owned());
    }
    fn channel(&self, id: SessionId) -> broadcast::Sender<Value> {
        self.channels
            .lock()
            .expect("chat channels")
            .entry(id)
            .or_insert_with(|| broadcast::channel(256).0)
            .clone()
    }
    /// Release what is kept per session once it is deleted: its channel holds
    /// up to 256 of its last events for as long as it is in the map, and its
    /// stopped registration would otherwise stay for every pass over the
    /// registry to step through. One still running stays, so its process is
    /// never left without the entry that counts and stops it.
    pub(crate) fn forget(&self, id: SessionId) {
        {
            let mut sessions = self.sessions.lock().expect("chat sessions");
            if sessions.get(&id).is_some_and(|runtime| !runtime.running()) {
                sessions.remove(&id);
            }
        }
        self.channels.lock().expect("chat channels").remove(&id);
        self.permissions
            .lock()
            .expect("chat permissions")
            .remove(&id);
        self.switches.lock().expect("switches").remove(&id);
        self.restarts.lock().expect("restarts").remove(&id);
    }
    #[cfg(test)]
    pub(crate) fn holds(&self, id: SessionId) -> bool {
        self.channels
            .lock()
            .expect("chat channels")
            .contains_key(&id)
    }
    #[cfg(test)]
    pub(crate) fn registered(&self, id: SessionId) -> bool {
        self.sessions
            .lock()
            .expect("chat sessions")
            .contains_key(&id)
    }
    fn publish(&self, id: SessionId, event: Value) {
        let _ = self.channel(id).send(event);
    }
    pub(crate) fn session_renamed(&self, id: SessionId) {
        self.publish(id, json!({ "type": "session_renamed" }));
    }
    pub async fn stop(&self, id: SessionId) -> Result<()> {
        if let Some(runtime) = self.get(id) {
            runtime.stop().await;
            // Nothing left to wait for: a supervisor that ended without saying
            // so, or a client that is no longer a process. Released here, so a
            // stop that cannot be confirmed does not hold a place for ever.
            if !runtime.finished.load(Ordering::Acquire) && !runtime.reclaim() {
                return Err(ApiError::conflict("Native chat is still shutting down"));
            }
        }
        Ok(())
    }
    pub async fn shutdown(&self) {
        let active: Vec<_> = self
            .sessions
            .lock()
            .expect("chat sessions")
            .values()
            .cloned()
            .collect();
        futures_util::future::join_all(active.iter().map(|r| r.stop())).await;
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(history::routes())
        .merge(commands::routes())
        .merge(socket::routes())
        .merge(restart::routes())
        .merge(handoff::routes())
        .merge(brain_switch::routes())
}

#[cfg(test)]
impl ChatManager {
    pub(crate) async fn shutdown_and_join(&self) {
        self.shutdown().await;
        let supervisors: Vec<_> = self
            .sessions
            .lock()
            .expect("chat sessions")
            .values()
            .filter_map(|runtime| runtime.supervisor.lock().expect("chat supervisor").take())
            .collect();
        // Stop can return before the supervisor persists the final session status.
        tokio::time::timeout(STOP_WAIT, async {
            for supervisor in supervisors {
                supervisor.await.expect("fixture chat supervisor");
            }
        })
        .await
        .expect("fixture chat supervisors did not exit");
    }
}

#[cfg(test)]
impl ChatRuntime {
    /// A running client with nothing behind it.
    pub(crate) fn for_test() -> Self {
        let (commands, _) = mpsc::channel(1);
        ChatRuntime {
            speed: Default::default(),
            depth: Mutex::default(),
            commands,
            stop: Notify::new(),
            changed: Notify::new(),
            done: Notify::new(),
            running: AtomicBool::new(true),
            finished: AtomicBool::new(false),
            ready: AtomicBool::new(true),
            busy: AtomicBool::new(false),
            last_turn_ended: Mutex::default(),
            heard: AtomicI64::new(0),
            quota_exhausted: AtomicBool::new(false),
            endpoint: None,
            turn_health: Mutex::default(),
            approvals: Mutex::default(),
            pid: Mutex::new(None),
            worker: Mutex::default(),
            supervisor: Mutex::default(),
            registered: Instant::now(),
            launch_window: Mutex::default(),
        }
    }
    pub(crate) fn for_endpoint_test(
        state: &crate::AppState,
        profile: &tendly_domain::EndpointProfile,
    ) -> Self {
        Self {
            endpoint: Some((
                crate::endpoint_health::Key::new(state, profile),
                crate::providers::resolve_model(profile),
            )),
            ..Self::for_test()
        }
    }
    /// A registration with a process and no supervisor, for the tests that
    /// stand in for one.
    pub(crate) fn pid_for_test(&self, pid: Option<u32>) {
        *self.pid.lock().expect("chat pid") = pid;
    }
    /// A running client whose stand-in supervisor ends when it is told to
    /// stop, as a real one does.
    pub(crate) fn stoppable_for_test() -> Arc<Self> {
        let runtime = Arc::new(Self::for_test());
        let watched = runtime.clone();
        runtime.supervised_by(tokio::spawn(async move {
            watched.stop.notified().await;
            watched.retire();
        }));
        runtime
    }
    /// A turn that ended at `at`, for the tests that need an idle age.
    pub(crate) fn turn_ended_for_test(&self, at: chrono::DateTime<chrono::Utc>) {
        *self.last_turn_ended.lock().unwrap() = Some(at);
    }
    pub(crate) fn busy_for_test(&self, busy: bool) {
        self.busy.store(busy, Ordering::Release);
    }
    pub(crate) fn approval_for_test(&self, pending: bool) {
        let mut approvals = self.approvals.lock().unwrap();
        if pending {
            approvals.insert("fixture".into(), json!({"id":"fixture"}));
        } else {
            approvals.remove("fixture");
        }
    }
    pub(crate) fn finished_for_test(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
}

#[cfg(test)]
impl ChatManager {
    pub(crate) fn register_for_test(&self, id: SessionId, runtime: Arc<ChatRuntime>) {
        self.sessions
            .lock()
            .expect("chat sessions")
            .insert(id, runtime);
    }
}
