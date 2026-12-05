//! The verifier: a session that judges a ticket's acceptance where judgment
//! is needed, and nowhere else (docs/super-agent.md).
//!
//! - A `review` condition: once the worker reports ready, the read-only reviewer reads
//!   the branch's diff against its base, the task and its conditions, and
//!   says `pass` or `blocking` with the problems. Unavailable reviews remain pending.
//! - A failed `command`: the verifier triages it. An environment problem it
//!   may fix in the worktree without touching the code, then ask Tendly to
//!   run the command again, at most [`MAX_RERUNS`] times a round, optionally
//!   as an equivalent wrapped command recorded on the condition. A real
//!   failure goes to the brain with its analysis.
//!
//! Whether a command passed is never the verifier's to say: Tendly runs it
//! and reads its exit code, the first time and every rerun.
//!
//! The reviewer works in the worker's checkout as its child session. It prefers
//! another client and can fall back to another endpoint on the same client.
//! Failed command triage uses a separate session that can prepare the environment.

use crate::agent::{Caller, text, tool};
use crate::orchestrator::CHANGES;
use crate::{ApiError, AppState, db};
use chrono::Utc;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use tendly_domain::{
    AcceptanceCheck, AcceptanceStatus, AgentRole, Judge, ProviderKind, Session, SessionId, Ticket,
    TicketId, TicketStage, Verdict, VerifierNote,
};

/// Reruns the verifier may ask for on one condition in one round.
pub const MAX_RERUNS: u8 = 2;
const SUMMARY_LIMIT: usize = 1_000;
const ISSUES_LIMIT: usize = 50;
const ISSUE_LIMIT: usize = 2_000;
const COMMAND_LIMIT: usize = 2_000;

/// Messages for verifiers that were busy when the job came, sent when idle.
static QUEUE: Mutex<Option<HashMap<SessionId, Vec<String>>>> = Mutex::new(None);
/// What the checkout looked like when a job was handed out, by ticket and
/// condition: a verdict on code that changed meanwhile is refused.
static SNAPSHOTS: Mutex<Option<HashMap<(TicketId, usize), u64>>> = Mutex::new(None);

fn queue<T>(use_it: impl FnOnce(&mut HashMap<SessionId, Vec<String>>) -> T) -> T {
    use_it(
        QUEUE
            .lock()
            .expect("verifier queue")
            .get_or_insert_with(HashMap::new),
    )
}

fn snapshots<T>(use_it: impl FnOnce(&mut HashMap<(TicketId, usize), u64>) -> T) -> T {
    use_it(
        SNAPSHOTS
            .lock()
            .expect("verifier snapshots")
            .get_or_insert_with(HashMap::new),
    )
}

pub fn tool_definition() -> Value {
    tool(
        "tendly_verdict",
        "Give your conclusion on one acceptance condition of the ticket you verify: a review's pass or blocking, or a failed command's triage (environment, with a rerun Tendly performs, or real_failure). You cannot pass a command.",
        json!({
            "type": "object",
            "properties": {
                "condition": { "type": "integer", "minimum": 0, "description": "The condition's number, as the job message gives it." },
                "verdict": { "type": "string", "enum": ["pass", "blocking", "environment", "real_failure"], "description": "pass or blocking for a review; environment or real_failure for a failed command." },
                "summary": { "type": "string", "description": "A sentence or two: what you found." },
                "issues": { "type": "array", "items": { "type": "string" }, "description": "With blocking: each problem, with file and line where you can." },
                "rerun": { "type": "boolean", "description": "With environment: have Tendly run the command again (default true)." },
                "command": { "type": "string", "description": "With environment: an equivalent command to run instead, the original with a wrapper before it (corepack, npx, env NAME=value, uv run, poetry run, bundle exec, mise exec --)." }
            },
            "required": ["condition", "verdict", "summary"],
            "additionalProperties": false
        }),
    )
}

// ---------------------------------------------------------------------------
// Choosing where the verifier runs.

/// What is left on an endpoint, as far as Tendly knows: `None` when it is
/// known to be empty; otherwise whether that is known, and how much.
async fn room(
    state: &AppState,
    profile: &tendly_domain::EndpointProfile,
    accounts: &[crate::accounts::AccountView],
) -> Option<(bool, f64)> {
    if let Some(limits) = accounts
        .iter()
        .find(|account| account.profile_id == profile.id)
        .and_then(|account| account.limits.as_ref())
    {
        let used = [limits.primary.as_ref(), limits.secondary.as_ref()]
            .into_iter()
            .flatten()
            .map(|window| window.used_percent)
            .fold(None, |most: Option<f64>, used| {
                Some(most.map_or(used, |most| most.max(used)))
            });
        if let Some(used) = used {
            return (used < 100.0).then_some((true, 100.0 - used));
        }
    }
    let balance = crate::balances::summary(state, profile.id)
        .await
        .unwrap_or(Value::Null);
    if let Some(value) = balance["reading"]["value"]
        .as_str()
        .and_then(|value| value.trim().parse::<f64>().ok())
    {
        return (value > 0.0).then_some((true, value));
    }
    Some((false, 0.0))
}

