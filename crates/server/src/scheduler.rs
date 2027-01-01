//! Runs the super agent's ledger (docs/super-agent.md): starts a worker for
//! each queued ticket once what it depends on is delivered and a slot is
//! free, moves a ticket to review when its worker reports it ready, and
//! hands the brain its workers' reports in batches, when it is idle.
//!
//! Slots limit the workers and reviewers working at once (crate::slots), not
//! tickets: a requirement may have any number, and the rest wait their turn.
//! Reviews and repairs come before new tickets. Sessions the person starts
//! are not counted, so handed-out work never stands in their way.

use crate::endpoint_routing::{self, Pool, Start, Waiting};
use crate::orchestrator::CHANGES;
use crate::slots::{Holder, Work};
use crate::{ApiError, AppState, db};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tendly_domain::{
    AcceptanceCheck, AgentRole, Deliverable, ReportState, Requirement, SessionId, Ticket, TicketId,
    TicketStage,
};

/// How often the scheduler looks again without being woken.
const PERIOD: Duration = Duration::from_secs(5);
/// The first retry of a start that failed, doubled each time up to the last.
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(60);
const MESSAGE_LIMIT: usize = 30_000;
/// Default timeout for command acceptance checks (15 minutes).
pub const DEFAULT_CHECK_TIMEOUT_SECS: u64 = 900;
const MAX_CHECK_TIMEOUT_SECS: u64 = 7_200;
const MAX_BRAIN_WINDOW_MS: u64 = 60_000;
use tendly_domain::{Ref, RefKind};
use tendly_persistence::APPROVAL_DETAIL_PREFIX;

fn default_brain_window_ms() -> u64 {
    5_000
}

fn default_check_timeout_secs() -> u64 {
    DEFAULT_CHECK_TIMEOUT_SECS
}

fn default_reserve() -> u8 {
    20
}

fn default_idle_stop_minutes() -> u64 {
    crate::idle_stop::DEFAULT_MINUTES
}

fn default_native_chat_limit() -> usize {
    crate::conversations::CHAT_LIMIT
}

pub const DEFAULT_REVIEW_MAX_TOOL_CALLS: usize = 30;
pub const MAX_REVIEW_MAX_TOOL_CALLS: usize = 500;
pub const DEFAULT_REVIEW_MAX_DURATION_SECS: u64 = 300;
pub const MAX_REVIEW_MAX_DURATION_SECS: u64 = 3_600;

fn default_review_max_tool_calls() -> usize {
    DEFAULT_REVIEW_MAX_TOOL_CALLS
}

fn default_review_max_duration_secs() -> u64 {
    DEFAULT_REVIEW_MAX_DURATION_SECS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Workers and reviewers working at once, across every requirement
    /// (crate::slots).
    pub slots: usize,
    /// At most this many of them for one requirement; none means `slots`.
    #[serde(default)]
    pub per_requirement: Option<usize>,
    /// Endpoint profiles that allow fewer at once than `slots`.
    #[serde(default)]
    pub per_endpoint: HashMap<uuid::Uuid, usize>,
    /// Optional worker cap for each native sign-in, shared by its profiles.
    #[serde(default)]
    pub account_soft_limit: Option<usize>,
    #[serde(default = "default_reserve")]
    pub quota_reserve_percent: u8,
    /// Start nothing new. Running workers go on, and their reports still
    /// reach the brain; tickets stay queued until dispatch resumes.
    #[serde(default)]
    pub paused: bool,
    /// Timeout in seconds for running a command acceptance check (default 900).
    #[serde(default = "default_check_timeout_secs")]
    pub check_timeout_secs: u64,
    /// Collect routine wake events for this long before messaging an idle brain.
    #[serde(default = "default_brain_window_ms")]
    pub brain_window_ms: u64,
    /// The most native chat processes that may run at once on this host
    /// (default 32): every client Tendly supervises counts, the person's own
    /// sessions as well as workers. It protects the host's memory and CPU, so
    /// it can be moved but not switched off.
    #[serde(default = "default_native_chat_limit")]
    pub native_chat_limit: usize,
    /// Minutes a worker of a delivered or cancelled ticket, or a reviewer or
    /// verifier with nothing left to review, may sit idle before Tendly stops
    /// it (default 15; 0 turns that off, along with making room at the
    /// native-chat limit). See crate::idle_stop.
    #[serde(default = "default_idle_stop_minutes")]
    pub idle_stop_minutes: u64,
    /// Maximum tool calls a reviewer may make per review round (default 30).
    #[serde(default = "default_review_max_tool_calls")]
    pub review_max_tool_calls: usize,
    /// Maximum wall-clock seconds a review round may take before timing out (default 300).
    #[serde(default = "default_review_max_duration_secs")]
    pub review_max_duration_secs: u64,
}

/// Fields earlier versions kept in `orchestrator.json` and no longer do. A
/// file that still carries them loads with them left out, rather than failing
/// and falling back to every default.
const RETIRED_FIELDS: [&str; 6] = [
    "disk_min_free_gib",
    "endpoint_reserve_percent",
    "endpoint_reserve_amount",
    "watchdog_auto_recovery",
    "watchdog_warning_secs",
    "watchdog_recovery_secs",
];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            slots: 4,
            per_requirement: None,
            per_endpoint: HashMap::new(),
            account_soft_limit: None,
            quota_reserve_percent: default_reserve(),
            paused: false,
            check_timeout_secs: DEFAULT_CHECK_TIMEOUT_SECS,
            brain_window_ms: default_brain_window_ms(),
            native_chat_limit: default_native_chat_limit(),
            idle_stop_minutes: default_idle_stop_minutes(),
            review_max_tool_calls: default_review_max_tool_calls(),
            review_max_duration_secs: default_review_max_duration_secs(),
        }
    }
}

const SLOTS_LIMIT: usize = 32;

fn settings_path(state: &AppState) -> std::path::PathBuf {
    state.state_dir.join("orchestrator.json")
}

/// The settings as last read, per file, with the file's modification time:
/// the scheduler asks for them in every pass and for every ticket, and a
/// `stat` is all that takes while the file is unchanged.
type Cached = ((std::time::SystemTime, u64), Settings);
static CACHE: Mutex<Option<HashMap<std::path::PathBuf, Cached>>> = Mutex::new(None);

pub fn settings(state: &AppState) -> Settings {
    let path = settings_path(state);
    let stamp = std::fs::metadata(&path)
        .and_then(|meta| Ok((meta.modified()?, meta.len())))
        .ok();
    let mut cache = CACHE.lock().expect("settings cache");
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(stamp) = stamp
        && let Some((at, settings)) = cache.get(&path)
        && *at == stamp
    {
        return settings.clone();
    }
    let settings = read_settings(&path);
    match stamp {
        Some(stamp) => {
            cache.insert(path, (stamp, settings.clone()));
        }
        None => {
            cache.remove(&path);
        }
    }
    settings
}

fn read_settings(path: &std::path::Path) -> Settings {
    let mut settings: Settings = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|mut value| {
            if let Some(object) = value.as_object_mut() {
                // This field used to be retired. Keep valid numeric limits from
                // older files without letting a malformed one reset all settings.
                if let Some(limit) = object.get("account_soft_limit")
                    && !matches!(limit.as_u64(), Some(n) if (1..=SLOTS_LIMIT as u64).contains(&n))
                {
                    object.remove("account_soft_limit");
                }
                for field in RETIRED_FIELDS {
                    object.remove(field);
                }
            }
            serde_json::from_value(value).ok()
        })
        .unwrap_or_default();
    // A file edited by hand cannot take the protection away, or past what a
    // host carries: the limit that is applied is always within its range.
    settings.native_chat_limit = settings.native_chat_limit.clamp(
        crate::conversations::MIN_CHAT_LIMIT,
        crate::conversations::MAX_CHAT_LIMIT,
    );
    settings
}

/// The most native chat processes that may run at once, as the person set it.
pub fn native_chat_limit(state: &AppState) -> usize {
    settings(state).native_chat_limit
}

/// Why a session did not start on its own: the person paused dispatch.
pub const PAUSED_START: &str =
    "Dispatch is paused by the person: Tendly starts no session on its own until they resume it";

/// Whether the person paused dispatch. While paused, nothing Tendly would
/// start on its own starts: queued tickets, workers resumed after a restart,
/// queued agent messages to stopped sessions, reviewers and verifiers, and a
/// stopped super agent opened in a page. What already runs goes on, and the
/// person's own explicit starts still work. Resuming dispatch lets the next
/// scheduler pass handle all of it as usual.
pub fn dispatch_paused(state: &AppState) -> bool {
    settings(state).paused
}

