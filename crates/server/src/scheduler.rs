//! Runs the super agent's ledger (docs/super-agent.md): starts a worker for
//! each queued ticket once what it depends on is delivered and a slot is
//! free, moves a ticket to review when its worker reports it ready, and
//! hands the brain its workers' reports in batches, when it is idle.
//!
//! Slots limit worker sessions running at once, not tickets: a requirement
//! may have any number, and the rest wait their turn. Sessions the person
//! starts are not counted, so handed-out work never stands in their way.

use crate::orchestrator::CHANGES;
use crate::{ApiError, AppState, db};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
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
/// The most reports one message to the brain carries.
const BATCH: usize = 20;
const MESSAGE_LIMIT: usize = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Worker sessions running at once, across every requirement.
    pub slots: usize,
    /// At most this many of them for one requirement; none means `slots`.
    #[serde(default)]
    pub per_requirement: Option<usize>,
    /// Endpoint profiles that allow fewer at once than `slots`.
    #[serde(default)]
    pub per_endpoint: HashMap<uuid::Uuid, usize>,
    /// Start nothing new. Running workers go on, and their reports still
    /// reach the brain; tickets stay queued until dispatch resumes.
    #[serde(default)]
    pub paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            slots: 4,
            per_requirement: None,
            per_endpoint: HashMap::new(),
            paused: false,
        }
    }
}

const SLOTS_LIMIT: usize = 32;

fn settings_path(state: &AppState) -> std::path::PathBuf {
    state.state_dir.join("orchestrator.json")
}

pub fn settings(state: &AppState) -> Settings {
    std::fs::read(settings_path(state))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_settings(state: &AppState, settings: &Settings) -> Result<(), ApiError> {
    let limits = [Some(settings.slots), settings.per_requirement]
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
    let text = serde_json::to_vec_pretty(settings).map_err(ApiError::internal)?;
    let target = settings_path(state);
    let temporary = target.with_extension(format!("json.{}", uuid::Uuid::new_v4()));
    let written = std::fs::create_dir_all(&state.state_dir)
        .and_then(|()| std::fs::write(&temporary, &text))
        .and_then(|()| std::fs::rename(&temporary, &target));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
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
}

static FAILED: Mutex<Option<HashMap<TicketId, Failed>>> = Mutex::new(None);
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// One pass at a time.
static PASS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn failed<T>(use_it: impl FnOnce(&mut HashMap<TicketId, Failed>) -> T) -> T {
    use_it(
        FAILED
            .lock()
            .expect("failed starts")
            .get_or_insert_with(HashMap::new),
    )
}

/// Why a ticket's worker has not started, while it is being retried.
pub fn start_error(ticket: TicketId) -> Option<String> {
    failed(|all| all.get(&ticket).map(|failed| failed.error.clone()))
}

/// Look again soon: something the scheduler waits on changed.
pub fn wake() {
    WAKE.notify_one();
}

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            pass(&state).await;
            let _ = tokio::time::timeout(PERIOD, WAKE.notified()).await;
        }
    });
}

/// Start what can start, then tell brains what their workers reported.
pub async fn pass(state: &AppState) {
    let _pass = PASS.lock().await;
    if let Err(error) = start_ready(state).await {
        tracing::warn!("scheduler could not start tickets: {}", error.message);
    }
    if let Err(error) = deliver(state).await {
        tracing::warn!("scheduler could not deliver reports: {}", error.message);
    }
}

/// What still holds a ticket back from starting, if anything.
fn waiting_on(ticket: &Ticket, tickets: &[Ticket]) -> bool {
    ticket.depends_on.iter().any(|dependency| {
        tickets
            .iter()
            .find(|other| other.id == *dependency)
            .is_some_and(|other| other.stage != TicketStage::Delivered)
    })
}