/// The client and endpoint for command triage: another client than
/// the worker's, the first in the interface's order with an endpoint that has
/// room, the endpoint with the most left (the last-used endpoint among equals).
async fn choose_triage(
    state: &AppState,
    worker: ProviderKind,
) -> Result<(ProviderKind, uuid::Uuid), String> {
    let profiles = db(state, |store| store.list_endpoint_profiles())
        .await
        .map_err(|error| error.message)?;
    let accounts = crate::accounts::list(axum::extract::State(state.clone()))
        .await
        .map(|axum::Json(accounts)| accounts)
        .unwrap_or_default();
    let preferences = crate::preferences::load(state).await.ok();
    let mut empty = Vec::new();
    for provider in ProviderKind::AGENTS.into_iter().filter(|p| *p != worker) {
        let preferred = preferences
            .as_ref()
            .and_then(|preferences| preferences.for_provider(&provider))
            .and_then(|preference| preference.last_endpoint_profile_id);
        let mut best: Option<((bool, i64, bool), uuid::Uuid)> = None;
        for profile in profiles.iter().filter(|p| p.provider == provider) {
            if crate::stall::held(profile.id).is_some() {
                empty.push(format!("{} ({})", profile.name, provider.label()));
                continue;
            }
            if !crate::endpoint_usability::of(state, profile)
                .await
                .is_ok_and(crate::endpoint_usability::Usability::usable)
            {
                empty.push(format!("{} ({})", profile.name, provider.label()));
                continue;
            }
            let Some((known, left)) = room(state, profile, &accounts).await else {
                empty.push(format!("{} ({})", profile.name, provider.label()));
                continue;
            };
            // Known room first, then the most left, then the last-used endpoint.
            let score = (known, (left * 1000.0) as i64, preferred == Some(profile.id));
            if best.as_ref().is_none_or(|(top, _)| score > *top) {
                best = Some((score, profile.id));
            }
        }
        if let Some((_, id)) = best {
            return Ok((provider, id));
        }
    }
    Err(if empty.is_empty() {
        format!(
            "no client other than {} has an endpoint profile; add one in Settings → Endpoint profiles",
            worker.label()
        )
    } else {
        format!(
            "every endpoint of a client other than {} is paused or out of balance or quota: {}",
            worker.label(),
            empty.join(", ")
        )
    })
}

type ReviewEndpoint = (ProviderKind, uuid::Uuid);

fn reviewer_priority(worker: ProviderKind, provider: ProviderKind) -> (bool, bool) {
    (
        worker == provider,
        !matches!(provider, ProviderKind::Pi | ProviderKind::Gemini),
    )
}

async fn review_endpoints(
    state: &AppState,
    worker: &Session,
) -> Result<(Vec<(ReviewEndpoint, String)>, Vec<String>), String> {
    let profiles = db(state, |store| store.list_endpoint_profiles())
        .await
        .map_err(|error| error.message)?;
    let usability = crate::endpoint_usability::all(state, &profiles)
        .await
        .map_err(|error| error.message)?;
    let settings = crate::scheduler::settings(state);
    let mut candidates = Vec::new();
    let mut reasons = Vec::new();
    for profile in profiles {
        if !ProviderKind::AGENTS.contains(&profile.provider) {
            continue;
        }
        let label = format!("{} ({})", profile.name, profile.provider.label());
        let reason = if profile.provider == worker.provider
            && worker.endpoint_profile_id == Some(profile.id)
        {
            "the worker uses this endpoint".into()
        } else if let Some(hold) = crate::stall::held(profile.id) {
            format!("paused until {} ({})", hold.until, hold.reason)
        } else if let Some(reason) = usability.get(&profile.id).and_then(|u| u.0) {
            reason.text().into()
        } else {
            match crate::quota_reserve::assess(state, &profile, &settings, true).await {
                Ok(reserve) if !reserve.below_reserve => {
                    candidates.push(((profile.provider, profile.id), label));
                    continue;
                }
                Ok(reserve) => reserve.warning().unwrap_or("below the reserve").into(),
                Err(error) => format!("could not check the reserve: {}", error.message),
            }
        };
        reasons.push(format!("{label}: {reason}"));
    }
    candidates.sort_by_key(|((provider, _), _)| reviewer_priority(worker.provider, *provider));
    Ok((candidates, reasons))
}

// ---------------------------------------------------------------------------
// The verifier session.

/// A ticket's verifier, if it has one.
pub async fn session_of(state: &AppState, ticket: &Ticket, role: AgentRole) -> Option<SessionId> {
    let worker = ticket.session_id?;
    let children = db(state, move |store| store.agent_children(worker))
        .await
        .ok()?;
    for child in children.into_iter().rev() {
        if db(state, move |store| store.session_role(child))
            .await
            .ok()?
            == Some(role)
            && db(state, move |store| store.get_session(child))
                .await
                .ok()
                .flatten()
                .is_some_and(|session| session.archived_at.is_none())
        {
            return Some(child);
        }
    }
    None
}

async fn worker_of(state: &AppState, ticket: &Ticket) -> Result<Session, String> {
    let id = ticket
        .session_id
        .ok_or("the ticket has no worker session to verify")?;
    db(state, move |store| store.get_session(id))
        .await
        .map_err(|error| error.message)?
        .ok_or_else(|| "the ticket's worker session is gone".to_owned())
}

/// Hand a job to the ticket's verifier, starting one when it has none.
async fn hand(state: &AppState, ticket: &Ticket, job: String) -> Result<SessionId, String> {
    if let Some(verifier) = session_of(state, ticket, AgentRole::Verifier).await {
        send(state, verifier, job).await;
        return Ok(verifier);
    }
    let worker = worker_of(state, ticket).await?;
    let endpoint = choose_triage(state, worker.provider).await?;
    launch(
        state,
        ticket,
        &worker,
        endpoint,
        AgentRole::Verifier,
        job,
        None,
    )
    .await
}