/// Sessions whose start a pause held, so the reason is logged once per pause
/// rather than on every pass.
static HELD_STARTS: Mutex<Option<std::collections::HashSet<SessionId>>> = Mutex::new(None);

/// Record that `id` was not started because dispatch is paused, and why.
pub fn held_start(id: SessionId, what: &str) {
    let first = HELD_STARTS
        .lock()
        .expect("held starts")
        .get_or_insert_with(Default::default)
        .insert(id);
    if first {
        tracing::info!(session = %id, "{what} not started: {PAUSED_START}");
    }
}

fn forget_held_starts() {
    HELD_STARTS.lock().expect("held starts").take();
}

pub fn check_timeout(state: &AppState) -> Duration {
    Duration::from_secs(
        settings(state)
            .check_timeout_secs
            .clamp(1, MAX_CHECK_TIMEOUT_SECS),
    )
}

pub async fn configured_settings(state: &AppState) -> Result<Settings, ApiError> {
    let mut current = settings(state);
    if !current.per_endpoint.is_empty() {
        let profiles = db(state, |store| store.list_endpoint_profiles()).await?;
        current
            .per_endpoint
            .retain(|id, _| profiles.iter().any(|profile| profile.id == *id));
    }
    Ok(current)
}

pub async fn save_settings(state: &AppState, settings: &Settings) -> Result<(), ApiError> {
    let limits = [
        Some(settings.slots),
        settings.per_requirement,
        settings.account_soft_limit,
    ]
    .into_iter()
    .flatten()
    .chain(settings.per_endpoint.values().copied());
    for limit in limits {
        if !(1..=SLOTS_LIMIT).contains(&limit) {
            return Err(ApiError::bad(format!(
                "A slot limit is between 1 and {SLOTS_LIMIT}"
            )));
        }
    }
    if !(1..=MAX_CHECK_TIMEOUT_SECS).contains(&settings.check_timeout_secs) {
        return Err(ApiError::bad(format!(
            "check_timeout_secs must be between 1 and {MAX_CHECK_TIMEOUT_SECS}"
        )));
    }
    if settings.brain_window_ms > MAX_BRAIN_WINDOW_MS {
        return Err(ApiError::bad(format!(
            "brain_window_ms must be between 0 and {MAX_BRAIN_WINDOW_MS}"
        )));
    }
    let chat_limits = crate::conversations::MIN_CHAT_LIMIT..=crate::conversations::MAX_CHAT_LIMIT;
    if !chat_limits.contains(&settings.native_chat_limit) {
        return Err(ApiError::bad(format!(
            "native_chat_limit must be between {} and {}",
            chat_limits.start(),
            chat_limits.end()
        )));
    }
    if settings.idle_stop_minutes > crate::idle_stop::MAX_MINUTES {
        return Err(ApiError::bad(format!(
            "idle_stop_minutes must be between 0 and {}",
            crate::idle_stop::MAX_MINUTES
        )));
    }
    if settings.quota_reserve_percent > 50 {
        return Err(ApiError::bad("Quota reserve is between 0 and 50 percent"));
    }
    if !(1..=MAX_REVIEW_MAX_TOOL_CALLS).contains(&settings.review_max_tool_calls) {
        return Err(ApiError::bad(format!(
            "review_max_tool_calls must be between 1 and {MAX_REVIEW_MAX_TOOL_CALLS}"
        )));
    }
    if !(1..=MAX_REVIEW_MAX_DURATION_SECS).contains(&settings.review_max_duration_secs) {
        return Err(ApiError::bad(format!(
            "review_max_duration_secs must be between 1 and {MAX_REVIEW_MAX_DURATION_SECS}"
        )));
    }
    if !settings.per_endpoint.is_empty() {
        let profiles = db(state, |store| store.list_endpoint_profiles()).await?;
        for &id in settings.per_endpoint.keys() {
            if !profiles.iter().any(|profile| profile.id == id) {
                return Err(ApiError::bad(format!("Unknown endpoint profile {id}")));
            }
        }
    }
    let text = serde_json::to_vec_pretty(settings).map_err(ApiError::internal)?;
    let target = settings_path(state);
    let temporary = target.with_extension(format!("json.{}", uuid::Uuid::new_v4()));
    let written = std::fs::create_dir_all(&state.state_dir)
        .and_then(|()| std::fs::write(&temporary, &text))
        .and_then(|()| std::fs::rename(&temporary, &target));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    if let Some(cache) = CACHE.lock().expect("settings cache").as_mut() {
        cache.remove(&target);
    }
    written.map_err(ApiError::internal)?;
    wake();
    Ok(())
}

/// A ticket whose worker could not be started: why, and when to try again.
struct Failed {
    attempts: u32,
    retry_at: Instant,
    error: String,
    blocked: bool,
}

static FAILED: Mutex<Option<HashMap<TicketId, Failed>>> = Mutex::new(None);
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// One pass at a time.
pub(crate) static PASS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn failed<T>(use_it: impl FnOnce(&mut HashMap<TicketId, Failed>) -> T) -> T {
    use_it(
        FAILED
            .lock()
            .expect("failed starts")
            .get_or_insert_with(HashMap::new),
    )
}

/// Queued tickets held back because their endpoint cannot run them: why.
/// Looked at again on every pass, so a key saved, an account signed in or a
/// quota reset lets the ticket start without anyone touching it.
static BLOCKED: Mutex<Option<HashMap<TicketId, String>>> = Mutex::new(None);

fn blocked_map<T>(use_it: impl FnOnce(&mut HashMap<TicketId, String>) -> T) -> T {
    use_it(
        BLOCKED
            .lock()
            .expect("blocked tickets")
            .get_or_insert_with(HashMap::new),
    )
}

/// Queued tickets that only wait for a resource (a slot, an endpoint's quota
/// to reset), and what for. Not a failure: nobody has to act, and the ticket
/// starts by itself when the resource frees. Rewritten on every pass.
static WAITING: Mutex<Option<HashMap<TicketId, Waiting>>> = Mutex::new(None);

fn waiting_map<T>(use_it: impl FnOnce(&mut HashMap<TicketId, Waiting>) -> T) -> T {
    use_it(
        WAITING
            .lock()
            .expect("waiting tickets")
            .get_or_insert_with(HashMap::new),
    )
}

/// What a queued ticket waits for, if it only waits.
pub fn waiting_for(ticket: TicketId) -> Option<Waiting> {
    waiting_map(|all| all.get(&ticket).cloned())
}

/// Hold a ticket back: as waiting for a resource, or as blocked on something
/// that needs fixing. A ticket is in at most one of the two.
fn hold(ticket: TicketId, wait: Option<Waiting>, blocked: String) {
    match wait {
        Some(wait) => {
            blocked_map(|all| all.remove(&ticket));
            waiting_map(|all| all.insert(ticket, wait));
        }
        None => {
            waiting_map(|all| all.remove(&ticket));
            blocked_map(|all| all.insert(ticket, blocked));
        }
    }
}

/// A review or a repair waits for a slot: a place in the queue, not a failure.
pub(crate) fn wait_for_slot(ticket: TicketId, wait: Waiting) {
    hold(ticket, Some(wait), String::new());
}

pub(crate) fn release(ticket: TicketId) {
    blocked_map(|all| all.remove(&ticket));
    waiting_map(|all| all.remove(&ticket));
}

/// Why a queued ticket is held instead of started, if it is. Waiting for a
/// slot is not a hold: see `waiting_for`.
pub fn blocked(ticket: TicketId) -> Option<String> {
    blocked_map(|all| all.get(&ticket).cloned()).or_else(|| base_error(ticket))
}

pub fn base_error(ticket: TicketId) -> Option<String> {
    failed(|all| {
        all.get(&ticket)
            .filter(|entry| entry.blocked)
            .map(|entry| entry.error.clone())
    })
}

/// Select a destination for a running worker, using the same policy as dispatch.
pub(crate) async fn next_worker_endpoint(
    state: &AppState,
    ticket: &Ticket,
    limits: &Settings,
    exclude: Option<uuid::Uuid>,
) -> Result<Option<tendly_domain::EndpointProfile>, ApiError> {
    let pool = Pool::load(state).await?;
    let preferred = endpoint_routing::preferred(state).await?;
    Ok(
        endpoint_routing::select(state, ticket, limits, &pool, &preferred, exclude)
            .await?
            .profile,
    )
}

/// Why a ticket's worker has not started, while it is being retried.
pub fn start_error(ticket: TicketId) -> Option<String> {
    failed(|all| {
        all.get(&ticket)
            .filter(|entry| !entry.blocked)
            .map(|entry| entry.error.clone())
    })
}