async fn start_ready(state: &AppState) -> Result<(), ApiError> {
    let limits = settings(state);
    if limits.paused {
        return Ok(());
    }
    let requirements = db(state, |store| store.active_requirements()).await?;
    let running = db(state, |store| store.tickets_in_stage(TicketStage::Running)).await?;
    let mut total = running.len();
    let mut by_requirement: HashMap<uuid::Uuid, usize> = HashMap::new();
    let mut by_endpoint: HashMap<uuid::Uuid, usize> = HashMap::new();
    for ticket in &running {
        *by_requirement.entry(ticket.requirement_id).or_default() += 1;
        if let Some(endpoint) = ticket.endpoint_id {
            *by_endpoint.entry(endpoint).or_default() += 1;
        }
    }
    let per_requirement = limits.per_requirement.unwrap_or(limits.slots);
    for requirement in requirements {
        if total >= limits.slots {
            break;
        }
        let id = requirement.id;
        let tickets = db(state, move |store| store.tickets_of(id)).await?;
        for ticket in tickets.iter().filter(|t| t.stage == TicketStage::Queued) {
            if total >= limits.slots
                || by_requirement.get(&id).copied().unwrap_or(0) >= per_requirement
            {
                break;
            }
            if waiting_on(ticket, &tickets) {
                continue;
            }
            if let Some(endpoint) = ticket.endpoint_id
                && let Some(limit) = limits.per_endpoint.get(&endpoint)
                && by_endpoint.get(&endpoint).copied().unwrap_or(0) >= *limit
            {
                continue;
            }
            if failed(|all| {
                all.get(&ticket.id)
                    .is_some_and(|failed| failed.retry_at > Instant::now())
            }) {
                continue;
            }
            if start(state, &requirement, ticket.id).await? {
                total += 1;
                *by_requirement.entry(id).or_default() += 1;
                if let Some(endpoint) = ticket.endpoint_id {
                    *by_endpoint.entry(endpoint).or_default() += 1;
                }
            }
        }
    }
    Ok(())
}

/// Start one ticket's worker. False when it was no longer queued, or the
/// start failed and will be tried again later.
async fn start(
    state: &AppState,
    requirement: &Requirement,
    id: TicketId,
) -> Result<bool, ApiError> {
    // Claimed under the ledger's lock, so a cancel or an edit in between
    // either comes first or sees it running.
    let ticket = {
        let _change = CHANGES.lock().await;
        let Some(mut ticket) = db(state, move |store| store.ticket(id)).await? else {
            return Ok(false);
        };
        if ticket.stage != TicketStage::Queued {
            return Ok(false);
        }
        ticket.stage = TicketStage::Running;
        ticket.updated_at = Utc::now();
        let claimed = ticket.clone();
        db(state, move |store| store.update_ticket(&claimed)).await?;
        ticket
    };
    match launch(state, requirement, &ticket).await {
        Ok(session) => {
            failed(|all| all.remove(&id));
            tracing::info!(ticket = %id, session = %session, "started a worker");
            Ok(true)
        }
        Err(error) => {
            {
                let _change = CHANGES.lock().await;
                if let Some(mut current) = db(state, move |store| store.ticket(id)).await?
                    && current.stage == TicketStage::Running
                {
                    current.stage = TicketStage::Queued;
                    current.session_id = None;
                    current.updated_at = Utc::now();
                    db(state, move |store| store.update_ticket(&current)).await?;
                }
            }
            failed(|all| {
                let attempts = all.get(&id).map_or(0, |failed| failed.attempts) + 1;
                let delay = FIRST_RETRY
                    .saturating_mul(2u32.saturating_pow(attempts - 1))
                    .min(LAST_RETRY);
                all.insert(
                    id,
                    Failed {
                        attempts,
                        retry_at: Instant::now() + delay,
                        error: error.message.clone(),
                    },
                );
            });
            tracing::warn!(ticket = %id, "could not start a worker: {}", error.message);
            Ok(false)
        }
    }
}