async fn launch(
    state: &AppState,
    ticket: &Ticket,
    worker: &Session,
    (provider, endpoint): (ProviderKind, uuid::Uuid),
    role: AgentRole,
    job: String,
    effort: Option<String>,
) -> Result<SessionId, String> {
    let start = crate::agent_sessions::Start {
        provider,
        prompt: job,
        title: format!("{} · {}", ticket.key, role.as_str()),
        isolated: false,
        branch: None,
        keep: true,
        endpoint_id: Some(endpoint.to_string()),
        model: None,
        effort,
        checkout: None,
        ticket_git: None,
    };
    let (worker_id, path, branch) = (
        worker.id,
        worker.checkout_path.clone(),
        worker.checkout_branch.clone(),
    );
    let mut created = None;
    let started =
        crate::agent_sessions::start_in(state, ticket.workspace_id, start, None, None, |session| {
            created = Some(session);
            async move {
                // Before it launches: its role decides its tools, and it works
                // where the worker does.
                db(state, move |store| {
                    store.set_session_role(session, Some(role))?;
                    store.set_agent_parent(session, worker_id)?;
                    if path.is_some() {
                        let label = branch.clone().unwrap_or_else(|| "Detached HEAD".into());
                        store.set_session_checkout(
                            session,
                            path.as_deref(),
                            branch.as_deref(),
                            None,
                            &label,
                        )?;
                    }
                    Ok(())
                })
                .await
            }
        })
        .await;
    // A failed launch never received the job. Keep another attempt from
    // finding that empty reviewer or leaving its native process behind.
    if started.is_err()
        && role == AgentRole::Reviewer
        && let Some(id) = created
        && state.chats.stop(id).await.is_ok()
    {
        let _ = db(state, move |store| store.delete_session(id)).await;
    }
    let started = started.map_err(|error| error.message)?;
    started["started"]["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| "a started verifier without an id".to_owned())
}

/// Send now when the verifier is idle; otherwise when it next is.
async fn send(state: &AppState, verifier: SessionId, job: String) {
    queue(|all| all.entry(verifier).or_default().push(job));
    deliver_to(state, verifier).await;
}

async fn deliver_to(state: &AppState, verifier: SessionId) {
    if !crate::agent::live(state, verifier)
        && let Err(error) = crate::conversations::open(state, verifier).await
    {
        tracing::warn!(session = %verifier, "could not start the verifier: {}", error.message);
        return;
    }
    if !state.chats.get(verifier).is_some_and(|chat| chat.idle()) {
        return;
    }
    let Some(jobs) = queue(|all| all.remove(&verifier)) else {
        return;
    };
    if jobs.is_empty() {
        return;
    }
    let message = jobs.join("\n\n---\n\n");
    if let Err(error) = crate::conversations::say(state, verifier, message).await {
        if error.status != axum::http::StatusCode::CONFLICT {
            tracing::warn!(session = %verifier, "could not hand the verifier its job: {}", error.message);
        }
        queue(|all| {
            let pending = all.entry(verifier).or_default();
            let mut jobs = jobs;
            jobs.append(pending);
            *pending = jobs;
        });
    }
}

/// From the scheduler's pass: jobs that waited for their verifier.
pub async fn deliver(state: &AppState) {
    let waiting: Vec<SessionId> = queue(|all| {
        all.retain(|_, jobs| !jobs.is_empty());
        all.keys().copied().collect()
    });
    for verifier in waiting {
        deliver_to(state, verifier).await;
    }
}

// ---------------------------------------------------------------------------
// What the checkout looked like.

/// HEAD, tracked changes and untracked files of a checkout, hashed; `None`
/// outside Git.
fn snapshot_of(dir: &std::path::Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| output.stdout)
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    git(&["rev-parse", "HEAD"])?.hash(&mut hasher);
    git(&["diff", "HEAD", "--binary"])?.hash(&mut hasher);
    git(&["ls-files", "--others", "--exclude-standard"])?.hash(&mut hasher);
    Some(hasher.finish())
}

async fn snapshot(state: &AppState, ticket: &Ticket) -> Option<u64> {
    let worker = worker_of(state, ticket).await.ok()?;
    let dir = crate::checkouts::session_cwd(state, &worker).await.ok()?;
    tokio::task::spawn_blocking(move || snapshot_of(&dir))
        .await
        .ok()
        .flatten()
}

async fn remember(state: &AppState, ticket: &Ticket, indices: &[usize]) {
    let Some(taken) = snapshot(state, ticket).await else {
        return;
    };
    snapshots(|all| {
        for index in indices {
            all.insert((ticket.id, *index), taken);
        }
    });
}