/// Try a failed start again at the next pass instead of waiting out the
/// backoff. What the person sees stays until that attempt: the error and its
/// attempt count are kept, so a second click before it ran changes nothing, a
/// failure that repeats is not announced again, and the backoff still grows.
/// A hold is not touched: every pass looks at it afresh.
pub fn retry_now(ticket: TicketId) {
    failed(|all| {
        if let Some(entry) = all.get_mut(&ticket) {
            entry.retry_at = Instant::now();
        }
    });
    crate::remote_dispatch::open_gates();
    wake();
}

/// Look again soon: something the scheduler waits on changed.
pub fn wake() {
    WAKE.notify_one();
}

pub fn spawn(state: AppState) {
    crate::scratch::clear(&state);
    tokio::spawn(async move {
        loop {
            let next = pass(&state).await;
            let _ = tokio::time::timeout(next, WAKE.notified()).await;
        }
    });
}

/// Start what can start, then tell brains what their workers reported.
pub async fn pass(state: &AppState) -> Duration {
    pass_with_delivery_clock(state, Utc::now).await
}

pub(crate) async fn pass_with_delivery_clock(
    state: &AppState,
    now: impl Fn() -> DateTime<Utc>,
) -> Duration {
    let _pass = PASS.lock().await;
    if !dispatch_paused(state) {
        forget_held_starts();
    }
    // Before queued messages: one waiting for the same turn to end reaches
    // the restarted client.
    crate::conversations::run_due_restarts(state).await;
    crate::conversations::drain_agent_queue(state).await;
    crate::remote_runs::deliver_queued(state).await;
    crate::idle_stop::sweep_due(state).await;
    if let Err(error) = crate::stall::sweep(state).await {
        tracing::warn!(
            "scheduler could not look for stopped workers: {}",
            error.message
        );
    }
    // Before anything new starts: reviews and repairs finish work that is
    // nearly done, so a free slot goes to them first.
    if let Err(error) = crate::verifier::retry_reviews(state).await {
        tracing::warn!("scheduler could not retry reviews: {}", error.message);
    }
    if let Err(error) = rebalance(state).await {
        tracing::warn!("scheduler could not rebalance workers: {}", error.message);
    }
    if let Err(error) = crate::quota_reserve::notify_running(state).await {
        tracing::warn!(
            "scheduler could not check running workers' reserves: {}",
            error.message
        );
    }
    if let Err(error) = crate::remote_dispatch::notice(state).await {
        tracing::warn!(
            "scheduler could not look for finished runs elsewhere: {}",
            error.message
        );
    }
    if let Err(error) = start_ready(state).await {
        tracing::warn!("scheduler could not start tickets: {}", error.message);
    }
    match deliver(state, now).await {
        Ok(next) => next,
        Err(error) => {
            tracing::warn!("scheduler could not deliver reports: {}", error.message);
            PERIOD
        }
    }
}

/// Derive this from the pairing list even before the first scheduler pass
/// after a restart, or while dispatch is paused.
fn pairing_problem(state: &AppState, ticket: &Ticket) -> Option<String> {
    let machine = ticket.machine?;
    if ticket.stage != TicketStage::Queued || state.peers.get(machine).is_some() {
        return None;
    }
    if state.peers.unread() {
        return Some(
            "The list of paired machines could not be read. Restore it to dispatch this ticket."
                .into(),
        );
    }
    Some("The original machine is no longer paired. Tendly cannot verify a replacement. Check tendly_machines and update the ticket's machine and endpoint_id.".into())
}

pub(crate) fn ticket_blocked(state: &AppState, ticket: &Ticket) -> Option<String> {
    pairing_problem(state, ticket).or_else(|| blocked(ticket.id))
}

/// Hold a ticket back until someone acts. True when that is news.
pub(crate) fn hold_back(ticket: TicketId, why: String) -> bool {
    let news = blocked_map(|all| all.get(&ticket) != Some(&why));
    hold(ticket, None, why);
    news
}

/// A ticket's worker is running: nothing holds it, and nothing failed.
pub(crate) fn started(ticket: TicketId) {
    failed(|all| all.remove(&ticket));
    release(ticket);
}

/// Whether a ticket that could not be started waits out its next try.
fn backing_off(ticket: TicketId) -> bool {
    failed(|all| {
        all.get(&ticket)
            .is_some_and(|failed| failed.retry_at > Instant::now())
    })
}

async fn start_ready(state: &AppState) -> Result<(), ApiError> {
    let limits = settings(state);
    if limits.paused {
        return Ok(());
    }
    let requirements = db(state, |store| store.active_requirements()).await?;
    let preferred = endpoint_routing::preferred(state).await?;
    let mut line = Line::default();
    // What is running changes in this pass only when it starts a ticket: the
    // pool is read once and again after each start, not once per queued
    // ticket, which with every slot busy is every ticket on every tick.
    let mut loaded: Option<Pool> = None;
    for requirement in requirements {
        let id = requirement.id;
        let tickets = db(state, move |store| store.tickets_of(id)).await?;
        for ticket in tickets
            .iter()
            .filter(|ticket| ticket.stage == TicketStage::Queued)
        {
            if settings(state).paused {
                return Ok(());
            }
            if let Some(machine) = ticket.machine {
                if let Some(why) = pairing_problem(state, ticket) {
                    if !crate::remote_dispatch::repair_pairing(state, ticket, machine).await? {
                        failed(|all| all.remove(&ticket.id));
                        crate::remote_dispatch::hold_machine(state, &requirement, ticket, why);
                    }
                    continue;
                }
                if let Some(why) = crate::orchestrator::machine_refusal(ticket) {
                    failed(|all| all.remove(&ticket.id));
                    hold(ticket.id, None, why);
                    continue;
                }
                let dependencies = ticket.depends_on.clone();
                if backing_off(ticket.id)
                    || !db(state, move |store| {
                        store.dependencies_delivered(&dependencies)
                    })
                    .await?
                {
                    continue;
                }
                if loaded.is_none() {
                    loaded = Some(Pool::load(state).await?);
                }
                let pool = loaded.as_ref().expect("pool loaded");
                match pool.room_elsewhere(&limits, id) {
                    Ok(()) => {
                        crate::remote_dispatch::place(state, &requirement, ticket, machine);
                    }
                    Err(wait) => line.wait(ticket.id, *wait),
                }
                continue;
            }
            if loaded.is_none() {
                loaded = Some(Pool::load(state).await?);
            }
            let pool = loaded.as_ref().expect("pool loaded");
            if let Err(wait) = pool.room(&limits, id, Start::New) {
                line.wait(ticket.id, *wait);
                continue;
            }
            if backing_off(ticket.id) {
                continue;
            }
            let selected =
                endpoint_routing::select(state, ticket, &limits, pool, &preferred, None).await?;
            if let Some(profile) = selected.profile {
                // A review may have taken the slot while the endpoint was chosen.
                let admission = state.slots.admission().await;
                let pool = loaded.insert(Pool::load(state).await?);
                if let Err(wait) = pool.room(&limits, id, Start::New) {
                    line.wait(ticket.id, *wait);
                    continue;
                }
                if let Err(wait) = pool.capacity(&profile, &limits, Some(ticket.id), Start::New) {
                    line.wait(ticket.id, wait.on(&profile.name));
                    continue;
                }
                release(ticket.id);
                if start(
                    state,
                    &requirement,
                    ticket,
                    &profile,
                    selected.reason,
                    admission,
                )
                .await?
                {
                    loaded = None;
                }
            } else if let Some(wait) = selected.waiting {
                line.wait(ticket.id, wait);
            } else {
                hold(ticket.id, None, selected.reason);
            }
        }
    }
    Ok(())
}

/// The tickets waiting in one pass, in the order the scheduler looked at them.
#[derive(Default)]
struct Line(usize);

impl Line {
    fn wait(&mut self, ticket: TicketId, mut wait: Waiting) {
        self.0 += 1;
        wait.position = Some(self.0);
        hold(ticket, Some(wait), String::new());
    }
}

pub(crate) const AUTO_SWITCH_LIMIT: usize = 3;