async fn launch(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
) -> Result<SessionId, ApiError> {
    let brain = crate::session_record(state, requirement.brain_session_id).await?;
    let start = crate::agent_sessions::Start {
        provider: ticket.provider,
        prompt: task_message(requirement, ticket),
        title: format!("{} · {}", ticket.key, ticket.title),
        isolated: ticket.isolated,
        branch: None,
        keep: true,
        endpoint_id: ticket.endpoint_id.map(|id| id.to_string()),
        model: ticket.model.clone(),
    };
    // From the branch the brain is on, wherever that is checked out.
    let base = brain
        .checkout_path
        .is_some()
        .then(|| brain.checkout_branch.clone())
        .flatten();
    let (ticket_id, brain_id) = (ticket.id, brain.id);
    let who = json!({ "kind": "session", "session_id": brain.id, "title": brain.title, "provider": brain.provider });
    let started = crate::agent_sessions::start_in(
        state,
        ticket.workspace_id,
        start,
        base,
        who,
        |session| async move {
            // Before it launches: its role decides its tools and instructions.
            db(state, move |store| {
                store.set_session_role(session, Some(AgentRole::Worker))?;
                store.set_agent_parent(session, brain_id)
            })
            .await?;
            let _change = CHANGES.lock().await;
            if let Some(mut ticket) = db(state, move |store| store.ticket(ticket_id)).await? {
                ticket.session_id = Some(session);
                ticket.updated_at = Utc::now();
                db(state, move |store| store.update_ticket(&ticket)).await?;
            }
            Ok(())
        },
    )
    .await?;
    started["started"]["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| ApiError::internal("a started session without an id"))
}

/// The first message a worker gets: its ticket, whole, and what counts as
/// done. It sees nothing else of the plan.
pub fn task_message(requirement: &Requirement, ticket: &Ticket) -> String {
    let mut message = format!(
        "Ticket {key}: {title}\nPart of: {requirement}\n",
        key = ticket.key,
        title = ticket.title,
        requirement = requirement.title,
    );
    if !requirement.goal.trim().is_empty() {
        message.push_str(&format!("Goal of the whole: {}\n", requirement.goal.trim()));
    }
    message.push_str(&format!("\n{}\n", ticket.task.trim()));
    message.push_str(&format!(
        "\nYou hand over: {}\n",
        match ticket.deliverable {
            Deliverable::Code => "code, committed on your branch, for review and merge",
            Deliverable::File => "a file, at the path the task names",
            Deliverable::Conclusion => "a conclusion, in your ready report",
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
                AcceptanceCheck::Review => " (a review finds nothing blocking)".to_owned(),
            };
            message.push_str(&format!("- {}{how}\n", condition.label));
        }
    }
    message.push_str(
        "\nReport with tendly_report as you go, and with state ready when it is done. When delivering files for the person to inspect, you can open them in Tendly with tendly_show.",
    );
    message
}

/// A worker reported: a ticket it reports ready waits for acceptance, and
/// the brain hears of it at its next idle moment.
pub async fn reported(
    state: &AppState,
    session: SessionId,
    report: ReportState,
) -> Result<(), ApiError> {
    if report == ReportState::Ready {
        let _change = CHANGES.lock().await;
        if let Some(mut ticket) = db(state, move |store| store.ticket_of_session(session)).await?
            && ticket.stage == TicketStage::Running
        {
            ticket.stage = TicketStage::Review;
            ticket.updated_at = Utc::now();
            db(state, move |store| store.update_ticket(&ticket)).await?;
        }
    }
    wake();
    Ok(())
}

/// Hand each brain that is running and idle what its workers reported since
/// it was last told, as one message. A brain that is stopped is not started
/// for it: the reports wait for the person to open it.
async fn deliver(state: &AppState) -> Result<(), ApiError> {
    let brains = db(state, |store| store.brains_with_pending_reports()).await?;
    for brain in brains {
        if !crate::agent::live(state, brain)
            || !state.chats.get(brain).is_some_and(|chat| chat.idle())
        {
            continue;
        }
        let pending = db(state, move |store| store.pending_reports(brain, BATCH)).await?;
        let Some(last) = pending.last().map(|pending| pending.report.id) else {
            continue;
        };
        let message = reports_message(&pending);
        match crate::conversations::say(state, brain, message).await {
            Ok(()) => {
                db(state, move |store| {
                    store.mark_reports_delivered(brain, last)
                })
                .await?
            }
            // Busy after all; next time.
            Err(error) if error.status == axum::http::StatusCode::CONFLICT => {}
            Err(error) => {
                tracing::warn!(session = %brain, "could not hand reports to the brain: {}", error.message)
            }
        }
    }
    Ok(())
}

pub fn reports_message(pending: &[tendly_persistence::PendingReport]) -> String {
    let mut message = String::from(
        "Tendly: your workers reported. Decide what follows; do not repeat these to the person, who sees them.\n",
    );
    for item in pending {
        let mut line = format!(
            "\n- {key} {title} ({client}, ticket {id}) {state}: {summary}",
            key = item.key,
            title = item.title,
            client = item.provider.label(),
            id = item.ticket_id,
            state = item.report.state.as_str(),
            summary = item.report.summary,
        );
        if let Some(worktree) = item
            .checkout_path
            .as_deref()
            .filter(|path| !path.is_empty())
        {
            line.push_str(&format!("\n  Worktree: {worktree}"));
        }
        if let Some(question) = &item.report.question {
            line.push_str(&format!("\n  Asks the person: {question}"));
        }
        if message.len() + line.len() > MESSAGE_LIMIT {
            message.push_str("\n- …more; tendly_ticket list shows where each ticket is.");
            break;
        }
        message.push_str(&line);
    }
    message
}