/// Refuse a verdict when the code changed since the job was handed out.
async fn unchanged(state: &AppState, ticket: &Ticket, index: usize) -> Result<(), ApiError> {
    let Some(before) = snapshots(|all| all.get(&(ticket.id, index)).copied()) else {
        return Ok(());
    };
    if snapshot(state, ticket)
        .await
        .is_some_and(|now| now != before)
    {
        return Err(ApiError::conflict(
            "The code in the worktree changed since this job was handed out (a commit, a tracked file or a new untracked file). The verifier must not change it: undo your change, or if the worker changed it, wait for Tendly to send the job again.",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Jobs.

fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut cut = limit;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

fn conditions_list(ticket: &Ticket) -> String {
    let mut list = String::new();
    for (index, condition) in ticket.acceptance.iter().enumerate() {
        let how = match &condition.check {
            AcceptanceCheck::Command { run } => format!("command `{run}` exits 0"),
            AcceptanceCheck::File { path } => format!("file {path} exists"),
            AcceptanceCheck::Person => "the person confirms".to_owned(),
            AcceptanceCheck::Review => "review finds nothing blocking".to_owned(),
        };
        list.push_str(&format!("[{index}] {} ({how})\n", condition.label));
    }
    list
}

pub async fn pin_baseline(state: &AppState, id: SessionId) -> Result<(), ApiError> {
    let Some(ticket) = db(state, move |store| store.ticket_of_session(id)).await? else {
        return Ok(());
    };
    if ticket.review_base.is_some()
        || !ticket
            .acceptance
            .iter()
            .any(|c| c.check == AcceptanceCheck::Review)
    {
        return Ok(());
    }
    let worker = crate::session_record(state, id).await?;
    let dir = crate::checkouts::session_cwd(state, &worker).await?;
    if let Ok(base) = crate::workspace_io::valid_rev(&dir, "HEAD").await {
        let _change = CHANGES.lock().await;
        if let Some(mut current) = db(state, move |store| store.ticket_of_session(id)).await?
            && current.review_base.is_none()
        {
            current.review_base = Some(base);
            crate::orchestrator::save_ticket(state, current).await?;
        }
    }
    Ok(())
}

async fn worker_diff(
    state: &AppState,
    worker: &Session,
    ticket: &Ticket,
) -> Result<String, ApiError> {
    use crate::workspace_io::{COMMIT_TIMEOUT, run_git, valid_rev};

    let dir = crate::checkouts::session_cwd(state, worker).await?;
    let base = if let Some(base) = &ticket.review_base {
        base.clone()
    } else if let Some(base) = worker.checkout_base.as_deref() {
        let base = valid_rev(&dir, base).await?;
        let (out, _, ok) = run_git(
            &dir,
            vec!["merge-base".into(), base, "HEAD".into()],
            COMMIT_TIMEOUT,
        )
        .await?;
        if !ok {
            return Err(ApiError::conflict(
                "Could not find the worker branch's merge base",
            ));
        }
        String::from_utf8_lossy(&out).trim().to_owned()
    } else {
        "HEAD".to_owned()
    };
    let (out, _, ok) = run_git(
        &dir,
        vec![
            "diff".into(),
            "--no-ext-diff".into(),
            "--no-textconv".into(),
            base,
            "--".into(),
        ],
        COMMIT_TIMEOUT,
    )
    .await?;
    if !ok {
        return Err(ApiError::conflict("Could not read the worker's diff"));
    }
    let (untracked, _, ok) = run_git(
        &dir,
        vec![
            "ls-files".into(),
            "--others".into(),
            "--exclude-standard".into(),
        ],
        COMMIT_TIMEOUT,
    )
    .await?;
    let mut patch = String::from_utf8_lossy(&out).into_owned();
    if ok && !untracked.is_empty() {
        patch.push_str("\nUntracked paths (inspect with read-only tools if relevant):\n");
        patch.push_str(&String::from_utf8_lossy(&untracked));
    }
    Ok(patch)
}

const DIFF_PAGE: usize = 16_000;

pub fn diff_tool() -> Value {
    tool(
        "tendly_review_diff",
        "Read the worker's branch diff against its baseline, including tracked uncommitted changes. Read all pages by passing next_offset until it is null.",
        json!({"type":"object", "properties":{"offset":{"type":"integer","minimum":0,"description":"Byte offset from next_offset. Omit for the first page."}}}),
    )
}

pub async fn read_diff(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let Caller::Session(me) = caller else {
        return Err(ApiError::bad("Only a reviewer can read its ticket's diff"));
    };
    let worker = db(state, move |store| {
        if store.session_role(me)? != Some(AgentRole::Reviewer) {
            return Ok(None);
        }
        store
            .agent_parent(me)?
            .map(|id| store.get_session(id))
            .transpose()
            .map(Option::flatten)
    })
    .await?
    .ok_or_else(|| ApiError::bad("This reviewer has no worker"))?;
    let ticket = db(state, move |store| store.ticket_of_session(worker.id))
        .await?
        .ok_or_else(|| ApiError::missing("Ticket"))?;
    let patch = worker_diff(state, &worker, &ticket).await?;
    let offset = arguments
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let offset = usize::try_from(offset).map_err(|_| ApiError::bad("Invalid diff offset"))?;
    if !patch.is_char_boundary(offset) {
        return Err(ApiError::bad("Invalid diff offset"));
    }
    let mut end = patch.len().min(offset + DIFF_PAGE);
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    Ok(json!({"diff": &patch[offset..end], "next_offset": (end < patch.len()).then_some(end)}))
}

fn review_job(ticket: &Ticket, indices: &[usize], bytes: usize) -> (String, &'static str) {
    let (effort, budget) = match bytes {
        0..=4_000 => ("low", "make one focused pass over the diff"),
        4_001..=32_000 => ("medium", "read the whole diff and inspect relevant callers"),
        _ => (
            "high",
            "read the diff in pages and trace requirements and affected code paths",
        ),
    };
    let asked: Vec<String> = indices.iter().map(|i| format!("[{i}]")).collect();
    (
        format!(
            "Review ticket {key}: {title}\n\nRead the worker's diff ({bytes} bytes) with tendly_review_diff. For this review, {budget}. Use read-only tools. Check correctness, missing task requirements, safety and obvious regressions.\n\nThe task the worker was given:\n{task}\n\nIts acceptance conditions:\n{conditions}\nCall tendly_verdict for {asked}: pass, or blocking with a short summary and a list of concrete issues.",
            key = ticket.key,
            title = ticket.title,
            task = ticket.task.trim(),
            conditions = conditions_list(ticket),
            asked = asked.join(", "),
        ),
        effort,
    )
}

fn triage_job(ticket: &Ticket, index: usize) -> String {
    let condition = &ticket.acceptance[index];
    let AcceptanceCheck::Command { run } = &condition.check else {
        return String::new();
    };
    let ran = condition.run_as.as_deref().unwrap_or(run);
    let left = MAX_RERUNS.saturating_sub(condition.reruns);
    format!(
        "Triage a failed command on ticket {key}: {title}\n\nCondition [{index}] {label}: Tendly ran `{ran}` in this directory, in the worker's environment, and it failed.\nWhat it printed last:\n{output}\n\nIs this the environment (a tool not on PATH, dependencies not installed, a missing cache or build output) or a real failure of the work? For the environment: prepare it here without changing the code or committing, then call tendly_verdict with condition {index}, verdict environment (and a wrapped equivalent as command if the original cannot work as written); Tendly runs it again and reads the exit code. Reruns left this round: {left}. For a real failure: tendly_verdict with verdict real_failure and your analysis.",
        key = ticket.key,
        title = ticket.title,
        label = condition.label,
        output = condition.output.as_deref().unwrap_or("(nothing)"),
    )
}

async fn tell_brain(
    state: &AppState,
    ticket: &Ticket,
    failures: Vec<crate::scheduler::FailedCheckItem>,
) {
    let Ok((requirement, _)) = crate::orchestrator::load(state, ticket.requirement_id).await else {
        return;
    };
    crate::scheduler::notify_check_failures(crate::scheduler::CheckFailureNotice {
        id: 0,
        brain_session_id: requirement.brain_session_id,
        ticket_id: Some(ticket.id),
        key: Some(ticket.key.clone()),
        title: ticket.title.clone(),
        provider: Some(ticket.provider),
        failures,
    });
}

static DISPATCHING_REVIEWS: LazyLock<Mutex<HashSet<TicketId>>> = LazyLock::new(Mutex::default);

struct ReviewDispatch(TicketId);

impl ReviewDispatch {
    fn claim(ticket: TicketId) -> Option<Self> {
        DISPATCHING_REVIEWS
            .lock()
            .expect("review dispatch")
            .insert(ticket)
            .then(|| Self(ticket))
    }
}

impl Drop for ReviewDispatch {
    fn drop(&mut self) {
        DISPATCHING_REVIEWS
            .lock()
            .expect("review dispatch")
            .remove(&self.0);
    }
}

/// The worker reported ready (or the person asked to check again): hand the
/// ticket's unmet review conditions to its reviewer.
pub async fn review(state: &AppState, ticket_id: TicketId) {
    dispatch_review(state, ticket_id, false).await;
}

fn waiting_for_reviewer(condition: &tendly_domain::Acceptance) -> bool {
    condition.check == AcceptanceCheck::Review
        && !condition.met
        && !condition.manual
        && condition.status == AcceptanceStatus::Pending
        && condition
            .output
            .as_deref()
            .is_some_and(|output| output.starts_with(REVIEW_UNAVAILABLE))
        && condition
            .checked_at
            .is_none_or(|at| Utc::now() - at >= chrono::Duration::seconds(30))
}

fn legacy_skipped(condition: &tendly_domain::Acceptance) -> bool {
    condition.check == AcceptanceCheck::Review
        && !condition.manual
        && condition.status == AcceptanceStatus::Skipped
}

pub async fn retry_reviews(state: &AppState) -> Result<(), ApiError> {
    let tickets = db(state, |store| store.tickets_in_stage(TicketStage::Review)).await?;
    for ticket in tickets {
        if ticket
            .acceptance
            .iter()
            .any(|c| waiting_for_reviewer(c) || legacy_skipped(c))
        {
            dispatch_review(state, ticket.id, true).await;
        } else {
            recover_failed_review(state, &ticket).await;
        }
    }
    Ok(())
}

const REVIEW_TURN_FAILED: &str = "Reviewer turn failed";

fn is_running_review(condition: &tendly_domain::Acceptance) -> bool {
    condition.check == AcceptanceCheck::Review
        && !condition.met
        && !condition.manual
        && condition.status == AcceptanceStatus::Running
}

async fn recover_failed_review(state: &AppState, ticket: &Ticket) {
    if !ticket.acceptance.iter().any(is_running_review) {
        return;
    }
    let Some(_dispatch) = ReviewDispatch::claim(ticket.id) else {
        return;
    };
    let Ok(ticket) = crate::orchestrator::ticket_record(state, ticket.id).await else {
        return;
    };
    if ticket.stage != TicketStage::Review {
        return;
    }
    let indices: Vec<usize> = ticket
        .acceptance
        .iter()
        .enumerate()
        .filter(|(_, c)| is_running_review(c))
        .map(|(index, _)| index)
        .collect();
    if indices.is_empty() {
        return;
    }
    let Some(id) = session_of(state, &ticket, AgentRole::Reviewer).await else {
        return unavailable(state, &ticket, &indices, "the assigned reviewer is gone").await;
    };
    // A queued recheck has not had its turn yet.
    if queue(|all| all.contains_key(&id)) {
        return;
    }
    let live = crate::agent::live(state, id);
    if live && !state.chats.get(id).is_some_and(|chat| chat.idle()) {
        return;
    }
    let Ok(page) = db(state, move |store| store.conversation_page(id, None, 50)).await else {
        return;
    };
    let events = page.events.iter().rev();
    let failed = events
        .clone()
        .find(|event| event["type"] == "turn")
        .is_some_and(|event| {
            let at = event["recorded_at"]
                .as_str()
                .and_then(|at| at.parse::<chrono::DateTime<Utc>>().ok());
            event["status"] == "failed"
                && indices.iter().any(|&index| {
                    ticket.acceptance[index]
                        .checked_at
                        .is_none_or(|start| at.is_some_and(|at| at >= start))
                })
        });
    if live && !failed {
        return;
    }
    let error = events
        .take_while(|event| !(event["type"] == "turn" && event["status"] == "running"))
        .find_map(|event| {
            (event["type"] == "error")
                .then(|| event["message"].as_str())
                .flatten()
        })
        .unwrap_or(if failed {
            "the client reported a failed turn"
        } else {
            "the client stopped"
        });
    let label = db(state, move |store| store.get_session(id))
        .await
        .ok()
        .flatten()
        .and_then(|session| session.endpoint_snapshot.map(|profile| profile.name))
        .unwrap_or_else(|| id.to_string());
    unavailable(
        state,
        &ticket,
        &indices,
        &format!(
            "{REVIEW_TURN_FAILED} on {label}: {}",
            clip(error, ISSUE_LIMIT)
        ),
    )
    .await;
    if live {
        let _ = state.chats.stop(id).await;
    }
}

async fn dispatch_review(state: &AppState, ticket_id: TicketId, retry: bool) {
    let Some(_dispatch) = ReviewDispatch::claim(ticket_id) else {
        return;
    };
    let Ok(mut ticket) = crate::orchestrator::ticket_record(state, ticket_id).await else {
        return;
    };
    if ticket.stage != TicketStage::Review {
        return;
    }
    if ticket.acceptance.iter().any(legacy_skipped) {
        let _change = CHANGES.lock().await;
        let Ok(mut current) = crate::orchestrator::ticket_record(state, ticket_id).await else {
            return;
        };
        if current.stage != TicketStage::Review {
            return;
        }
        for condition in current.acceptance.iter_mut().filter(|c| legacy_skipped(c)) {
            condition.met = false;
            condition.met_at = None;
            condition.status = AcceptanceStatus::Pending;
            condition.checked_at = None;
            condition.output = Some(format!("{REVIEW_UNAVAILABLE}previous dispatch was skipped"));
        }
        let Ok(saved) = crate::orchestrator::save_ticket(state, current).await else {
            return;
        };
        ticket = saved;
    }
    let indices: Vec<usize> = ticket
        .acceptance
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            if retry {
                waiting_for_reviewer(c)
            } else {
                c.check == AcceptanceCheck::Review && !c.met && !c.manual
            }
        })
        .map(|(index, _)| index)
        .collect();
    if indices.is_empty() {
        return;
    }
    let worker = match worker_of(state, &ticket).await {
        Ok(worker) => worker,
        Err(reason) => return unavailable(state, &ticket, &indices, &reason).await,
    };
    let (mut endpoints, mut reasons) = match review_endpoints(state, &worker).await {
        Ok(result) => result,
        Err(reason) => return unavailable(state, &ticket, &indices, &reason).await,
    };
    if endpoints.is_empty() {
        if reasons.is_empty() {
            reasons.push("no agent endpoint profiles are configured".into());
        }
        return unavailable(state, &ticket, &indices, &reasons.join("\n")).await;
    }
    let patch = match worker_diff(state, &worker, &ticket).await {
        Ok(patch) => patch,
        Err(error) => return unavailable(state, &ticket, &indices, &error.message).await,
    };
    let (job, effort) = review_job(&ticket, &indices, patch.len());
    remember(state, &ticket, &indices).await;
    let existing = match session_of(state, &ticket, AgentRole::Reviewer).await {
        Some(id) => db(state, move |store| store.get_session(id))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    // A provider may accept the conversation and fail only on the first
    // model request. Try other endpoints before doing that again.
    if retry
        && indices.iter().any(|&index| {
            ticket.acceptance[index]
                .output
                .as_deref()
                .is_some_and(|output| {
                    output.starts_with(&format!("{REVIEW_UNAVAILABLE}{REVIEW_TURN_FAILED}"))
                })
        })
        && let Some(previous) = existing
            .as_ref()
            .and_then(|session| session.endpoint_profile_id)
    {
        endpoints.sort_by_key(|(endpoint, _)| endpoint.1 == previous);
    }
    let dispatched_at = Utc::now();
    for (endpoint, label) in endpoints {
        let reuse = existing.as_ref().filter(|session| {
            crate::agent::live(state, session.id)
                && session.endpoint_profile_id == Some(endpoint.1)
                && session
                    .endpoint_snapshot
                    .as_ref()
                    .is_some_and(|profile| profile.effort.as_deref() == Some(effort))
        });
        let result = if let Some(session) = reuse {
            send(state, session.id, job.clone()).await;
            Ok(session.id)
        } else {
            let load = state.chats.load();
            if load.running >= load.limit {
                reasons.push(format!(
                    "native chat slots are full ({}/{} running: {})",
                    load.running,
                    load.limit,
                    load.detail()
                ));
                break;
            }
            launch(
                state,
                &ticket,
                &worker,
                endpoint,
                AgentRole::Reviewer,
                job.clone(),
                Some(effort.into()),
            )
            .await
        };
        match result {
            Ok(verifier) => {
                let _change = CHANGES.lock().await;
                if let Ok(Some(mut current)) = db(state, move |store| store.ticket(ticket_id)).await
                    && current.stage == TicketStage::Review
                {
                    for index in &indices {
                        if let Some(condition) = current.acceptance.get_mut(*index)
                            && !condition.met
                            && !condition.manual
                            && condition.checked_at == ticket.acceptance[*index].checked_at
                        {
                            condition.status = AcceptanceStatus::Running;
                            condition.checked_at = Some(dispatched_at);
                            condition.output =
                                Some(format!("Under review by the verifier ({verifier})."));
                        }
                    }
                    let _ = crate::orchestrator::save_ticket(state, current).await;
                }
                return;
            }
            Err(reason) => reasons.push(format!("{label}: could not start: {reason}")),
        }
    }
    snapshots(|all| {
        for index in &indices {
            all.remove(&(ticket_id, *index));
        }
    });
    unavailable(state, &ticket, &indices, &reasons.join("\n")).await;
}

pub(crate) const REVIEW_UNAVAILABLE: &str = "No verifier could review this: ";

/// Record an unavailable review in the ledger and tell the brain. The
/// person can still decide the condition manually.
async fn unavailable(state: &AppState, ticket: &Ticket, indices: &[usize], reason: &str) {
    let ticket_id = ticket.id;
    let mut failures = Vec::new();
    {
        let _change = CHANGES.lock().await;
        if let Ok(Some(mut current)) = db(state, move |store| store.ticket(ticket_id)).await
            && current.stage == TicketStage::Review
        {
            let output = format!("{REVIEW_UNAVAILABLE}{reason}");
            for index in indices {
                if let Some(condition) = current.acceptance.get_mut(*index)
                    && !condition.met
                    && !condition.manual
                    && condition.checked_at == ticket.acceptance[*index].checked_at
                {
                    let changed = condition.output.as_deref() != Some(&output);
                    condition.status = AcceptanceStatus::Pending;
                    condition.checked_at = Some(Utc::now());
                    condition.output = Some(output.clone());
                    if changed {
                        let mut item = crate::orchestrator::failed_item(condition);
                        item.analysis = Some("Tendly will retry the review automatically.".into());
                        failures.push(item);
                    }
                }
            }
            let _ = crate::orchestrator::save_ticket(state, current).await;
        }
    }
    if !failures.is_empty() {
        tell_brain(state, ticket, failures).await;
    }
}

/// Commands of a ticket failed: hand them to its verifier to triage. Returns
/// what it could not take, for the caller to report as it stands.
pub async fn triage(
    state: &AppState,
    ticket_id: TicketId,
    indices: &[usize],
) -> Vec<crate::scheduler::FailedCheckItem> {
    let Ok(Some(ticket)) = db(state, move |store| store.ticket(ticket_id)).await else {
        return Vec::new();
    };
    let indices: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|index| {
            ticket.acceptance.get(*index).is_some_and(|c| {
                matches!(c.check, AcceptanceCheck::Command { .. })
                    && !c.met
                    && !c.manual
                    && c.status == AcceptanceStatus::Failed
            })
        })
        .collect();
    if indices.is_empty() {
        return Vec::new();
    }
    let job = indices
        .iter()
        .map(|index| triage_job(&ticket, *index))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    remember(state, &ticket, &indices).await;
    match hand(state, &ticket, job).await {
        Ok(_) => Vec::new(),
        Err(reason) => indices
            .iter()
            .map(|index| {
                let mut item = crate::orchestrator::failed_item(&ticket.acceptance[*index]);
                item.analysis = Some(format!("No verifier could triage this: {reason}."));
                item
            })
            .collect(),
    }
}

/// A rerun the verifier asked for failed again: back to it while reruns are
/// left. An exhausted environment failure stays visible on the condition.
pub async fn rerun_failed(state: &AppState, ticket_id: TicketId, index: usize) {
    let Ok(Some(ticket)) = db(state, move |store| store.ticket(ticket_id)).await else {
        return;
    };
    let Some(condition) = ticket.acceptance.get(index) else {
        return;
    };
    if condition.reruns < MAX_RERUNS {
        remember(state, &ticket, &[index]).await;
        let job = format!(
            "The rerun you asked for failed again.\n\n{}",
            triage_job(&ticket, index)
        );
        let _ = hand(state, &ticket, job).await;
    }
}

// ---------------------------------------------------------------------------
// The tool.

/// An equivalent command is the original with a wrapper before it, and
/// nothing else: a wrapper that only changes how the command is found or
/// with what variables, never whether its exit code counts.
fn equivalent(original: &str, proposed: &str) -> Result<String, ApiError> {
    let (original, proposed) = (original.trim(), proposed.trim());
    let refuse = |why: &str| {
        Err(ApiError::bad(format!(
            "command must be `{original}` with a wrapper before it (corepack, npx, env NAME=value, uv run, poetry run, pipenv run, bundle exec, mise exec --): {why}"
        )))
    };
    if proposed.len() > COMMAND_LIMIT {
        return refuse("it is too long");
    }
    let Some(prefix) = proposed.strip_suffix(original) else {
        return refuse("it does not end with the original command");
    };
    if !prefix.is_empty() && !prefix.ends_with(char::is_whitespace) {
        return refuse("the wrapper must be separated from the command by a space");
    }
    let mut words: Vec<&str> = prefix.split_whitespace().collect();
    if words.is_empty() {
        return refuse("there is no wrapper");
    }
    let safe = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./:@=+,%".contains(c))
    };
    if !words.iter().all(|word| safe(word)) {
        return refuse("the wrapper may hold no quotes, expansions or shell operators");
    }
    if words.first() == Some(&"env") {
        words.remove(0);
    }
    while words.first().is_some_and(|word| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    }) {
        words.remove(0);
    }
    let rest = words.join(" ");
    let wrappers = [
        "",
        "corepack",
        "npx",
        "npx --yes",
        "uv run",
        "poetry run",
        "pipenv run",
        "bundle exec",
        "mise exec --",
    ];
    if !wrappers.contains(&rest.as_str()) {
        return refuse(&format!("`{rest}` is not a wrapper Tendly accepts"));
    }
    Ok(proposed.to_owned())
}