async fn rebalance(state: &AppState) -> Result<(), ApiError> {
    let limits = settings(state);
    if limits.paused {
        return Ok(());
    }
    let running = db(state, |store| store.tickets_in_stage(TicketStage::Running)).await?;
    // Restore stopped work before proactively moving a worker that can still run.
    for ticket in running
        .iter()
        .filter(|ticket| ticket.stall.is_some())
        .chain(running.iter().filter(|ticket| ticket.stall.is_none()))
    {
        if dispatch_paused(state) {
            break;
        }
        // What endpoint it runs on is the other machine's to say.
        if ticket.machine.is_some() {
            continue;
        }
        let Some(session) = ticket.session_id else {
            continue;
        };
        let automatic = ticket
            .restarts
            .iter()
            .filter(|restart| restart.by == "automatic")
            .count();
        let pending = ticket.stall.as_ref().filter(|stall| stall.pending_failover);
        if ticket.stall.is_some() && pending.is_none() {
            continue;
        }
        if automatic >= AUTO_SWITCH_LIMIT {
            if pending.is_some() {
                crate::stall::publish_blocked(
                    state,
                    ticket,
                    "Automatic endpoint switch limit reached.",
                )
                .await?;
            }
            continue;
        }
        let activity = crate::agent_sessions::activity(state, session);
        if pending.is_some() && !matches!(activity, "idle" | "stopped") {
            continue;
        }
        let reason = if let Some(stall) = pending {
            stall.reason.clone()
        } else {
            if activity != "idle"
                || ticket.deliverable != Deliverable::Code
                || matches!(
                    ticket.routing.work_phase,
                    Some(tendly_domain::WorkPhase::Verification | tendly_domain::WorkPhase::WrapUp)
                )
            {
                continue;
            }
            // Do not move an idle worker away while it waits for an answer to
            // a question or a decision on a blocked report; moving sessions
            // would orphan the question and misroute the person's reply.
            if crate::stall::waiting_on_report(state, session).await? {
                continue;
            }
            let Some(warning) = crate::quota_reserve::for_ticket(state, ticket, &limits, true)
                .await?
                .and_then(|reserve| reserve.warning().map(str::to_owned))
            else {
                continue;
            };
            warning
        };
        // A held-up ticket has no slot: it takes one for the switch.
        let mut reservation = None;
        let profile = if pending.is_some() {
            let _admission = state.slots.admission().await;
            let pool = Pool::load(state).await?;
            if pool
                .room(&limits, ticket.requirement_id, Start::New)
                .is_err()
            {
                let wait = Waiting::new(
                    "switch_slot",
                    "Waiting for a worker slot to switch endpoints".into(),
                );
                hold(ticket.id, Some(wait), String::new());
                continue;
            }
            let preferred = endpoint_routing::preferred(state).await?;
            // A worker that only stopped making progress may start again on
            // its own endpoint the first time; after that, and after an
            // endpoint failure, it moves elsewhere.
            let first_no_progress = pending.is_some_and(|stall| {
                stall.kind == tendly_domain::StallKind::NoProgress
                    && ticket.stall_recoveries.len() < 2
            });
            let exclude = ticket.endpoint_id.filter(|_| !first_no_progress);
            let selected =
                endpoint_routing::select(state, ticket, &limits, &pool, &preferred, exclude)
                    .await?;
            if selected.profile.is_none() {
                if selected.has_alternatives {
                    hold(ticket.id, selected.waiting, selected.reason);
                } else {
                    crate::stall::publish_blocked(state, ticket, &selected.reason).await?;
                }
            }
            reservation = selected.profile.as_ref().map(|profile| {
                state
                    .slots
                    .reserve(Holder::new(ticket, Work::Worker, Some(profile.id)))
            });
            selected.profile
        } else {
            next_worker_endpoint(state, ticket, &limits, ticket.endpoint_id).await?
        };
        let Some(profile) = profile else {
            continue;
        };
        if activity == "stopped"
            && let Err(load) = crate::conversations::admit_chat(state)
        {
            let wait = Waiting::slots(
                "native_chat_slots",
                format!(
                    "Native chat slots are full ({}/{})",
                    load.running, load.limit
                ),
                load.running,
                load.limit,
            );
            hold(ticket.id, Some(wait), String::new());
            continue;
        }
        if let Err(error) =
            crate::orchestrator::automatic_restart(state, ticket, &profile, reason).await
        {
            let current = crate::orchestrator::ticket_record(state, ticket.id).await?;
            if let Some(session) = current
                .session_id
                .filter(|id| Some(*id) != ticket.session_id)
            {
                let diagnosis = crate::stall::diagnose("failed", &[error.message], None)
                    .expect("failed launch diagnosis");
                crate::stall::stalled(state, session, diagnosis).await?;
            } else if pending.is_some() {
                hold(ticket.id, None, error.message);
            }
            continue;
        }
        release(ticket.id);
        drop(reservation);
    }
    Ok(())
}

/// The hold on the ticket's selected endpoint, if any.
pub fn endpoint_held(ticket: &Ticket) -> Option<crate::stall::Hold> {
    crate::stall::held(ticket.endpoint_id?)
}

/// Start one ticket's worker. True when it claimed the ticket and tried to
/// launch it, started or not: what is running or which endpoint is healthy
/// may have changed. False when it left the ticket as it was (no longer
/// queued, dispatch paused, or a dependency not yet delivered). `admission`
/// is let go once the claim is saved: from then on the ticket itself counts.
async fn start(
    state: &AppState,
    requirement: &Requirement,
    before: &Ticket,
    profile: &tendly_domain::EndpointProfile,
    switch_reason: String,
    admission: tokio::sync::MutexGuard<'_, ()>,
) -> Result<bool, ApiError> {
    let id = before.id;
    let dependencies = before.depends_on.clone();
    if !db(state, move |store| {
        store.dependencies_delivered(&dependencies)
    })
    .await?
    {
        return Ok(false);
    }
    // Claimed under the ledger's lock, so a cancel or an edit in between
    // either comes first or sees it running.
    let ticket = {
        let _change = CHANGES.lock().await;
        let Some(mut ticket) = db(state, move |store| store.ticket(id)).await? else {
            return Ok(false);
        };
        if ticket != *before || dispatch_paused(state) {
            return Ok(false);
        }
        if !ticket.depends_on.is_empty() {
            let dependencies = ticket.depends_on.clone();
            let ready = db(state, move |store| {
                store.dependencies_delivered(&dependencies)
            })
            .await?;
            if !ready {
                return Ok(false);
            }
        }
        if ticket.endpoint_id != Some(profile.id) {
            ticket.routing.dispatch_switch = Some(tendly_domain::EndpointSwitch {
                endpoint_id: profile.id,
                reason: if switch_reason.is_empty() {
                    "The preferred endpoint is unavailable".into()
                } else {
                    switch_reason
                },
                at: Utc::now(),
            });
            ticket.provider = profile.provider;
            ticket.endpoint_id = Some(profile.id);
            ticket.model = None;
            ticket.effort = None;
            ticket.codex_fast = false;
        }
        ticket.stage = TicketStage::Running;
        ticket.updated_at = Utc::now();
        let claimed = ticket.clone();
        db(state, move |store| store.update_ticket(&claimed)).await?;
        ticket
    };
    drop(admission);
    let (started, blocked) = if ticket.session_id.is_some() {
        (
            crate::orchestrator::resume_restart(state, &ticket).await,
            false,
        )
    } else {
        match crate::ticket_git::prepare(state, &ticket).await {
            Ok(git) => (launch(state, requirement, &ticket, git).await, false),
            Err(error) => (Err(error), true),
        }
    };
    match started {
        Ok(session) => {
            failed(|all| all.remove(&id));
            tracing::info!(ticket = %id, session = %session, "started a worker");
            Ok(true)
        }
        Err(error) => {
            let endpoint_failure = if !blocked
                && let Some((kind, resets)) = crate::failure::classify(&error.message)
            {
                crate::stall::hold_failure(state, profile.id, kind, resets, &profile.name).await;
                true
            } else {
                false
            };
            // Its session was stopped (`agent_sessions::start_in`). Should it be
            // shutting down still, another worker would be a second one: the
            // ticket keeps this one and is held up instead.
            let current = db(state, move |store| store.ticket(id)).await?;
            if let Some(session) = current
                .filter(|current| current.stage == TicketStage::Running)
                .and_then(|current| current.session_id)
                .filter(|session| crate::agent::live(state, *session))
            {
                let diagnosis = crate::stall::diagnose("failed", &[error.message], None)
                    .expect("failed launch diagnosis");
                crate::stall::stalled(state, session, diagnosis).await?;
                return Ok(true);
            }
            {
                let _change = CHANGES.lock().await;
                if let Some(mut current) = db(state, move |store| store.ticket(id)).await?
                    && current.stage == TicketStage::Running
                {
                    current.stage = TicketStage::Queued;
                    current.session_id = ticket.session_id;
                    current.provider = before.provider;
                    current.endpoint_id = before.endpoint_id;
                    current.model = before.model.clone();
                    current.effort = before.effort.clone();
                    current.routing.dispatch_switch = before.routing.dispatch_switch.clone();
                    current.updated_at = Utc::now();
                    db(state, move |store| store.update_ticket(&current)).await?;
                }
            }
            if endpoint_failure {
                retry_now(id);
                return Ok(true);
            }
            start_failed(state, requirement, &ticket, &error.message, blocked);
            Ok(true)
        }
    }
}

/// Record that a ticket's worker could not be started, to be tried again after
/// a pause that grows. The super agent hears of each new reason once.
/// `blocked` when its base could not be prepared.
pub(crate) fn start_failed(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    why: &str,
    blocked: bool,
) {
    let id = ticket.id;
    let changed = failed(|all| {
        let previous = all.get(&id);
        let changed = previous.is_none_or(|failed| failed.error != why);
        let attempts = previous.map_or(0, |failed| failed.attempts) + 1;
        let delay = FIRST_RETRY
            .saturating_mul(2u32.saturating_pow(attempts - 1))
            .min(LAST_RETRY);
        all.insert(
            id,
            Failed {
                attempts,
                retry_at: Instant::now() + delay,
                error: why.to_owned(),
                blocked,
            },
        );
        changed
    });
    if changed {
        notify_brain(
            state,
            requirement.brain_session_id,
            Ref::uuid(RefKind::Ticket, id),
            format!(
                "\n- {} {} (ticket {id}): worker launch failed: {why}",
                ticket.key, ticket.title
            ),
        );
    }
    tracing::warn!(ticket = %id, "could not start a worker: {why}");
}

async fn launch(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    ticket_git: Option<crate::checkouts::TicketCheckout>,
) -> Result<SessionId, ApiError> {
    let brain = crate::session_record(state, requirement.brain_session_id).await?;
    let endpoint = ticket
        .endpoint_id
        .ok_or_else(|| ApiError::bad("Choose a usable endpoint for this ticket"))?;
    let profile = crate::endpoint_usability::require(
        state,
        Some(endpoint),
        ticket.provider,
        ticket.model.as_deref(),
    )
    .await?;
    crate::ticket_models::validate(
        state,
        &profile,
        ticket.model.as_deref(),
        ticket.effort.as_deref(),
    )
    .await?;
    let effort = crate::ticket_models::launch_effort(
        state,
        &profile,
        ticket.model.as_deref(),
        ticket.effort.clone(),
    )
    .await;
    let start = crate::agent_sessions::Start {
        provider: ticket.provider,
        prompt: task_message(
            requirement,
            ticket,
            &task_context(state, requirement, ticket).await?,
            "",
        ),
        title: format!("{} · {}", ticket.key, ticket.title),
        isolated: ticket.isolated,
        branch: None,
        keep: true,
        endpoint_id: Some(endpoint.to_string()),
        model: ticket.model.clone(),
        effort: Some(effort.unwrap_or_default()),
        checkout: None,
        ticket_git,
    };
    let (ticket_id, brain_id) = (ticket.id, brain.id);
    let started = crate::agent_sessions::start_in(
        state,
        ticket.workspace_id,
        start,
        None,
        None,
        |session| async move {
            // Before it launches: its role decides its tools and instructions.
            db(state, move |store| {
                store.set_session_role(session, Some(AgentRole::Worker))?;
                store.set_agent_parent(session, brain_id)
            })
            .await?;
            let _change = CHANGES.lock().await;
            let current = db(state, move |store| store.ticket(ticket_id)).await?;
            let Some(mut ticket) = current.filter(|ticket| {
                ticket.stage == TicketStage::Running && ticket.session_id.is_none()
            }) else {
                db(state, move |store| store.delete_session(session)).await?;
                return Err(ApiError::conflict(
                    "The ticket changed while preparing its worker",
                ));
            };
            ticket.session_id = Some(session);
            ticket.updated_at = Utc::now();
            db(state, move |store| store.update_ticket(&ticket)).await
        },
    )
    .await?;
    started["started"]["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| ApiError::internal("a started session without an id"))
}

/// The first message a worker gets: its ticket, whole, and what counts as
/// done, with the delivery reports from its declared dependencies.
pub fn task_message(
    requirement: &Requirement,
    ticket: &Ticket,
    context: &TicketContext,
    continuation: &str,
) -> String {
    let budget = crate::conversations::MAX_MESSAGE_BYTES;
    task_message_within(requirement, ticket, context, continuation, budget)
}

/// The same in at most `budget` bytes, unless the ticket itself is longer.
pub(crate) fn task_message_within(
    requirement: &Requirement,
    ticket: &Ticket,
    context: &TicketContext,
    continuation: &str,
    budget: usize,
) -> String {
    let mut message = format!(
        "Ticket {key}: {title} [{ticket_ref}]\nPart of: {requirement} [{requirement_ref}]\n",
        key = ticket.key,
        title = ticket.title,
        requirement = requirement.title,
        ticket_ref = Ref::uuid(RefKind::Ticket, ticket.id),
        requirement_ref = Ref::uuid(RefKind::Requirement, requirement.id),
    );
    if !requirement.goal.trim().is_empty() {
        message.push_str(&format!("Goal of the whole: {}\n", requirement.goal.trim()));
    }
    // What the person already said, so a ticket does not carry it again.
    // Capped when it is rendered.
    if let Some(notes) = &context.notes {
        message.push('\n');
        message.push_str(notes);
    }
    message.push_str(&format!("\n{}\n", ticket.task.trim()));
    message.push('\n');
    message.push_str(&crate::ticket_git::worker_policy(ticket));
    message.push('\n');
    message.push_str(&format!(
        "\nYou hand over: {}\n",
        match ticket.deliverable {
            Deliverable::Code => "code, committed on your branch, for review and merge",
            Deliverable::File => "a file, at the path the task names",
            Deliverable::Conclusion => "a conclusion, in your ready report",
            Deliverable::Release =>
                "a release or production operation, with evidence in your ready report",
            Deliverable::External =>
                "something done outside this machine; say exactly what in your ready report",
        }
    ));
    if !ticket.scope.is_empty() {
        message.push_str(&format!(
            "Expected to change: {}\n",
            ticket.scope.join(", ")
        ));
    }
    if !ticket.acceptance.is_empty() {
        message.push_str("It is accepted when:\n");
        for condition in &ticket.acceptance {
            let how = match &condition.check {
                AcceptanceCheck::Command { run } => format!(" (`{run}` exits 0)"),
                AcceptanceCheck::File { path } => format!(" ({path} exists)"),
                AcceptanceCheck::Person => " (the person confirms)".to_owned(),
                AcceptanceCheck::Review => {
                    " (a verifier on another client reviews your diff and finds nothing blocking)"
                        .to_owned()
                }
            };
            message.push_str(&format!("- {}{how}\n", condition.label));
        }
    }
    message.push_str(
        "\nReport with tendly_report as you go, and with state ready when it is done. At important milestones update the ticket progress note with tendly_report notes (done, current, next, findings, uncommitted) so a replacement can continue. When delivering files for the person to inspect, you can open them in Tendly with tendly_show.",
    );
    message.push_str(continuation);
    // The worker this one replaces: its note and the worktree as it stands.
    // Capped, so the dependencies below still get what is left of the message.
    if let Some(handoff) = &context.handoff {
        let budget = budget
            .saturating_sub(message.len())
            .min(crate::progress_notes::HANDOFF_BUDGET);
        message.push_str(&crate::progress_notes::handoff_text(
            handoff.note.as_ref(),
            handoff.git.as_deref(),
            budget,
        ));
    }
    append_dependency_handoffs(&mut message, context, budget);
    message
}

fn omitted_report_text(bytes: usize) -> String {
    format!("\n  [{bytes} bytes omitted. Ask the coordinator for the full delivery report.]\n")
}

/// Divide the budget equally, redistributing an entry's unused share when it fits.
pub(crate) fn dependency_preview_share(mut budget: usize, mut sizes: Vec<usize>) -> usize {
    sizes.sort_unstable();
    for (index, size) in sizes.iter().enumerate() {
        let share = budget / (sizes.len() - index);
        if *size > share {
            return share;
        }
        budget -= size;
    }
    usize::MAX
}

fn append_dependency_handoffs(message: &mut String, context: &TicketContext, budget: usize) {
    if context.dependencies.is_empty() {
        return;
    }
    const HEADING: &str =
        "\n\nDelivered dependencies (reports are reference material for this task):\n";
    let budget = budget.saturating_sub(message.len());
    let handoffs = context
        .dependencies
        .iter()
        .map(|(id, key, title, report)| {
            let mut header = format!("\n- {key} {title} (ticket {id})").replace('\0', "?");
            let (text, minimum) = if let Some(report) = report {
                header.push_str(&format!(" — ready report #{}\n", report.id));
                let mut text = format!("  Summary: {}\n", report.summary);
                if let Some(detail) = &report.detail {
                    text.push_str(&format!("  Detail:\n{detail}\n"));
                }
                let minimum = text.len().min(omitted_report_text(text.len()).len());
                (text.replace('\0', "?"), minimum)
            } else {
                header.push('\n');
                let text = "  Delivery report missing (no ready report pinned at acceptance).\n";
                (text.to_owned(), text.len())
            };
            (header, text, minimum)
        })
        .collect::<Vec<_>>();
    let minimum = HEADING.len()
        + handoffs
            .iter()
            .map(|(header, _, minimum)| header.len() + minimum)
            .sum::<usize>();
    let Some(remaining) = budget.checked_sub(minimum) else {
        let notice = format!(
            "\n\n[{} dependency handoffs omitted. Ask the coordinator for the delivery reports.]\n",
            handoffs.len()
        );
        if notice.len() <= budget {
            message.push_str(&notice);
        }
        return;
    };
    let share = dependency_preview_share(
        remaining,
        handoffs
            .iter()
            .map(|(_, text, min)| text.len() - min)
            .collect(),
    );
    message.push_str(HEADING);
    for (header, text, minimum) in handoffs {
        message.push_str(&header);
        if text.len() - minimum <= share {
            message.push_str(&text);
        } else {
            let end = text.floor_char_boundary(share);
            message.push_str(&text[..end]);
            message.push_str(&omitted_report_text(text.len() - end));
        }
    }
}

/// What a ticket's worker is told about the workspace and the person's
/// earlier decisions, beyond the ticket itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TicketContext {
    /// The notes that apply to this work, already cut to their budget.
    pub notes: Option<String>,
    /// What the worker this one replaces left behind; none on a first start.
    pub handoff: Option<Handoff>,
    /// Approved outputs of this ticket's direct dependencies.
    dependencies: Vec<(TicketId, String, String, Option<tendly_domain::AgentReport>)>,
}