fn issues_of(arguments: &Value) -> Result<Vec<String>, ApiError> {
    let Some(list) = arguments.get("issues") else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| ApiError::bad("issues is a list of strings"))?;
    if list.len() > ISSUES_LIMIT {
        return Err(ApiError::bad(format!("At most {ISSUES_LIMIT} issues")));
    }
    list.iter()
        .map(|issue| {
            issue
                .as_str()
                .map(|issue| clip(issue.trim(), ISSUE_LIMIT))
                .filter(|issue| !issue.is_empty())
                .ok_or_else(|| ApiError::bad("Each issue is a non-empty string"))
        })
        .collect()
}

pub async fn call(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let Caller::Session(me) = caller else {
        return Err(ApiError::bad("Only a verifier session can give a verdict"));
    };
    let role = db(state, move |store| store.session_role(me)).await?;
    if !matches!(role, Some(AgentRole::Verifier | AgentRole::Reviewer)) {
        return Err(ApiError::bad("Only a verifier session can give a verdict"));
    }
    let worker = db(state, move |store| store.agent_parent(me))
        .await?
        .ok_or_else(|| ApiError::bad("This verifier has no ticket"))?;
    let ticket = db(state, move |store| store.ticket_of_session(worker))
        .await?
        .ok_or_else(|| ApiError::bad("This verifier has no ticket"))?;
    let index = arguments
        .get("condition")
        .and_then(Value::as_u64)
        .ok_or_else(|| ApiError::bad("condition is the condition's number"))?
        as usize;
    let verdict = text(arguments, "verdict")
        .and_then(Verdict::parse)
        .ok_or_else(|| {
            ApiError::bad("verdict must be pass, blocking, environment or real_failure")
        })?;
    let summary = text(arguments, "summary")
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .ok_or_else(|| ApiError::bad("summary is required"))?;
    if summary.chars().count() > SUMMARY_LIMIT {
        return Err(ApiError::bad(format!(
            "summary is longer than {SUMMARY_LIMIT} characters"
        )));
    }
    let issues = issues_of(arguments)?;
    let rerun = arguments
        .get("rerun")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let command = text(arguments, "command");

    let condition = ticket
        .acceptance
        .get(index)
        .ok_or_else(|| ApiError::missing("Condition"))?;
    if role == Some(AgentRole::Reviewer) && condition.check != AcceptanceCheck::Review {
        return Err(ApiError::bad(
            "A reviewer can only judge a review condition",
        ));
    }
    if condition.check == AcceptanceCheck::Review
        && session_of(state, &ticket, AgentRole::Reviewer).await != Some(me)
    {
        return Err(ApiError::conflict(
            "This review is assigned to another session",
        ));
    }
    match (&condition.check, verdict) {
        (AcceptanceCheck::Review, Verdict::Pass | Verdict::Blocking) => {}
        (AcceptanceCheck::Review, _) => {
            return Err(ApiError::bad("A review's verdict is pass or blocking"));
        }
        (AcceptanceCheck::Command { .. }, Verdict::Pass | Verdict::Blocking) => {
            return Err(ApiError::bad(
                "Only Tendly decides whether a command passes: it runs the command and reads its exit code. Give environment (Tendly runs it again) or real_failure.",
            ));
        }
        (AcceptanceCheck::Command { .. }, _) => {}
        _ => {
            return Err(ApiError::bad(
                "Only review and failed command conditions are yours to judge",
            ));
        }
    }
    if verdict == Verdict::Blocking && issues.is_empty() {
        return Err(ApiError::bad("A blocking verdict lists its issues"));
    }
    if command.is_some() && verdict != Verdict::Environment {
        return Err(ApiError::bad("command goes with verdict environment"));
    }
    if matches!(
        verdict,
        Verdict::Pass | Verdict::Blocking | Verdict::Environment
    ) {
        unchanged(state, &ticket, index).await?;
    }

    let note = VerifierNote {
        session_id: me,
        verdict,
        summary: summary.to_owned(),
        issues,
        at: Utc::now(),
    };
    let ticket_id = ticket.id;
    let (saved, rerun_now) = {
        let _change = CHANGES.lock().await;
        let mut current = crate::orchestrator::ticket_record(state, ticket_id).await?;
        if current.stage != TicketStage::Review {
            return Err(ApiError::conflict(format!(
                "Ticket {} is no longer waiting for acceptance",
                current.key
            )));
        }
        let condition = current
            .acceptance
            .get_mut(index)
            .ok_or_else(|| ApiError::missing("Condition"))?;
        if condition.status == AcceptanceStatus::Skipped {
            return Err(ApiError::conflict("This review was skipped"));
        }
        if condition.manual {
            return Err(ApiError::conflict(
                "The person already decided this condition",
            ));
        }
        let now = Utc::now();
        let mut rerun_now = false;
        match verdict {
            Verdict::Pass => {
                condition.met = true;
                condition.met_at = Some(now);
                condition.status = AcceptanceStatus::Passed;
                condition.judged_by = Some(Judge::Verifier);
                condition.output = None;
            }
            Verdict::Blocking => {
                condition.met = false;
                condition.met_at = None;
                condition.status = AcceptanceStatus::Failed;
                condition.judged_by = Some(Judge::Verifier);
                let mut output = summary.to_owned();
                for issue in &note.issues {
                    output.push_str(&format!("\n- {issue}"));
                }
                condition.output = Some(output);
            }
            Verdict::Environment | Verdict::RealFailure => {
                if condition.met || condition.status != AcceptanceStatus::Failed {
                    return Err(ApiError::conflict(
                        "Tendly has not seen this command fail; there is nothing to triage",
                    ));
                }
                if verdict == Verdict::Environment && rerun {
                    if condition.reruns >= MAX_RERUNS {
                        return Err(ApiError::conflict(format!(
                            "No reruns left this round ({MAX_RERUNS}); give real_failure, or rerun false to leave it to the person"
                        )));
                    }
                    if let (Some(proposed), AcceptanceCheck::Command { run }) =
                        (command, &condition.check)
                    {
                        condition.run_as = Some(equivalent(run, proposed)?);
                    }
                    condition.reruns += 1;
                    rerun_now = true;
                } else if let (Some(proposed), AcceptanceCheck::Command { run }) =
                    (command, &condition.check)
                {
                    condition.run_as = Some(equivalent(run, proposed)?);
                }
            }
        }
        condition.checked_at = Some(now);
        condition.verifier = Some(note);
        let saved = crate::orchestrator::save_ticket(state, current).await?;
        (saved, rerun_now)
    };
    let condition = &saved.acceptance[index];
    let answer = match verdict {
        Verdict::Pass => {
            snapshots(|all| all.remove(&(ticket_id, index)));
            crate::orchestrator::condition_met(state, saved.clone()).await?;
            json!({ "recorded": "pass", "next": "Recorded. Nothing more is needed for this condition." })
        }
        Verdict::Blocking => {
            snapshots(|all| all.remove(&(ticket_id, index)));
            tell_brain(
                state,
                &saved,
                vec![crate::orchestrator::failed_item(condition)],
            )
            .await;
            json!({ "recorded": "blocking", "next": "Recorded; the coordinating session and the person are told." })
        }
        Verdict::Environment if rerun_now => {
            if let Err(error) = crate::orchestrator::rerun_command(state, ticket_id, index).await {
                let _change = CHANGES.lock().await;
                if let Ok(mut current) = crate::orchestrator::ticket_record(state, ticket_id).await
                    && let Some(condition) = current.acceptance.get_mut(index)
                {
                    condition.reruns = condition.reruns.saturating_sub(1);
                    let _ = crate::orchestrator::save_ticket(state, current).await;
                }
                return Err(error);
            }
            json!({
                "recorded": "environment",
                "rerun": true,
                "run": condition.run_as.clone().or_else(|| match &condition.check {
                    AcceptanceCheck::Command { run } => Some(run.clone()),
                    _ => None,
                }),
                "reruns_left": MAX_RERUNS - condition.reruns,
                "next": "Tendly runs it again and reads its exit code. You hear back only if it fails again; end your turn.",
            })
        }
        Verdict::Environment => {
            snapshots(|all| all.remove(&(ticket_id, index)));
            json!({ "recorded": "environment", "next": "Recorded on the acceptance condition for the person." })
        }
        Verdict::RealFailure => {
            snapshots(|all| all.remove(&(ticket_id, index)));
            tell_brain(
                state,
                &saved,
                vec![crate::orchestrator::failed_item(condition)],
            )
            .await;
            json!({ "recorded": verdict.as_str(), "next": "Recorded; the coordinating session is told with your analysis." })
        }
    };
    crate::scheduler::wake();
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewers_prefer_another_client_then_pi_or_gemini() {
        use ProviderKind::*;
        assert!(reviewer_priority(ClaudeCode, Pi) < reviewer_priority(ClaudeCode, Codex));
        assert!(reviewer_priority(Codex, Gemini) < reviewer_priority(Codex, ClaudeCode));
        assert!(reviewer_priority(Pi, Codex) < reviewer_priority(Pi, Pi));
    }

    #[test]
    fn an_equivalent_command_only_wraps_the_original() {
        assert!(equivalent("pnpm test", "corepack pnpm test").is_ok());
        assert!(equivalent("pnpm test", "env CI=1 corepack pnpm test").is_ok());
        assert!(
            equivalent(
                "pnpm test",
                "COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack pnpm test"
            )
            .is_ok()
        );
        assert!(equivalent("pytest -q", "uv run pytest -q").is_ok());
        assert!(equivalent("pnpm test", "pnpm test").is_err(), "no wrapper");
        assert!(equivalent("pnpm test", "echo pnpm test").is_err());
        assert!(equivalent("pnpm test", "true; pnpm test").is_err());
        assert!(equivalent("pnpm test", "true || pnpm test").is_err());
        assert!(equivalent("pnpm test", "corepack pnpm test || true").is_err());
        assert!(equivalent("pnpm test", "X=$(true) pnpm test").is_err());
        assert!(equivalent("pnpm test", "corepackpnpm test").is_err());
    }
}