/// What a replacing worker is given of its predecessor: the ticket's progress
/// note and a git summary of the worktree.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub note: Option<tendly_persistence::ProgressNote>,
    pub git: Option<String>,
}

/// Read the relevant workspace memory and delivered dependency reports.
pub async fn task_context(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
) -> Result<TicketContext, ApiError> {
    let workspace = ticket.workspace_id;
    let dependency_ids = ticket.depends_on.clone();
    let brain_id = requirement.brain_session_id;
    let dependencies = db(state, move |store| {
        let mut outputs = Vec::new();
        for id in dependency_ids {
            let Some(upstream) = store.ticket(id)? else {
                continue;
            };
            if upstream.stage != TicketStage::Delivered
                || !store
                    .requirement(upstream.requirement_id)?
                    .is_some_and(|owner| owner.brain_session_id == brain_id)
            {
                continue;
            }
            let report = store.delivery_report(id)?;
            outputs.push((id, upstream.key, upstream.title, report));
        }
        Ok(outputs)
    })
    .await?;
    let read = db(state, move |store| {
        crate::notes::worker_text(store, workspace)
    })
    .await;
    match read {
        Ok(notes) => Ok(TicketContext {
            notes,
            dependencies,
            handoff: None,
        }),
        // Memory is extra: a record Tendly cannot read must not keep a worker
        // from starting. It is logged, and the ticket goes out as it did
        // before there was memory.
        Err(error) => {
            tracing::warn!(ticket = %ticket.id, "could not read workspace memory: {}", error.message);
            Ok(TicketContext {
                dependencies,
                ..TicketContext::default()
            })
        }
    }
}

/// One failed acceptance condition to tell the brain about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheckItem {
    pub label: String,
    pub detail: String,
    pub output: Option<String>,
    /// What the verifier concluded about it, when it triaged or reviewed it.
    pub analysis: Option<String>,
}

/// Failed acceptance checks for a ticket or requirement, waiting for the brain's
/// next idle moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFailureNotice {
    pub id: u64,
    pub brain_session_id: SessionId,
    pub ticket_id: Option<TicketId>,
    pub requirement_id: tendly_domain::RequirementId,
    pub key: Option<String>,
    pub title: String,
    pub provider: Option<tendly_domain::ProviderKind>,
    pub failures: Vec<FailedCheckItem>,
}

type QueuedChecks = HashMap<SessionId, Vec<(DateTime<Utc>, CheckFailureNotice)>>;

static CHECK_FAILURES: Mutex<Option<QueuedChecks>> = Mutex::new(None);
static NEXT_NOTICE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn check_failures<T>(use_it: impl FnOnce(&mut QueuedChecks) -> T) -> T {
    use_it(
        CHECK_FAILURES
            .lock()
            .expect("check failures")
            .get_or_insert_with(HashMap::new),
    )
}

/// Queue a check-failure notice for `brain_session_id` and wake the scheduler.
/// Merges into any earlier undelivered notice for the same ticket or
/// requirement, a condition's newer failure replacing its older one.
pub fn notify_check_failures(mut notice: CheckFailureNotice) {
    if notice.failures.is_empty() {
        return;
    }
    notice.id = NEXT_NOTICE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    check_failures(|all| {
        let entry = all.entry(notice.brain_session_id).or_default();
        // One notice per ticket or requirement: a newer word on a condition
        // replaces the older, other conditions' failures stay.
        let mut queued_at = Utc::now();
        if let Some(position) = entry.iter().position(|(_, existing)| {
            existing.ticket_id == notice.ticket_id
                && existing.requirement_id == notice.requirement_id
                && existing.title == notice.title
        }) {
            let (first, earlier) = entry.remove(position);
            queued_at = first;
            let mut failures: Vec<FailedCheckItem> = earlier
                .failures
                .into_iter()
                .filter(|old| !notice.failures.iter().any(|new| new.label == old.label))
                .collect();
            failures.append(&mut notice.failures);
            notice.failures = failures;
        }
        entry.push((queued_at, notice));
    });
    wake();
}

/// Lifecycle events for a brain that may be stopped or in a turn.
#[derive(Clone, Default)]
pub struct BrainNotices(std::sync::Arc<Mutex<HashMap<SessionId, Vec<BrainNotice>>>>);

#[derive(Clone)]
struct BrainNotice {
    id: u64,
    queued_at: DateTime<Utc>,
    text: String,
    target: Ref,
}

pub fn notify_brain(state: &AppState, brain: SessionId, target: Ref, text: String) {
    state
        .brain_notices
        .0
        .lock()
        .unwrap()
        .entry(brain)
        .or_default()
        .push(BrainNotice {
            id: NEXT_NOTICE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            queued_at: Utc::now(),
            text,
            target,
        });
    wake();
}

/// The files a ready worker's ticket changed, as read for that ticket.
pub(crate) struct ReadyPaths(Option<Vec<String>>);

/// Take CHANGES for a ready report, with the files its ticket changed. Git
/// lists them before the lock, for everyone else's changes wait for that; it
/// lists them again if what they were read for is different by then.
pub(crate) async fn lock_ready(
    state: &AppState,
    session: SessionId,
) -> Result<(tokio::sync::MutexGuard<'static, ()>, ReadyPaths), ApiError> {
    // What the list depends on: whose work it is, from where, and whether the
    // ticket needs one at all.
    let read_for = |ticket: &Option<tendly_domain::Ticket>| {
        ticket.as_ref().map(|ticket| {
            (
                ticket.id,
                ticket.session_id,
                ticket.review_base.clone(),
                matches!(ticket.stage, TicketStage::Running | TicketStage::Review)
                    && crate::orchestrator::needs_changed_paths(ticket),
            )
        })
    };
    let find = || db(state, move |store| store.ticket_of_session(session));
    let mut seen = find().await?;
    loop {
        let paths = match &seen {
            Some(ticket) if matches!(ticket.stage, TicketStage::Running | TicketStage::Review) => {
                crate::orchestrator::ready_paths(state, ticket).await
            }
            _ => None,
        };
        let change = CHANGES.lock().await;
        let now = find().await?;
        if read_for(&now) == read_for(&seen) {
            return Ok((change, ReadyPaths(paths)));
        }
        seen = now;
    }
}

/// The same with CHANGES held already, for work that is brought to the
/// ticket's branch in the same step: before that there is nothing to list.
pub(crate) async fn ready_paths_held(
    state: &AppState,
    session: SessionId,
) -> Result<ReadyPaths, ApiError> {
    let ticket = db(state, move |store| store.ticket_of_session(session)).await?;
    Ok(ReadyPaths(match &ticket {
        Some(ticket) => crate::orchestrator::ready_paths(state, ticket).await,
        None => None,
    }))
}

/// Move a ready worker's ticket to review. Call under CHANGES, in the
/// same critical section as writing the report, so acceptance cannot race
/// ahead of the sensitive-path check for a newer report.
pub(crate) async fn ready_transition(
    state: &AppState,
    session: SessionId,
    paths: &ReadyPaths,
) -> Result<Option<TicketId>, ApiError> {
    let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await? else {
        return Ok(None);
    };
    if !matches!(ticket.stage, TicketStage::Running | TicketStage::Review) {
        return Ok(None);
    }
    crate::orchestrator::prepare_ready_ticket(state, &mut ticket, paths.0.as_deref()).await?;
    ticket.stage = TicketStage::Review;
    ticket.updated_at = Utc::now();
    let id = ticket.id;
    state.slots.handing_over(id);
    db(state, move |store| store.update_ticket(&ticket)).await?;
    Ok(Some(id))
}

/// Start the checks for a ready report after it and its ticket are saved.
pub async fn reported(
    state: &AppState,
    session: SessionId,
    report: ReportState,
    ready_ticket: Option<TicketId>,
) -> Result<(), ApiError> {
    crate::stall::clear(state, session).await?;
    crate::verifier::worker_reported(state, session, report).await?;
    if let Some(ticket_id) = ready_ticket {
        crate::orchestrator::evaluate_ticket(state, ticket_id, true).await?;
        crate::verifier::review(state, ticket_id).await;
        state.slots.handed_over(ticket_id);
    }
    wake();
    Ok(())
}

fn approval(item: &tendly_persistence::PendingReport) -> bool {
    !item.superseded
        && item.report.state == ReportState::Progress
        && item
            .report
            .detail
            .as_deref()
            .is_some_and(|detail| detail.starts_with(APPROVAL_DETAIL_PREFIX))
}

/// What the super agent is told of a ticket held up on another machine, from the
/// detail of the report on it.
fn held_up_elsewhere(detail: &str) -> Option<&str> {
    detail
        .strip_prefix(tendly_persistence::STALL_DETAIL_PREFIX)?
        .strip_prefix(crate::remote_dispatch::HELD_UP)
}

fn decision(item: &tendly_persistence::PendingReport) -> bool {
    // Native approvals are a server-owned `progress` row, the one exception
    // to the progress rule; see `approval`.
    item.report
        .state
        .needs_decision(item.report.question.as_deref())
        || approval(item)
}

/// Keep the delivery cursor behind suppressed progress until there is a decision.
/// A stopped brain never starts just to receive its inbox.
async fn deliver(state: &AppState, now: impl Fn() -> DateTime<Utc>) -> Result<Duration, ApiError> {
    let mut brains: std::collections::HashSet<_> =
        db(state, |store| store.brains_with_pending_decisions())
            .await?
            .into_iter()
            .collect();
    brains.extend(check_failures(|all| {
        all.keys().copied().collect::<Vec<_>>()
    }));
    brains.extend(crate::quota_reserve::pending_brains(state));
    brains.extend(state.brain_notices.0.lock().unwrap().keys().copied());
    let window = Duration::from_millis(settings(state).brain_window_ms.min(MAX_BRAIN_WINDOW_MS));
    let mut next = PERIOD;
    for brain in brains {
        let Some(chat) = state
            .chats
            .get(brain)
            .filter(|chat| chat.running() && chat.idle())
        else {
            continue;
        };
        let Some(session) = db(state, move |store| store.get_session(brain)).await? else {
            continue;
        };
        if session.archived_at.is_some() {
            continue;
        }
        let pending = db(state, move |store| store.brain_inbox(brain)).await?;
        let checks = check_failures(|all| all.get(&brain).cloned().unwrap_or_default());
        let quota = crate::quota_reserve::pending(state, brain);
        let lifecycle = state
            .brain_notices
            .0
            .lock()
            .unwrap()
            .get(&brain)
            .cloned()
            .unwrap_or_default();
        let first = pending
            .iter()
            .filter(|item| decision(item))
            .map(|item| item.report.created_at)
            .chain(checks.iter().map(|(at, _)| *at))
            .chain(quota.iter().map(|notice| notice.queued_at))
            .chain(lifecycle.iter().map(|notice| notice.queued_at))
            .min();
        let Some(first) = first else {
            continue;
        };
        let approval_waiting = pending.iter().any(approval);
        let turn_ended = chat.last_turn_ended();
        let elapsed = (now() - first).to_std().unwrap_or_default();
        if !approval_waiting && turn_ended.is_none_or(|ended| ended < first) && elapsed < window {
            next = next.min(window - elapsed);
            continue;
        }

        let last = pending.last().map(|item| item.report.id);
        let causes = pending
            .iter()
            .map(|item| Ref::report(item.report.id))
            .chain(checks.iter().map(|(_, notice)| {
                notice.ticket_id.map_or_else(
                    || Ref::uuid(RefKind::Requirement, notice.requirement_id),
                    |id| Ref::uuid(RefKind::Ticket, id),
                )
            }))
            .chain(lifecycle.iter().map(|notice| notice.target.clone()))
            .chain(
                quota
                    .iter()
                    .map(|notice| Ref::uuid(RefKind::Ticket, notice.ticket)),
            )
            .collect::<Vec<_>>();
        let (mut decisions, progress): (Vec<_>, Vec<_>) = pending.into_iter().partition(decision);
        decisions.sort_by_key(|item| !approval(item));
        let checks: Vec<_> = checks.into_iter().map(|(_, notice)| notice).collect();
        let (decision_count, progress_count) = (decisions.len(), progress.len());
        // What a question offers (replies, a command, an automatic check) goes with it.
        for item in decisions.iter_mut() {
            let id = item.report.id;
            // Why a ticket on another machine is held up: the inbox leaves it out.
            if item.report.state == ReportState::Blocked && item.report.detail.is_none() {
                item.report.detail = db(state, move |store| store.report(id))
                    .await?
                    .and_then(|report| report.detail)
                    .filter(|detail| held_up_elsewhere(detail).is_some());
            }
            if item.report.question.is_some()
                && let Some(ask) = db(state, move |store| store.report_ask(id)).await?
                && let Some(question) = item.report.question.as_mut()
            {
                question.push_str(&crate::report_asks::brain_note(&ask));
            }
        }
        let mut message = reports_message_with_failures(&decisions, &checks);
        for notice in &lifecycle {
            append_line(&mut message, &notice.text);
        }
        for notice in &quota {
            append_line(&mut message, &notice.text);
        }
        if !progress.is_empty() {
            append_line(&mut message, "\nRecent progress (for context):");
            for item in &progress {
                append_line(&mut message, &format!("\n{}", progress_line(item)));
            }
        }
        match crate::conversations::routing::system_message(
            state,
            brain,
            Ref::uuid(RefKind::Session, brain),
            message,
            causes,
            last,
        )
        .await
        {
            Ok(ack) if ack["accepted"] == true => {
                tracing::debug!(
                    session = %brain,
                    decisions = decision_count,
                    progress = progress_count,
                    checks = checks.len(),
                    "handed the brain one batched wake"
                );
                crate::quota_reserve::delivered(state, &quota);
                check_failures(|all| {
                    if let Some(list) = all.get_mut(&brain) {
                        list.retain(|(_, n)| !checks.iter().any(|sent| sent.id == n.id));
                        if list.is_empty() {
                            all.remove(&brain);
                        }
                    }
                });
                let mut all = state.brain_notices.0.lock().unwrap();
                if let Some(list) = all.get_mut(&brain) {
                    list.retain(|n| !lifecycle.iter().any(|sent| sent.id == n.id));
                    if list.is_empty() {
                        all.remove(&brain);
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(session = %brain, "could not hand reports to the brain: {}", error.message)
            }
        }
    }
    Ok(next)
}

/// One line of "Recent progress (for context)" in a brain's wake. The web
/// pane reads these lines back (apps/web/src/features/orchestrator-chat.ts);
/// `the_brain_batch_reads_as_the_web_pane_parses_it` holds the two together.
fn progress_line(item: &tendly_persistence::PendingReport) -> String {
    let line = format!(
        "- {} {} ({}, ticket:{}) progress [{}{}]: {}",
        item.key,
        item.title,
        item.provider.label(),
        item.ticket_id,
        Ref::report(item.report.id),
        if item.superseded {
            ", previous worker"
        } else {
            ""
        },
        item.report.summary,
    );
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

const MORE_EVENTS: &str = "\n- …more; tendly_ticket list shows where each ticket is.";

fn append_line(message: &mut String, line: &str) {
    if message.ends_with(MORE_EVENTS) {
        return;
    }
    if message.len() + line.len() + MORE_EVENTS.len() > MESSAGE_LIMIT {
        message.push_str(MORE_EVENTS);
    } else {
        message.push_str(line);
    }
}

fn format_failed_item(item: &FailedCheckItem) -> String {
    const OUTPUT_SNIPPET_LIMIT: usize = 1_200;
    let mut line = format!(
        "\n  Acceptance check failed — {} ({})",
        item.label, item.detail
    );
    if let Some(output) = item
        .output
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        let tail = if output.len() > OUTPUT_SNIPPET_LIMIT {
            let mut cut = output.len() - OUTPUT_SNIPPET_LIMIT;
            while !output.is_char_boundary(cut) {
                cut += 1;
            }
            format!("…{}", &output[cut..])
        } else {
            output.to_owned()
        };
        line.push_str(":\n    ");
        line.push_str(&tail.replace('\n', "\n    "));
    }
    if let Some(analysis) = item
        .analysis
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        line.push_str("\n  Verifier: ");
        line.push_str(&analysis.replace('\n', "\n    "));
    }
    line
}

/// What a brain is told in one wake. The web pane folds this message into a
/// "N reports" row by parsing its lines (apps/web/src/features/orchestrator-chat.ts):
/// change a line's shape there too, and the fixture both sides test against.
pub fn reports_message_with_failures(
    pending: &[tendly_persistence::PendingReport],
    notices: &[CheckFailureNotice],
) -> String {
    let mut message = if pending.is_empty() {
        String::from(
            "Tendly: updates need your attention. Decide what follows; the person can see them.\n",
        )
    } else {
        String::from(
            "Tendly: your workers reported. Decide what follows; do not repeat these to the person, who sees them.\n",
        )
    };
    let mut consumed: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for item in pending {
        let mut line = format!(
            "\n- {key} {title} ({client}, ticket {id}) {state} [{reference}{historical}]: {summary}",
            key = item.key,
            title = item.title,
            client = item.provider.label(),
            id = item.ticket_id,
            state = item.report.state.as_str(),
            reference = Ref::report(item.report.id),
            historical = if item.superseded {
                ", previous worker; historical"
            } else {
                ""
            },
            summary = item.report.summary,
        );
        if item
            .report
            .summary
            .starts_with(crate::worker_watchdog::NOTICE)
            && let Some(detail) = &item.report.detail
        {
            let end = detail.floor_char_boundary(detail.len().min(900));
            line.push_str(&format!("\n  {}", &detail[..end]));
            if end < detail.len() {
                line.push_str("… (full evidence in the report)");
            }
        }
        if let Some(worktree) = item
            .checkout_path
            .as_deref()
            .filter(|path| !path.is_empty())
        {
            line.push_str(&format!("\n  Worktree: {worktree}"));
        }
        if !item.superseded
            && let Some(question) = &item.report.question
        {
            line.push_str(&format!("\n  Asks the person: {question}"));
        }
        if item.superseded {
            line.push_str(
                "\n  From an earlier worker, since replaced by a restart; tendly_ticket get shows the current one.",
            );
        }
        if !item.superseded
            && matches!(
                item.report.state,
                ReportState::Blocked | ReportState::Failed
            )
        {
            if let Some(what) = item.report.detail.as_deref().and_then(held_up_elsewhere) {
                let end = what.floor_char_boundary(what.len().min(3_000));
                line.push_str(&format!("\n  On another machine: {}", &what[..end]));
            } else if item.report.summary.contains(crate::stall::UNREPORTED_MARK) {
                line.push_str("\n  Its worker ended its turns without calling tendly_report; the report's detail has its last reply. If that is the result: tendly_ticket adopt_report with this ticket_id files it as the ready report. Otherwise message the worker to report, or tendly_ticket restart.");
            } else {
                line.push_str("\n  To go on elsewhere: tendly_ticket restart with another provider or endpoint_id keeps its worktree.");
            }
        }
        if !item.superseded && item.report.state == ReportState::Ready {
            for notice in notices {
                if notice.ticket_id == Some(item.ticket_id) && consumed.insert(notice.id) {
                    for failed in &notice.failures {
                        line.push_str(&format_failed_item(failed));
                    }
                }
            }
        }
        append_line(&mut message, &line);
    }
    for notice in notices.iter().filter(|n| !consumed.contains(&n.id)) {
        let mut line = match (notice.ticket_id, notice.key.as_deref(), notice.provider) {
            (Some(id), Some(key), Some(provider)) => format!(
                "\n- {key} {title} ({client}, ticket {id}) acceptance check failed:",
                title = notice.title,
                client = provider.label(),
            ),
            (Some(id), Some(key), None) => {
                format!(
                    "\n- {key} {} (ticket {id}) acceptance check failed:",
                    notice.title
                )
            }
            _ => format!(
                "\n- Requirement \"{}\" acceptance check failed:",
                notice.title
            ),
        };
        for failed in &notice.failures {
            line.push_str(&format_failed_item(failed));
        }
        append_line(&mut message, &line);
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retrying_now_keeps_what_the_person_sees_and_only_lifts_the_wait() {
        let id = TicketId::new_v4();
        let later = Instant::now() + Duration::from_secs(60);
        failed(|all| {
            all.insert(
                id,
                Failed {
                    attempts: 3,
                    retry_at: later,
                    error: "base is gone".into(),
                    blocked: true,
                },
            )
        });
        blocked_map(|all| all.insert(id, "No key saved".into()));
        retry_now(id);
        retry_now(id);
        failed(|all| {
            let entry = all
                .get(&id)
                .expect("the failure stays until the next attempt");
            assert!(entry.retry_at < later, "the wait is lifted");
            assert!(entry.retry_at <= Instant::now(), "the next pass tries it");
            assert_eq!((entry.attempts, entry.error.as_str()), (3, "base is gone"));
        });
        assert_eq!(base_error(id).as_deref(), Some("base is gone"));
        assert_eq!(
            blocked_map(|all| all.get(&id).cloned()).as_deref(),
            Some("No key saved")
        );
        // A ticket that never failed has nothing to lift, and nothing is made up for it.
        let other = TicketId::new_v4();
        retry_now(other);
        assert!(failed(|all| all.get(&other).is_none()));
        failed(|all| all.remove(&id));
        blocked_map(|all| all.remove(&id));
    }

    /// The super agent's pane parses this text back into rows
    /// (apps/web/src/features/orchestrator-chat.test.mjs reads the same
    /// fixture). When the shape of a line changes, update the fixture and the
    /// parser together: a line the parser misses shows as "0 reports".
    #[test]
    fn the_brain_batch_reads_as_the_web_pane_parses_it() {
        use tendly_domain::AgentReport;
        use tendly_persistence::PendingReport;
        use uuid::Uuid;
        let ticket_a = Uuid::from_u128(0x11111111_2222_3333_4444_555555555555);
        let ticket_b = Uuid::from_u128(0x66666666_7777_8888_9999_000000000000);
        let pending = |id: i64,
                       ticket_id: Uuid,
                       key: &str,
                       title: &str,
                       state: ReportState,
                       summary: &str,
                       question: Option<&str>,
                       checkout: Option<&str>,
                       superseded: bool| PendingReport {
            report: AgentReport {
                id,
                session_id: Uuid::nil(),
                state,
                summary: summary.into(),
                detail: None,
                question: question.map(Into::into),
                created_at: Utc::now(),
            },
            ticket_id,
            requirement_id: Uuid::nil(),
            key: key.into(),
            title: title.into(),
            provider: tendly_domain::ProviderKind::ClaudeCode,
            checkout_path: checkout.map(Into::into),
            superseded,
        };
        let decisions = [
            pending(
                2222,
                ticket_a,
                "FIX",
                "修复资产阶段 schema (v2)",
                ReportState::Ready,
                "三项评审问题都已修完，全量测试 2348 passed。",
                None,
                Some("/work/app.worktrees/tendly-fix"),
                false,
            ),
            pending(
                2225,
                ticket_b,
                "EXP",
                "核对来源并生成 SQL",
                ReportState::Waiting,
                "核对没通过，没有生成 SQL。",
                Some("这个 rwlb 地址是不是同一个实例？"),
                None,
                false,
            ),
        ];
        let progress = [
            pending(
                2223,
                ticket_b,
                "EXP",
                "核对来源并生成 SQL",
                ReportState::Progress,
                "开始核对。",
                None,
                None,
                false,
            ),
            pending(
                2224,
                ticket_a,
                "FIX",
                "修复资产阶段 schema (v2)",
                ReportState::Progress,
                "处理评审阻塞项。",
                None,
                None,
                true,
            ),
        ];
        let mut message = reports_message_with_failures(&decisions, &[]);
        append_line(&mut message, "\nRecent progress (for context):");
        for item in &progress {
            append_line(&mut message, &format!("\n{}", progress_line(item)));
        }
        assert_eq!(
            message,
            include_str!("../../../apps/web/src/features/orchestrator-chat.fixture.txt")
        );
    }
}
