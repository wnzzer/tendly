//! The reviewer: a session that judges a ticket's `review` condition
//! (docs/super-agent.md). Once the worker reports ready, the read-only
//! reviewer reads the branch's diff against its base, the task and its
//! conditions, and says `pass` or `blocking` with the problems. Unavailable
//! reviews remain pending.
//!
//! A failed `command` is not judged here: Tendly reads its exit code, and a
//! failure goes to the brain with what it printed.
//!
//! The reviewer works in the worker's checkout as its child session. It prefers
//! another client and can fall back to another endpoint on the same client.

use crate::agent::{Caller, text, tool};
use crate::endpoint_routing::{Pool, Start, Waiting};
use crate::orchestrator::CHANGES;
use crate::slots::{Holder, Work};
use crate::{ApiError, AppState, db};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tendly_domain::{
    Acceptance, AcceptanceCheck, AcceptanceStatus, AgentReport, AgentRole, Deliverable,
    EndpointProfile, Judge, ProviderKind, ReportState, ReviewBudgetUsage, ReviewEndpointRetry,
    ReviewFailure, ReviewFailureKind, ReviewRound, RiskTier, Session, SessionId, StallKind, Ticket,
    TicketId, TicketStage, Verdict, VerifierNote,
};
use tokio::sync::Notify;
use uuid::Uuid;

const SUMMARY_LIMIT: usize = 1_000;
const ISSUES_LIMIT: usize = 50;
const ISSUE_LIMIT: usize = 2_000;

/// What the checkout looked like when a job was handed out, by ticket and
/// condition: a verdict on code that changed meanwhile is refused.
mod repair;
pub(crate) use repair::{head_to_deliver, preserve_after_delivery, worker_reported};
pub(crate) use repair::{repair_due, repair_message};

static SNAPSHOTS: Mutex<Option<HashMap<(TicketId, usize), u64>>> = Mutex::new(None);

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
        "Give your review's conclusion on one acceptance condition of the ticket you verify: pass, or blocking with the problems.",
        json!({
            "type": "object",
            "properties": {
                "condition": { "type": "integer", "minimum": 0, "description": "The condition's number, as the job message gives it." },
                "review_round": { "type": "string", "description": "Copy the review_round UUID from the current job message." },
                "verdict": { "type": "string", "enum": ["pass", "blocking"] },
                "summary": { "type": "string", "description": "A sentence or two: what you found." },
                "suggestions": { "type": "array", "items": { "type": "string" }, "description": "Non-blocking review findings." },
                "issues": { "type": "array", "items": { "type": "string" }, "description": "With blocking: each problem, with file and line where you can." },
                "limited": { "type": "boolean", "description": "Set true if the review stopped at the tool-call or time budget limit and is a limited conclusion." },
                "uncovered": { "type": "array", "items": { "type": "string" }, "description": "With limited: areas, files, or checks that were not covered within budget." }
            },
            "required": ["condition", "verdict", "summary"],
            "additionalProperties": false
        }),
    )
}

const REVIEW_RETRY_DELAY: TimeDelta = TimeDelta::seconds(30);
const REVIEW_ENDPOINT_FAILURE_LIMIT: u8 = 4;

/// The higher of a reviewer's effort for the diff size and the least its
/// tier allows.
fn at_least(effort: &'static str, least: Option<&'static str>) -> &'static str {
    let rank = |level: &str| {
        crate::providers::EFFORT_LEVELS
            .iter()
            .position(|known| *known == level)
            .unwrap_or(0)
    };
    match least {
        Some(least) if rank(least) > rank(effort) => least,
        _ => effort,
    }
}

fn uses_worker_endpoint(worker: &Session, profile: &EndpointProfile) -> bool {
    worker.endpoint_profile_id == Some(profile.id) && worker.provider == profile.provider
}

async fn review_endpoint_eligible(
    state: &AppState,
    profile: &EndpointProfile,
    settings: &crate::scheduler::Settings,
    pool: &crate::endpoint_routing::Pool,
    refresh: bool,
) -> Result<(), String> {
    match crate::endpoint_routing::eligibility(state, pool, profile, settings, None, refresh).await
    {
        Ok(None) => Ok(()),
        Ok(Some(reason)) => Err(reason),
        Err(error) => Err(error.message),
    }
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

async fn checkout_head(state: &AppState, ticket: &Ticket, worker: &Session) -> Option<String> {
    let dir = crate::checkouts::work_cwd(state, ticket, worker)
        .await
        .ok()?;
    crate::workspace_io::valid_rev(&dir, "HEAD").await.ok()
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
        crate::session_routes::forget_session(state, id);
    }
    let started = started.map_err(|error| error.message)?;
    started["started"]["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| "a started verifier without an id".to_owned())
}

// ---------------------------------------------------------------------------
// What the checkout looked like.

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

/// HEAD, tracked changes and untracked files of a checkout, hashed; `None`
/// outside Git.
async fn snapshot_of(dir: &std::path::Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for args in [
        &["rev-parse", "HEAD"][..],
        &["diff", "--no-ext-diff", "--no-textconv", "HEAD", "--binary"],
        &["ls-files", "--others", "--exclude-standard"],
    ] {
        let output = tokio::process::Command::new("git")
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .kill_on_drop(true)
            .output()
            .await
            .ok()
            .filter(|output| output.status.success())?;
        output.stdout.hash(&mut hasher);
    }
    Some(hasher.finish())
}

async fn snapshot(
    state: &AppState,
    ticket: &Ticket,
) -> Result<Option<u64>, tokio::time::error::Elapsed> {
    tokio::time::timeout(SNAPSHOT_TIMEOUT, async {
        #[cfg(test)]
        if let Ok((entered, resume)) = test_dispatch::SNAPSHOT.try_with(Clone::clone) {
            entered.notify_one();
            resume.notified().await;
        }
        let worker = worker_of(state, ticket).await.ok()?;
        let dir = crate::checkouts::work_cwd(state, ticket, &worker)
            .await
            .ok()?;
        snapshot_of(&dir).await
    })
    .await
}

async fn remember(state: &AppState, ticket: &Ticket, indices: &[usize]) {
    let Ok(Some(taken)) = snapshot(state, ticket).await else {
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
        .map_err(|_| ApiError {
            status: axum::http::StatusCode::GATEWAY_TIMEOUT,
            message: "The worktree snapshot timed out. Retry the same verdict.".into(),
        })?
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
    if ticket.review_base.is_some() || ticket.deliverable != Deliverable::Code {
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

/// The commit a ticket's work is compared with: the worker's starting
/// commit, or where its branch left its base.
async fn review_base(
    dir: &std::path::Path,
    worker: &Session,
    ticket: &Ticket,
) -> Result<String, ApiError> {
    use crate::workspace_io::{COMMIT_TIMEOUT, run_git, valid_rev};
    if let Some(base) = &ticket.review_base {
        return Ok(base.clone());
    }
    let Some(base) = worker.checkout_base.as_deref() else {
        return Ok("HEAD".to_owned());
    };
    let base = valid_rev(dir, base).await?;
    let (out, _, ok) = run_git(
        dir,
        vec!["merge-base".into(), base, "HEAD".into()],
        COMMIT_TIMEOUT,
    )
    .await?;
    if !ok {
        return Err(ApiError::conflict(
            "Could not find the worker branch's merge base",
        ));
    }
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// The paths in the worker's committed range, including both sides of a rename.
pub(crate) async fn changed_paths(
    state: &AppState,
    ticket: &Ticket,
) -> Result<Vec<String>, ApiError> {
    use crate::workspace_io::{COMMIT_TIMEOUT, run_git};
    let worker = worker_of(state, ticket).await.map_err(ApiError::conflict)?;
    let dir = crate::checkouts::work_cwd(state, ticket, &worker).await?;
    let base = review_base(&dir, &worker, ticket).await?;
    let (out, _, ok) = run_git(
        &dir,
        vec![
            "diff".into(),
            "--name-only".into(),
            "-z".into(),
            "--no-renames".into(),
            base,
            "HEAD".into(),
            "--".into(),
        ],
        COMMIT_TIMEOUT,
    )
    .await?;
    if !ok {
        return Err(ApiError::conflict("Could not list the worker's changes"));
    }
    Ok(String::from_utf8_lossy(&out)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect())
}

async fn worker_diff(
    state: &AppState,
    worker: &Session,
    ticket: &Ticket,
    incremental_base: Option<&str>,
) -> Result<String, ApiError> {
    use crate::workspace_io::{COMMIT_TIMEOUT, run_git, valid_rev};

    let dir = crate::checkouts::work_cwd(state, ticket, worker).await?;
    let base = if let Some(base) = incremental_base {
        valid_rev(&dir, base).await?
    } else {
        review_base(&dir, worker, ticket).await?
    };
    let delivery = delivery_head(ticket);
    let mut args = vec![
        "diff".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        base,
    ];
    if let Some(head) = delivery {
        args.push(head.into());
    } else if incremental_base.is_some() {
        args.push("HEAD".into());
    }
    args.push("--".into());
    let (out, _, ok) = run_git(&dir, args, COMMIT_TIMEOUT).await?;
    if !ok {
        return Err(ApiError::conflict("Could not read the worker's diff"));
    }
    if delivery.is_some() || incremental_base.is_some() {
        return Ok(String::from_utf8_lossy(&out).into_owned());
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
        "Read the full review diff, or pass condition to read that condition's incremental diff. Follow next_offset until it is null.",
        json!({"type":"object", "properties":{"offset":{"type":"integer","minimum":0,"description":"Byte offset from next_offset. Omit for the first page."},"condition":{"type":"integer","minimum":0,"description":"Review condition number for the incremental diff."}}}),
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
    if is_budget_limit_reached(me) {
        return Err(ApiError::conflict(
            "Review tool-call budget reached. Stop reading diffs and call tendly_verdict immediately (you may set limited: true and list uncovered areas in uncovered).",
        ));
    }
    let base = if let Some(index) = arguments.get("condition") {
        let condition = index
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| ticket.acceptance.get(index))
            .filter(|condition| condition.check == AcceptanceCheck::Review)
            .ok_or_else(|| ApiError::bad("condition must be a review condition number"))?;
        condition
            .review_retry
            .as_ref()
            .and_then(|retry| retry.reviewed_head.as_deref())
    } else {
        None
    };
    let patch = worker_diff(state, &worker, &ticket, base).await?;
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

#[derive(Clone, Debug)]
pub(super) struct ConstituentInfo {
    pub(super) key: String,
    pub(super) title: String,
    pub(super) tier: RiskTier,
    pub(super) review_note: &'static str,
    pub(super) branch: Option<String>,
    pub(super) commits: Vec<String>,
    pub(super) files: Vec<String>,
}

/// Gather commit and path information for each code constituent in an
/// integration ticket's `depends_on`.
pub(super) async fn integration_constituents(
    state: &AppState,
    ticket: &Ticket,
) -> Vec<ConstituentInfo> {
    use crate::workspace_io::{COMMIT_TIMEOUT, run_git, valid_rev};
    if !ticket.integration || ticket.depends_on.is_empty() {
        return Vec::new();
    }
    let deps = ticket.depends_on.clone();
    let tickets = db(state, move |store| {
        let mut out = Vec::new();
        for id in deps {
            if let Some(dep) = store.ticket(id)? {
                out.push(dep);
            }
        }
        Ok(out)
    })
    .await
    .unwrap_or_default();

    let mut items = Vec::new();
    for dep in tickets {
        if dep.deliverable != Deliverable::Code {
            continue;
        }
        let session = match dep.session_id {
            Some(id) => db(state, move |store| store.get_session(id))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        let branch = session.as_ref().and_then(|s| s.checkout_branch.clone());
        let delivery = dep.acceptance.iter().find_map(|c| {
            c.review_retry
                .as_ref()?
                .delivery_head
                .clone()
                .or_else(|| c.review_retry.as_ref()?.reviewed_head.clone())
        });
        let dir = session
            .as_ref()
            .and_then(|s| s.checkout_path.as_deref())
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_dir());
        let repo_root = crate::root(state, dep.workspace_id).await.ok();
        let git_dir = dir.or(repo_root);

        let mut commits = Vec::new();
        let mut files: Vec<String> = dep.scope.clone();
        if let Some(dir) = git_dir.as_deref() {
            let head_ref = if let Some(head) = delivery {
                Some(head)
            } else if session
                .as_ref()
                .and_then(|s| s.checkout_path.as_deref())
                .is_some_and(|p| std::path::Path::new(p).is_dir())
            {
                valid_rev(dir, "HEAD").await.ok()
            } else if let Some(branch) = branch.as_deref() {
                valid_rev(dir, branch).await.ok()
            } else {
                None
            };
            if let Some(head) = head_ref {
                let base = match dep.review_base.as_deref() {
                    Some(base) => valid_rev(dir, base).await.ok(),
                    None => match session.as_ref().and_then(|s| s.checkout_base.as_deref()) {
                        Some(base) => valid_rev(dir, base).await.ok(),
                        None => None,
                    },
                };
                if let Some(base) = base.as_deref() {
                    let range = format!("{base}..{head}");
                    if let Ok((out, _, true)) = run_git(
                        dir,
                        vec![
                            "log".into(),
                            "--oneline".into(),
                            "--no-decorate".into(),
                            "-n".into(),
                            "20".into(),
                            range,
                        ],
                        COMMIT_TIMEOUT,
                    )
                    .await
                    {
                        commits = String::from_utf8_lossy(&out)
                            .lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(str::to_owned)
                            .collect();
                    }
                    if let Ok((out, _, true)) = run_git(
                        dir,
                        vec![
                            "diff".into(),
                            "--name-only".into(),
                            "--no-renames".into(),
                            base.into(),
                            head.clone(),
                            "--".into(),
                        ],
                        COMMIT_TIMEOUT,
                    )
                    .await
                    {
                        for path in String::from_utf8_lossy(&out)
                            .lines()
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                        {
                            if !files.iter().any(|existing| existing == path) {
                                files.push(path.to_owned());
                            }
                        }
                    }
                } else if let Ok((out, _, true)) = run_git(
                    dir,
                    vec![
                        "log".into(),
                        "--oneline".into(),
                        "--no-decorate".into(),
                        "-n".into(),
                        "5".into(),
                        head,
                    ],
                    COMMIT_TIMEOUT,
                )
                .await
                {
                    commits = String::from_utf8_lossy(&out)
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
            }
        }
        let review_note = if dep
            .acceptance
            .iter()
            .any(|c| c.check == AcceptanceCheck::Review && c.met)
        {
            "already cross-reviewed"
        } else if !dep.integration && !dep.tier().requires_review() {
            "review deferred to integration"
        } else {
            "not separately reviewed"
        };
        let tier = dep.tier();
        items.push(ConstituentInfo {
            key: dep.key,
            title: dep.title,
            tier,
            review_note,
            branch,
            commits,
            files,
        });
    }
    items
}

fn review_job(
    ticket: &Ticket,
    indices: &[usize],
    bytes: usize,
    round: Uuid,
    ready_report: Option<&AgentReport>,
    constituents: &[ConstituentInfo],
    budget: (usize, u64),
) -> (String, &'static str) {
    let (effort, scope_hint) = match bytes {
        0..=4_000 => ("low", "make one focused pass over this ticket's diff"),
        4_001..=64_000 => (
            "medium",
            "read this ticket's diff and inspect only directly affected callers",
        ),
        _ => (
            "high",
            "read this ticket's diff in pages and trace only requirements and affected paths touched by the diff",
        ),
    };
    let asked: Vec<String> = indices.iter().map(|i| format!("[{i}]")).collect();
    let mut instructions = String::new();
    for &index in indices {
        let condition = &ticket.acceptance[index];
        let Some(retry) = &condition.review_retry else {
            continue;
        };
        let Some(previous) = retry.rounds.last() else {
            continue;
        };
        instructions.push_str(&format!(
            "\nCondition [{index}] · review round {}. Previous blockers:\n{}\n",
            retry.rounds.len() + 1,
            if previous.issues.is_empty() {
                "(none)".into()
            } else {
                previous.issues.join("\n")
            },
        ));
        if let Some(head) = &retry.reviewed_head {
            instructions.push_str(&format!(
                "Read ONLY the incremental diff ({head}..HEAD) via tendly_review_diff with condition {index}. Do not re-audit earlier unchanged code; the full diff (omit condition) is for reference only. ",
            ));
        } else {
            instructions.push_str("The previous HEAD was unavailable. Use the full diff and focus only on what changed since your previous review. ");
        }
        instructions.push_str("For this condition, only an unresolved previous blocker or a correctness, safety, or data-loss issue introduced by this increment may block. Put every other finding in suggestions (non-blocking).\n");
    }
    let author_verification = match ready_report {
        Some(report) => {
            let mut text = format!(
                "\n\nAuthor's reported verification (trust already-run checks; do NOT re-run full test suites, linters, or builds):\nSummary: {}",
                report.summary.trim()
            );
            if let Some(detail) = report.detail.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
                text.push_str(&format!("\nDetail: {}", clip(detail, 1_500)));
            }
            text
        }
        None => "\n\nDo not re-run full test suites or builds; only run a small, targeted read-only check if you suspect a specific concrete bug in the diff.".to_owned(),
    };
    let integration_section = if ticket.integration {
        let mut text = String::from(
            "\n\nThis is an integration ticket. The diff covers its baseline to integration HEAD (combining its constituent tickets). When reporting blocking issues, prefix each issue with the constituent ticket key in brackets when identifiable (e.g. `[A] path:line - problem`), or `[integration]` if it comes from combining them.",
        );
        if !constituents.is_empty() {
            text.push_str("\nConstituent tickets:");
            for item in constituents {
                text.push_str(&format!(
                    "\n- {} ({}, {}): {}",
                    item.key,
                    item.tier.as_str(),
                    item.review_note,
                    item.title
                ));
                if let Some(branch) = &item.branch {
                    text.push_str(&format!(" [branch: {branch}]"));
                }
                if item.commits.is_empty() {
                    text.push_str("\n  Commits: (none recorded)");
                } else {
                    for commit in &item.commits {
                        text.push_str(&format!("\n  - {commit}"));
                    }
                }
            }
        }
        text
    } else {
        String::new()
    };
    let (max_tool_calls, max_duration_secs) = budget;
    let budget_note = format!(
        "\n\nReview budget: at most {max_tool_calls} tool calls and {max_duration_secs}s. Stay focused ONLY on this ticket's diff; do not audit unrelated code or run full suites. If warned or at the limit, stop exploring and call tendly_verdict immediately (you may set limited: true and list uncovered parts in uncovered)."
    );
    (
        format!(
            "Review ticket {key}: {title}\n\nDo not modify, commit or push code. Scope: review ONLY the changes introduced by this ticket. For first-round conditions, read the diff ({bytes} bytes) with tendly_review_diff, {scope_hint}, and check correctness, missing task requirements, safety and obvious regressions. Only run a small targeted read-only check if you suspect a specific bug. {scratch}{instructions}{delivery}{author_verification}{integration_section}{budget_note}\n\nThe task the worker was given:\n{task}\n\nIts acceptance conditions:\n{conditions}\nCall tendly_verdict for {asked}: pass, or blocking with a short summary and a list of concrete issues. For each call, set review_round to {round}.",
            key = ticket.key,
            title = ticket.title,
            task = ticket.task.trim(),
            conditions = conditions_list(ticket),
            asked = asked.join(", "),
            scratch = crate::scratch::SCRATCH_INSTRUCTION,
            delivery = delivery_head(ticket).map_or_else(String::new, |head| format!(
                "\nThis is post-delivery evidence for commit {head}. Read files at that commit (git show {head}:path)."
            )),
        ),
        effort,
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
        requirement_id: requirement.id,
        ticket_id: Some(ticket.id),
        key: Some(ticket.key.clone()),
        title: ticket.title.clone(),
        provider: Some(ticket.provider),
        failures,
    });
}

static DISPATCHING_REVIEWS: LazyLock<Mutex<HashSet<TicketId>>> = LazyLock::new(Mutex::default);
static REVIEW_DISPATCH_FINISHED: Notify = Notify::const_new();

pub(crate) struct ReviewDispatch(TicketId);

impl ReviewDispatch {
    pub(crate) fn claim(ticket: TicketId) -> Option<Self> {
        DISPATCHING_REVIEWS
            .lock()
            .expect("review dispatch")
            .insert(ticket)
            .then(|| Self(ticket))
    }

    async fn wait_until_idle(ticket: TicketId) {
        loop {
            let finished = REVIEW_DISPATCH_FINISHED.notified();
            if !DISPATCHING_REVIEWS
                .lock()
                .expect("review dispatch")
                .contains(&ticket)
            {
                return;
            }
            #[cfg(test)]
            let _ = test_dispatch::WAITING.try_with(|waiting| waiting.notify_one());
            finished.await;
        }
    }

    pub(crate) async fn wait(ticket: TicketId) -> Self {
        loop {
            if let Some(dispatch) = Self::claim(ticket) {
                return dispatch;
            }
            Self::wait_until_idle(ticket).await;
        }
    }
}

impl Drop for ReviewDispatch {
    fn drop(&mut self) {
        DISPATCHING_REVIEWS
            .lock()
            .expect("review dispatch")
            .remove(&self.0);
        REVIEW_DISPATCH_FINISHED.notify_waiters();
    }
}

#[cfg(test)]
pub(crate) mod test_dispatch {
    use std::sync::Arc;
    use tokio::sync::Notify;

    tokio::task_local! {
        pub static BEFORE_STARTED: (Arc<Notify>, Arc<Notify>);
        pub static WAITING: Arc<Notify>;
        pub static SNAPSHOT: (Arc<Notify>, Arc<Notify>);
    }
}

/// The worker reported ready: hand its unmet review conditions to a reviewer.
pub async fn review(state: &AppState, ticket_id: TicketId) {
    process_review(state, ticket_id, ReviewRequest::Ready).await;
}

/// The person can retry even after automatic dispatch has reached its limit.
pub async fn recheck_review(state: &AppState, ticket_id: TicketId) {
    process_review(state, ticket_id, ReviewRequest::Recheck).await;
}

/// The person asks for the review to go to another endpoint than the one that
/// failed: it is left out until a recheck, and the others are tried at once.
pub async fn switch_review_endpoint(state: &AppState, ticket_id: TicketId) -> Result<(), ApiError> {
    {
        let ticket = crate::orchestrator::ticket_record(state, ticket_id).await?;
        if !reviewing(&ticket)
            || !ticket
                .acceptance
                .iter()
                .any(|c| needs_review(c) && failed_review(c))
        {
            return Err(ApiError::conflict(format!(
                "Ticket {} has no failed review to retry",
                ticket.key
            )));
        }
    }
    process_review(state, ticket_id, ReviewRequest::SwitchEndpoint).await;
    Ok(())
}

/// A review that could not be carried out and waits for another try.
fn failed_review(condition: &Acceptance) -> bool {
    condition.status == AcceptanceStatus::Pending
        && condition
            .review_retry
            .as_ref()
            .is_some_and(|retry| retry.last_failure.is_some())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewRequest {
    Ready,
    Recheck,
    SwitchEndpoint,
    Automatic,
}

fn reviewing(ticket: &Ticket) -> bool {
    ticket.stage == TicketStage::Review
        || (ticket.stage == TicketStage::Delivered && ticket.acceptance.iter().any(post_delivery))
}

fn delivery_head(ticket: &Ticket) -> Option<&str> {
    if ticket.stage != TicketStage::Delivered {
        return None;
    }
    ticket
        .acceptance
        .iter()
        .find_map(|condition| condition.review_retry.as_ref()?.delivery_head.as_deref())
}

fn post_delivery(condition: &Acceptance) -> bool {
    condition
        .review_retry
        .as_ref()
        .is_some_and(|retry| retry.post_delivery)
}

fn needs_review(condition: &Acceptance) -> bool {
    condition.check == AcceptanceCheck::Review
        && ((!condition.met && !condition.manual) || post_delivery(condition))
}

fn requested_review(condition: &Acceptance) -> bool {
    needs_review(condition)
        && condition
            .review_retry
            .as_ref()
            .is_some_and(|retry| retry.requested && !retry.paused)
}

fn waiting_for_reviewer(condition: &Acceptance) -> bool {
    needs_review(condition)
        && condition.status == AcceptanceStatus::Pending
        && !condition
            .review_retry
            .as_ref()
            .is_some_and(|retry| retry.paused)
        && condition
            .output
            .as_deref()
            .is_some_and(|output| output.starts_with(REVIEW_UNAVAILABLE))
        && condition
            .checked_at
            .is_none_or(|at| Utc::now() - at >= REVIEW_RETRY_DELAY)
}

/// A review asked for, or due another try, that no reviewer has yet.
pub(crate) fn review_due(ticket: &Ticket) -> bool {
    reviewing(ticket)
        && !ticket.acceptance.iter().any(is_running_review)
        && ticket
            .acceptance
            .iter()
            .any(|c| requested_review(c) || waiting_for_reviewer(c))
}

/// Whether a ticket just handed over will ask for a review.
pub(crate) fn review_undecided(ticket: &Ticket) -> bool {
    reviewing(ticket)
        && ticket.acceptance.iter().any(needs_review)
        && !ticket.acceptance.iter().any(is_running_review)
}

/// The reviewer of the round under way, if there is one.
pub(crate) async fn active_reviewer(state: &AppState, ticket: &Ticket) -> Option<SessionId> {
    if !reviewing(ticket) {
        return None;
    }
    let running = ticket.acceptance.iter().find(|c| is_running_review(c))?;
    match running.review_retry.as_ref().and_then(|retry| retry.round) {
        Some(round) => Some(round.reviewer),
        // Older running reviews have no round.
        None => session_of(state, ticket, AgentRole::Reviewer).await,
    }
}

fn legacy_skipped(condition: &Acceptance) -> bool {
    condition.check == AcceptanceCheck::Review
        && !condition.manual
        && (condition.status == AcceptanceStatus::Skipped
            || (!condition.met
                && condition.status == AcceptanceStatus::Failed
                && condition.output.as_deref() == Some("Skipped: no eligible reviewer endpoint")))
}

/// Whether a ticket has a review someone may end by hand: one still under
/// way before acceptance, or one going on after delivery (running, waiting
/// for a reviewer, or retrying).
pub(crate) fn review_endable(ticket: &Ticket) -> bool {
    ticket.acceptance.iter().any(|c| {
        c.check == AcceptanceCheck::Review
            && match ticket.stage {
                TicketStage::Review => {
                    needs_review(c)
                        || c.review_retry
                            .as_ref()
                            .is_some_and(|retry| retry.round.is_some())
                }
                TicketStage::Delivered => post_delivery(c),
                _ => false,
            }
    })
}

/// End every open review of a ticket by hand: no round may record a verdict
/// any more, nothing is dispatched or retried, and no failure is notified.
/// Rounds already concluded stay as they are. Whether any review was open.
/// The caller holds [`CHANGES`] and the ticket's [`ReviewDispatch`], and
/// stops the reviewer session afterwards.
pub(crate) fn end_reviews(
    ticket: &mut Ticket,
    by: tendly_domain::Settler,
    now: DateTime<Utc>,
) -> bool {
    let mut ended = false;
    for condition in ticket
        .acceptance
        .iter_mut()
        .filter(|c| c.check == AcceptanceCheck::Review)
    {
        let open = needs_review(condition)
            || post_delivery(condition)
            || condition.review_retry.as_ref().is_some_and(|retry| {
                retry.round.is_some() || retry.requested || retry.last_failure.is_some()
            });
        if !open {
            continue;
        }
        ended = true;
        let retry = condition.review_retry.get_or_insert_default();
        retry.post_delivery = false;
        retry.requested = false;
        retry.round = None;
        retry.active_head = None;
        retry.last_failure = None;
        retry.paused = false;
        retry.unavailable_notified = true;
        for endpoint in retry.endpoints.values_mut() {
            endpoint.retry_at = None;
        }
        retry.ended = Some(tendly_domain::ReviewEnded { by, at: now });
        if condition.status == AcceptanceStatus::Running {
            condition.status = if condition.met {
                AcceptanceStatus::Passed
            } else {
                AcceptanceStatus::Pending
            };
        }
        if condition
            .output
            .as_deref()
            .is_some_and(|output| output.starts_with(REVIEW_UNAVAILABLE))
        {
            condition.output = None;
        }
    }
    ended
}

/// Whether a ticket's review has nothing left for its reviewer or verifier:
/// no review running, asked for or waiting for a reviewer, and no automatic
/// repair round under way -- that round ends in a recheck the same reviewer
/// is meant to take.
pub(crate) fn review_settled(ticket: &Ticket) -> bool {
    let open = reviewing(ticket)
        && ticket.acceptance.iter().any(|c| {
            requested_review(c)
                || (needs_review(c)
                    && matches!(
                        c.status,
                        AcceptanceStatus::Pending | AcceptanceStatus::Running
                    ))
        });
    !(open || ticket.stage == TicketStage::Review && repair::repairing(ticket))
}

pub async fn retry_reviews(state: &AppState) -> Result<(), ApiError> {
    let tickets = db(state, |store| {
        let mut tickets = store.tickets_in_stage(TicketStage::Review)?;
        tickets.extend(store.delivered_reviews()?);
        Ok(tickets)
    })
    .await?;
    for ticket in &tickets {
        repair::reconcile(state, ticket.id).await?;
    }
    for ticket in tickets {
        if ticket.acceptance.iter().any(|c| {
            is_running_review(c)
                || requested_review(c)
                || waiting_for_reviewer(c)
                || legacy_skipped(c)
        }) {
            process_review(state, ticket.id, ReviewRequest::Automatic).await;
        }
    }
    Ok(())
}

const REVIEW_TURN_FAILED: &str = "Reviewer turn failed";

/// What a reviewer is told when a turn ends without a verdict.
pub const VERDICT_REMINDER: &str = "Your turn ended without a tendly_verdict. Give your verdict on the review now with tendly_verdict (pass, or blocking with its concrete issues, and the review_round from the job), and start no new work in this turn.";

/// Why a review whose reviewer would not give a verdict failed.
const NO_VERDICT: &str = "复审员未提交结论（提醒后仍没有调用 tendly_verdict）";

/// Reviewers reminded for the round that began at the time: asked once per round.
static VERDICT_REMINDED: Mutex<Option<HashMap<SessionId, DateTime<Utc>>>> = Mutex::new(None);

fn verdict_reminded<T>(use_it: impl FnOnce(&mut HashMap<SessionId, DateTime<Utc>>) -> T) -> T {
    use_it(VERDICT_REMINDED.lock().unwrap().get_or_insert_default())
}

fn is_running_review(condition: &Acceptance) -> bool {
    needs_review(condition) && condition.status == AcceptanceStatus::Running
}

async fn recover_failed_review(
    state: &AppState,
    ticket: &Ticket,
    reviewer: Option<SessionId>,
) -> Result<(), ApiError> {
    let indices: Vec<usize> = ticket
        .acceptance
        .iter()
        .enumerate()
        .filter(|(_, c)| is_running_review(c))
        .map(|(index, _)| index)
        .collect();
    if indices.is_empty() {
        return Ok(());
    }
    let Some(id) = reviewer else {
        return record_review(
            state,
            ticket,
            &indices,
            &[],
            ReviewOutcome::Waiting {
                reason: "the assigned reviewer is gone".into(),
                failed_turn: true,
                failure: Some(ReviewFailure {
                    kind: ReviewFailureKind::Gone,
                    endpoint: None,
                    endpoint_name: None,
                    session: None,
                    error: "the assigned reviewer is gone".into(),
                    at: Utc::now(),
                }),
            },
        )
        .await;
    };
    let live = crate::agent::live(state, id);
    let page = db(state, move |store| store.conversation_page(id, None, 50)).await?;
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
    // A turn that ended well, after the round began, with no verdict and
    // nothing more queued for the reviewer: ask once, then count the round as
    // failed so it is reviewed again on another endpoint.
    let round_start = indices
        .iter()
        .filter_map(|&index| ticket.acceptance[index].checked_at)
        .min();
    let silent = !failed
        && state
            .unreported_escalation
            .load(std::sync::atomic::Ordering::Relaxed)
        && live
        && round_start.is_some_and(|start| {
            events
                .clone()
                .find(|event| event["type"] == "turn")
                .is_some_and(|event| {
                    event["status"] == "completed"
                        && event["recorded_at"]
                            .as_str()
                            .and_then(|at| at.parse::<chrono::DateTime<Utc>>().ok())
                            .is_some_and(|at| at >= start)
                })
        });
    let mut no_verdict = false;
    if silent && let Some(start) = round_start {
        if verdict_reminded(|all| all.get(&id) == Some(&start)) {
            no_verdict = true;
        } else {
            verdict_reminded(|all| all.insert(id, start));
            let reply = crate::stall::last_turn(state, id)
                .await
                .ok()
                .and_then(|(_, reply)| reply);
            let message = crate::agent_roles::reminder_text(VERDICT_REMINDER, reply.as_deref());
            if crate::conversations::say_to_running(state, id, message).await? {
                return Ok(());
            }
            // Not delivered: the reviewer is gone; fail the round at once.
            no_verdict = true;
        }
    }
    if live && !failed && !no_verdict {
        return Ok(());
    }
    let error = events
        .take_while(|event| !(event["type"] == "turn" && event["status"] == "running"))
        .find_map(|event| {
            (event["type"] == "error" && !no_verdict)
                .then(|| event["message"].as_str())
                .flatten()
        })
        .unwrap_or(if no_verdict {
            NO_VERDICT
        } else if failed {
            "the client reported a failed turn"
        } else {
            "the client stopped"
        });
    let session = db(state, move |store| store.get_session(id)).await?;
    let name = session
        .as_ref()
        .and_then(|session| session.endpoint_snapshot.as_ref())
        .map(|profile| profile.name.clone());
    let label = name.clone().unwrap_or_else(|| id.to_string());
    let reason = format!(
        "{REVIEW_TURN_FAILED} on {label}: {}",
        clip(error, ISSUE_LIMIT)
    );
    let fallback = if failed || no_verdict {
        ReviewFailureKind::Turn
    } else {
        ReviewFailureKind::Exited
    };
    let endpoint = session.and_then(|session| session.endpoint_profile_id);
    let mut failures = Vec::new();
    if let Some(endpoint) = endpoint {
        failures.push(EndpointFailure::new(endpoint, error, fallback).by(name.clone(), Some(id)));
    }
    record_review(
        state,
        ticket,
        &indices,
        &failures,
        ReviewOutcome::Waiting {
            reason,
            failed_turn: true,
            failure: Some(ReviewFailure {
                kind: fallback,
                endpoint: None,
                endpoint_name: name,
                session: Some(id),
                error: clip(error, ISSUE_LIMIT),
                at: Utc::now(),
            }),
        },
    )
    .await?;
    if live {
        let _ = state.chats.stop(id).await;
    }
    Ok(())
}

struct EndpointFailure {
    endpoint: Uuid,
    kind: ReviewFailureKind,
    error: String,
    /// The endpoint's name and the reviewer session that failed, for the ticket view.
    name: Option<String>,
    session: Option<SessionId>,
}

impl EndpointFailure {
    fn new(endpoint: Uuid, error: &str, fallback: ReviewFailureKind) -> Self {
        let lower = error.to_ascii_lowercase();
        let kind = match crate::failure::classify(error) {
            _ if ["model_not_found", "model not found", "unsupported model"]
                .iter()
                .any(|message| lower.contains(message)) =>
            {
                ReviewFailureKind::Model
            }
            Some((StallKind::Quota, _)) => ReviewFailureKind::Quota,
            Some((StallKind::RateLimit, _)) => ReviewFailureKind::RateLimit,
            Some((StallKind::Auth, _)) => ReviewFailureKind::Auth,
            _ => fallback,
        };
        Self {
            endpoint,
            kind,
            error: clip(error, ISSUE_LIMIT),
            name: None,
            session: None,
        }
    }

    fn by(mut self, name: Option<String>, session: Option<SessionId>) -> Self {
        self.name = name;
        self.session = session;
        self
    }

    fn record(&self, at: DateTime<Utc>) -> ReviewFailure {
        ReviewFailure {
            kind: self.kind,
            endpoint: Some(self.endpoint),
            endpoint_name: self.name.clone(),
            session: self.session,
            error: self.error.clone(),
            at,
        }
    }
}

fn endpoint_retry<'a>(
    ticket: &'a Ticket,
    indices: &[usize],
    endpoint: Uuid,
) -> Option<&'a ReviewEndpointRetry> {
    indices
        .iter()
        .filter_map(|&index| {
            ticket.acceptance[index]
                .review_retry
                .as_ref()?
                .endpoints
                .get(&endpoint)
        })
        .max_by_key(|retry| (retry.failures, retry.retry_at))
}

async fn process_review(state: &AppState, ticket_id: TicketId, request: ReviewRequest) {
    let _dispatch = if request == ReviewRequest::Automatic {
        let Some(dispatch) = ReviewDispatch::claim(ticket_id) else {
            return;
        };
        dispatch
    } else {
        // Explicit requests must be saved even if another dispatch is underway.
        ReviewDispatch::wait(ticket_id).await
    };
    let Ok(ticket) = prepare_review(state, ticket_id, request).await else {
        return;
    };
    if !reviewing(&ticket) {
        return;
    }
    if maybe_skip_non_code_review(state, ticket_id).await {
        return;
    }
    // A reviewer is a session Tendly would start on its own. While dispatch
    // is paused the request stays recorded, and the first pass after the
    // person resumes it dispatches the review; their own recheck still runs.
    if !matches!(
        request,
        ReviewRequest::Recheck | ReviewRequest::SwitchEndpoint
    ) && crate::scheduler::dispatch_paused(state)
    {
        // The automatic retry asks on every pass: only a new request is logged.
        if request == ReviewRequest::Ready {
            tracing::info!(ticket = %ticket_id, "review not dispatched: {}", crate::scheduler::PAUSED_START);
        } else {
            tracing::debug!(ticket = %ticket_id, "review not dispatched: {}", crate::scheduler::PAUSED_START);
        }
        return;
    }
    let reviewer = session_of(state, &ticket, AgentRole::Reviewer).await;
    if reviewer.is_some_and(|id| reviewer_busy(state, id)) {
        return;
    }
    // A turn's terminal event is persisted before the reviewer goes idle.
    // Account for it before refreshing the ticket and selecting an endpoint.
    if let Err(error) = recover_failed_review(state, &ticket, reviewer).await {
        tracing::warn!(ticket = %ticket_id, "could not recover the review round: {}", error.message);
        return;
    }
    if let Err(error) = dispatch_review(state, ticket_id, reviewer).await {
        tracing::warn!(ticket = %ticket_id, "could not dispatch the review: {}", error.message);
    }
}

fn reviewer_busy(state: &AppState, reviewer: SessionId) -> bool {
    state
        .chats
        .get(reviewer)
        .is_some_and(|chat| chat.running() && !chat.idle())
}

async fn non_code_skip_reason(state: &AppState, ticket: &Ticket) -> Option<&'static str> {
    if ticket.integration || ticket.deliverable == Deliverable::Code {
        return None;
    }
    if ticket.deliverable == Deliverable::Release {
        return Some(
            "Skipped code cross-review: release ticket is verified by checks and human acceptance.",
        );
    }
    if !matches!(
        ticket.deliverable,
        Deliverable::External | Deliverable::Conclusion | Deliverable::File
    ) {
        return None;
    }
    let has_commits = match changed_paths(state, ticket).await {
        Ok(paths) => !paths.is_empty(),
        Err(_) => false,
    };
    (!has_commits).then_some(
        "Skipped code cross-review: non-code deliverable has no code commits relative to baseline.",
    )
}

async fn maybe_skip_non_code_review(state: &AppState, ticket_id: TicketId) -> bool {
    let Ok(ticket) = crate::orchestrator::ticket_record(state, ticket_id).await else {
        return false;
    };
    if !reviewing(&ticket)
        || !ticket
            .acceptance
            .iter()
            .any(|c| needs_review(c) && !c.manual)
    {
        return false;
    }
    let Some(reason) = non_code_skip_reason(state, &ticket).await else {
        return false;
    };
    let saved = {
        let _change = CHANGES.lock().await;
        let Ok(mut current) = crate::orchestrator::ticket_record(state, ticket_id).await else {
            return false;
        };
        if !reviewing(&current) {
            return false;
        }
        let now = Utc::now();
        let mut updated = false;
        for condition in &mut current.acceptance {
            if needs_review(condition) && !condition.manual {
                condition.met = true;
                condition.met_at = Some(now);
                condition.status = AcceptanceStatus::Passed;
                condition.checked_at = Some(now);
                condition.judged_by = Some(Judge::Tendly);
                condition.output = Some(reason.to_owned());
                if let Some(retry) = &mut condition.review_retry {
                    retry.requested = false;
                    retry.paused = false;
                    retry.post_delivery = false;
                }
                updated = true;
            }
        }
        if !updated {
            return false;
        }
        match crate::orchestrator::save_ticket(state, current).await {
            Ok(saved) => saved,
            Err(_) => return false,
        }
    };
    let _ = crate::orchestrator::condition_met(state, saved).await;
    true
}

async fn prepare_review(
    state: &AppState,
    ticket_id: TicketId,
    request: ReviewRequest,
) -> Result<Ticket, ApiError> {
    let _change = CHANGES.lock().await;
    let mut ticket = crate::orchestrator::ticket_record(state, ticket_id).await?;
    if !reviewing(&ticket) {
        return Ok(ticket);
    }
    let mut changed = false;
    for condition in &mut ticket.acceptance {
        if legacy_skipped(condition) {
            condition.met = false;
            condition.met_at = None;
            condition.status = AcceptanceStatus::Pending;
            condition.checked_at = None;
            condition.output = Some(format!("{REVIEW_UNAVAILABLE}previous dispatch was skipped"));
            changed = true;
        }
        if request != ReviewRequest::Automatic && needs_review(condition) {
            let retry = condition.review_retry.get_or_insert_default();
            if request == ReviewRequest::Recheck {
                retry.paused = false;
                for endpoint in retry.endpoints.values_mut() {
                    endpoint.failures = 0;
                    endpoint.retry_at = None;
                }
            }
            if request == ReviewRequest::SwitchEndpoint {
                retry.paused = false;
                let failed = retry
                    .last_failure
                    .as_ref()
                    .and_then(|failure| Some((failure.endpoint?, failure.error.clone())));
                // The others wait out no backoff; the one that failed is out.
                for endpoint in retry.endpoints.values_mut() {
                    endpoint.retry_at = None;
                }
                if let Some((id, error)) = failed {
                    let endpoint = retry.endpoints.entry(id).or_default();
                    endpoint.failures = REVIEW_ENDPOINT_FAILURE_LIMIT;
                    endpoint.last_error = error;
                }
            }
            if !retry.paused {
                retry.requested = true;
                changed = true;
            }
        }
    }
    if changed {
        crate::orchestrator::save_ticket(state, ticket).await
    } else {
        Ok(ticket)
    }
}

async fn dispatch_review(
    state: &AppState,
    ticket_id: TicketId,
    reviewer: Option<SessionId>,
) -> Result<(), ApiError> {
    let ticket = crate::orchestrator::ticket_record(state, ticket_id).await?;
    if !reviewing(&ticket) {
        return Ok(());
    }
    let indices: Vec<usize> = ticket
        .acceptance
        .iter()
        .enumerate()
        .filter(|(_, c)| requested_review(c) || waiting_for_reviewer(c))
        .map(|(index, _)| index)
        .collect();
    if indices.is_empty() {
        return Ok(());
    }
    let worker = match worker_of(state, &ticket).await {
        Ok(worker) => worker,
        Err(reason) => return unavailable(state, &ticket, &indices, reason).await,
    };
    let pool = match Pool::load(state).await {
        Ok(pool) => pool,
        Err(error) => return unavailable(state, &ticket, &indices, error.message).await,
    };
    let settings = crate::scheduler::settings(state);
    if let Err(wait) = pool.room(&settings, ticket.requirement_id, Start::Review) {
        return wait_for_slot(state, &ticket, &indices, *wait).await;
    }
    let mut profiles: Vec<_> = pool
        .profiles
        .iter()
        .filter(|profile| ProviderKind::AGENTS.contains(&profile.provider))
        .collect();
    profiles.sort_by_key(|profile| {
        let failures =
            endpoint_retry(&ticket, &indices, profile.id).map_or(0, |retry| retry.failures);
        (
            profile.provider == worker.provider,
            pool.health
                .get(&profile.id)
                .unwrap_or(&Default::default())
                .rank(),
            failures,
        )
    });
    let existing = match reviewer {
        Some(id) => db(state, move |store| store.get_session(id))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let mut reasons = Vec::new();
    let mut failures = Vec::new();
    // The first endpoint that is only full, and with it every other such one.
    let mut full: Option<Waiting> = None;
    let round = Uuid::new_v4();
    let mut prepared_job = None;
    let mut active_head = None;
    let budget_limits = (
        settings.review_max_tool_calls.max(1),
        settings.review_max_duration_secs.max(1),
    );
    for profile in profiles {
        let label = review_label(profile);
        if uses_worker_endpoint(&worker, profile) {
            reasons.push(format!("{label}: the worker uses this endpoint"));
            continue;
        }
        let tier = ticket.tier();
        if tier.requires_other_client() && profile.provider == worker.provider {
            reasons.push(format!(
                "{label}: an {} ticket is reviewed on another client than the worker's",
                tier.as_str()
            ));
            continue;
        }
        if let Some(retry) = endpoint_retry(&ticket, &indices, profile.id) {
            if retry.failures >= REVIEW_ENDPOINT_FAILURE_LIMIT {
                reasons.push(format!(
                    "{label}: retry limit reached: {}",
                    retry.last_error
                ));
                continue;
            }
            if let Some(at) = retry.retry_at.filter(|at| *at > Utc::now()) {
                reasons.push(format!("{label}: retry after {at}: {}", retry.last_error));
                continue;
            }
        }
        if let Err(reason) = review_endpoint_eligible(state, profile, &settings, &pool, true).await
        {
            reasons.push(format!("{label}: {reason}"));
            continue;
        }
        if let Err(wait) = pool.capacity(profile, &settings, None, Start::Review) {
            endpoint_full(&mut full, &mut reasons, profile, *wait);
            continue;
        }
        let (job, effort) = match &prepared_job {
            Some(job) => job,
            None => {
                let patch = match worker_diff(state, &worker, &ticket, None).await {
                    Ok(patch) => patch,
                    Err(error) => {
                        return unavailable(state, &ticket, &indices, error.message).await;
                    }
                };
                active_head = match delivery_head(&ticket) {
                    Some(head) => Some(head.to_owned()),
                    None => checkout_head(state, &ticket, &worker).await,
                };
                remember(state, &ticket, &indices).await;
                let worker_id = worker.id;
                let ready_report = db(state, move |store| {
                    store.last_report_in_state(worker_id, ReportState::Ready)
                })
                .await
                .ok()
                .flatten();
                let constituents = integration_constituents(state, &ticket).await;
                prepared_job.insert(review_job(
                    &ticket,
                    &indices,
                    patch.len(),
                    round,
                    ready_report.as_ref(),
                    &constituents,
                    budget_limits,
                ))
            }
        };
        let reuse = existing.as_ref().filter(|session| {
            crate::agent::live(state, session.id)
                && session.endpoint_profile_id == Some(profile.id)
                && (!tier.requires_review() || {
                    session
                        .endpoint_snapshot
                        .as_ref()
                        .and_then(|p| p.effort.as_deref())
                        .is_some_and(|effort| matches!(effort, "high" | "xhigh" | "max"))
                })
        });
        // Count again under the lock and hold the slot until the round is
        // recorded: another start may have taken it meanwhile.
        let _reservation = {
            let _admission = state.slots.admission().await;
            let now = Pool::load(state).await?;
            if let Err(wait) = now.room(&settings, ticket.requirement_id, Start::Review) {
                full = Some(*wait);
                break;
            }
            if let Err(wait) = now.capacity(profile, &settings, None, Start::Review) {
                endpoint_full(&mut full, &mut reasons, profile, *wait);
                continue;
            }
            state
                .slots
                .reserve(Holder::new(&ticket, Work::Review, Some(profile.id)))
        };
        let at = Utc::now();
        let result = if let Some(session) = reuse {
            // Unlike launch, sending to a running session has no endpoint check.
            if let Err(reason) =
                review_endpoint_eligible(state, profile, &settings, &pool, false).await
            {
                reasons.push(format!("{label}: {reason}"));
                continue;
            }
            match crate::conversations::say_to_running(state, session.id, job.clone()).await {
                Ok(true) => Ok(session.id),
                Ok(false) => Err("the reviewer stopped before receiving the review".into()),
                Err(_) if reviewer_busy(state, session.id) => return Ok(()),
                Err(error) => Err(error.message),
            }
        } else if let Some(session) = existing.as_ref().filter(|session| {
            session.endpoint_profile_id == Some(profile.id)
                && session.stop_reason.is_some()
                && session
                    .checkout_path
                    .as_deref()
                    .is_some_and(|path| std::path::Path::new(path).is_dir())
        }) {
            crate::conversations::say(state, session.id, job.clone())
                .await
                .map(|()| session.id)
                .map_err(|error| error.message)
        } else {
            // Room made by stopping idle helpers whose work is over, as a
            // start would; refused only when that is not enough.
            crate::idle_stop::make_room(state).await;
            if let Err(load) = crate::conversations::admit_chat(state) {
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
                (profile.provider, profile.id),
                AgentRole::Reviewer,
                job.clone(),
                Some(at_least(effort, ticket.tier().least_review_effort()).into()),
            )
            .await
        };
        match result {
            Ok(reviewer) => {
                #[cfg(test)]
                if let Ok(resume) = test_dispatch::BEFORE_STARTED.try_with(|(sent, resume)| {
                    sent.notify_one();
                    resume.clone()
                }) {
                    resume.notified().await;
                }
                let initial_budget = ReviewBudgetUsage {
                    tool_calls: 0,
                    max_tool_calls: budget_limits.0,
                    duration_secs: 0,
                    max_duration_secs: budget_limits.1,
                    warning_sent: false,
                    limit_reached: false,
                    timed_out: false,
                };
                let recorded = record_review(
                    state,
                    &ticket,
                    &indices,
                    &failures,
                    ReviewOutcome::Started {
                        round: ReviewRound {
                            id: round,
                            reviewer,
                        },
                        at,
                        head: active_head,
                        budget: Some(initial_budget),
                    },
                )
                .await;
                if recorded.is_ok() {
                    start_budget_tracking(
                        state,
                        ticket_id,
                        reviewer,
                        round,
                        at,
                        budget_limits.0,
                        budget_limits.1,
                    );
                }
                return recorded;
            }
            Err(reason) => {
                failures.push(
                    EndpointFailure::new(profile.id, &reason, ReviewFailureKind::Launch)
                        .by(Some(profile.name.clone()), None),
                );
                reasons.push(format!("{label}: could not dispatch: {reason}"));
            }
        }
    }
    snapshots(|all| {
        for index in &indices {
            all.remove(&(ticket_id, *index));
        }
    });
    // An endpoint that failed just now is recorded first; the next try waits.
    if failures.is_empty()
        && let Some(wait) = full
    {
        return wait_for_slot(state, &ticket, &indices, wait).await;
    }
    if reasons.is_empty() {
        reasons.push("no agent endpoint profiles are configured".into());
    }
    record_review(
        state,
        &ticket,
        &indices,
        &failures,
        ReviewOutcome::Waiting {
            reason: reasons.join("\n"),
            failed_turn: false,
            failure: None,
        },
    )
    .await
}

fn endpoint_full(
    full: &mut Option<Waiting>,
    reasons: &mut Vec<String>,
    profile: &EndpointProfile,
    wait: Waiting,
) {
    let wait = wait.on(&profile.name);
    reasons.push(wait.reason.clone());
    full.get_or_insert(wait).endpoints.push(profile.id);
}

/// Every slot the review could use is taken: it stays asked for, and each
/// scheduler pass tries again. Not a failure: no retry is counted and nobody
/// is told.
async fn wait_for_slot(
    state: &AppState,
    ticket: &Ticket,
    indices: &[usize],
    wait: Waiting,
) -> Result<(), ApiError> {
    let id = ticket.id;
    {
        let _change = CHANGES.lock().await;
        let mut current = crate::orchestrator::ticket_record(state, id).await?;
        let mut changed = false;
        for &index in indices {
            let Some(condition) = current.acceptance.get_mut(index).filter(|condition| {
                needs_review(condition) && condition.id == ticket.acceptance[index].id
            }) else {
                continue;
            };
            // An earlier "unavailable" no longer says why it waits.
            if condition
                .output
                .as_deref()
                .is_some_and(|output| output.starts_with(REVIEW_UNAVAILABLE))
            {
                condition.output = None;
                changed = true;
            }
            let retry = condition.review_retry.get_or_insert_default();
            if !retry.requested && !retry.paused && retry.ended.is_none() {
                retry.requested = true;
                changed = true;
            }
        }
        if changed {
            crate::orchestrator::save_ticket(state, current).await?;
        }
    }
    crate::scheduler::wait_for_slot(id, wait);
    Ok(())
}

fn review_label(profile: &EndpointProfile) -> String {
    format!("{} ({})", profile.name, profile.provider.label())
}

pub(crate) const REVIEW_UNAVAILABLE: &str = "No verifier could review this: ";

enum ReviewOutcome {
    Started {
        round: ReviewRound,
        at: DateTime<Utc>,
        head: Option<String>,
        budget: Option<ReviewBudgetUsage>,
    },
    Waiting {
        reason: String,
        failed_turn: bool,
        /// Why there is no endpoint failure to record, when a turn failed
        /// without one (the reviewer was gone, or had no endpoint).
        failure: Option<ReviewFailure>,
    },
}

async fn unavailable(
    state: &AppState,
    ticket: &Ticket,
    indices: &[usize],
    reason: String,
) -> Result<(), ApiError> {
    record_review(
        state,
        ticket,
        indices,
        &[],
        ReviewOutcome::Waiting {
            reason,
            failed_turn: false,
            failure: None,
        },
    )
    .await
}

/// Persist dispatch failures separately from the display output. A new turn
/// can replace that output while the endpoint's retry budget and notices remain.
async fn record_review(
    state: &AppState,
    ticket: &Ticket,
    indices: &[usize],
    failures: &[EndpointFailure],
    outcome: ReviewOutcome,
) -> Result<(), ApiError> {
    let ticket_id = ticket.id;
    // Started, or held up by something other than a slot.
    crate::scheduler::release(ticket_id);
    let alternatives = if matches!(outcome, ReviewOutcome::Waiting { .. })
        && (!failures.is_empty()
            || indices.iter().any(|&index| {
                ticket.acceptance[index]
                    .review_retry
                    .as_ref()
                    .is_some_and(|retry| !retry.endpoints.is_empty())
            }))
        && let Ok(worker) = worker_of(state, ticket).await
        && let Ok(profiles) = db(state, |store| store.list_endpoint_profiles()).await
    {
        profiles
            .into_iter()
            .filter(|profile| {
                ProviderKind::AGENTS.contains(&profile.provider)
                    && !uses_worker_endpoint(&worker, profile)
                    && (!ticket.tier().requires_other_client()
                        || profile.provider != worker.provider)
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let notices = {
        let _change = CHANGES.lock().await;
        let mut current = crate::orchestrator::ticket_record(state, ticket_id).await?;
        if !reviewing(&current) {
            return Ok(());
        }
        let indices: Vec<_> = indices
            .iter()
            .copied()
            .filter(|&index| {
                current.acceptance.get(index).is_some_and(|condition| {
                    needs_review(condition)
                        && condition.id == ticket.acceptance[index].id
                        && condition.checked_at == ticket.acceptance[index].checked_at
                })
            })
            .collect();
        if indices.is_empty() {
            return Ok(());
        }
        let now = Utc::now();
        let mut notify = HashSet::new();
        let last_failure = match &outcome {
            ReviewOutcome::Waiting { failure, .. } => failures
                .last()
                .map(|failure| failure.record(now))
                .or_else(|| failure.clone()),
            ReviewOutcome::Started { .. } => None,
        };
        for &index in &indices {
            if let Some(last) = &last_failure {
                current.acceptance[index]
                    .review_retry
                    .get_or_insert_default()
                    .last_failure = Some(last.clone());
            }
            if failures.is_empty() {
                continue;
            }
            let retry = current.acceptance[index]
                .review_retry
                .get_or_insert_default();
            for failure in failures {
                let endpoint = retry.endpoints.entry(failure.endpoint).or_default();
                endpoint.failures = (endpoint.failures + 1).min(REVIEW_ENDPOINT_FAILURE_LIMIT);
                endpoint.retry_at =
                    (endpoint.failures < REVIEW_ENDPOINT_FAILURE_LIMIT).then(|| {
                        now + REVIEW_RETRY_DELAY * 2_i32.pow(u32::from(endpoint.failures - 1))
                    });
                endpoint.last_error.clone_from(&failure.error);
                if matches!(outcome, ReviewOutcome::Waiting { .. })
                    && endpoint.notified.insert(failure.kind)
                {
                    notify.insert(index);
                }
            }
        }

        let exhausted: Vec<_> = alternatives
            .iter()
            .filter_map(|profile| {
                let retry = endpoint_retry(&current, &indices, profile.id)?;
                (retry.failures >= REVIEW_ENDPOINT_FAILURE_LIMIT)
                    .then(|| format!("{}: {}", review_label(profile), retry.last_error))
            })
            .collect();
        let paused = !alternatives.is_empty() && exhausted.len() == alternatives.len();
        let mut notices = Vec::new();
        for index in indices {
            let condition = &mut current.acceptance[index];
            if !matches!(
                outcome,
                ReviewOutcome::Waiting {
                    failed_turn: true,
                    ..
                }
            ) && let Some(retry) = &mut condition.review_retry
            {
                retry.requested = false;
            }
            match &outcome {
                ReviewOutcome::Started {
                    round,
                    at,
                    head,
                    budget,
                } => {
                    let retry = condition.review_retry.get_or_insert_default();
                    retry.round = Some(*round);
                    retry.last_failure = None;
                    retry.active_head.clone_from(head);
                    retry.budget.clone_from(budget);
                    condition.status = AcceptanceStatus::Running;
                    condition.checked_at = Some(*at);
                    condition.output = Some(format!(
                        "Under review by the verifier ({}).",
                        round.reviewer
                    ));
                }
                ReviewOutcome::Waiting { reason, .. } => {
                    clear_budget_for_ticket(ticket_id);
                    let retry = condition.review_retry.get_or_insert_default();
                    retry.round = None;
                    let new_unavailable = retry.endpoints.is_empty()
                        && !std::mem::replace(&mut retry.unavailable_notified, true);
                    retry.paused = paused;
                    condition.status = AcceptanceStatus::Pending;
                    condition.checked_at = Some(now);
                    condition.output = Some(if paused {
                        format!(
                            "{REVIEW_UNAVAILABLE}the automatic retry limit was reached. Recheck to try again.\n{}",
                            exhausted.join("\n")
                        )
                    } else {
                        format!("{REVIEW_UNAVAILABLE}{reason}")
                    });
                    if new_unavailable || notify.contains(&index) {
                        let mut item = crate::orchestrator::failed_item(condition);
                        item.analysis = Some(if paused {
                            "Automatic retries are paused. Recheck to try again.".into()
                        } else {
                            "Tendly will retry the review automatically.".into()
                        });
                        notices.push(item);
                    }
                }
            }
        }
        crate::orchestrator::save_ticket(state, current).await?;
        for failure in failures {
            let endpoint_failure = match failure.kind {
                ReviewFailureKind::Quota => Some(StallKind::Quota),
                ReviewFailureKind::RateLimit => Some(StallKind::RateLimit),
                ReviewFailureKind::Auth => Some(StallKind::Auth),
                _ => None,
            };
            if let Some(kind) = endpoint_failure {
                let name = alternatives
                    .iter()
                    .find(|profile| profile.id == failure.endpoint)
                    .map_or("Reviewer endpoint", |profile| profile.name.as_str());
                let reset = crate::failure::classify(&failure.error).and_then(|(_, reset)| reset);
                crate::stall::hold_failure(state, failure.endpoint, kind, reset, name).await;
            } else {
                let message = match failure.kind {
                    ReviewFailureKind::Exited => "The reviewer client stopped",
                    ReviewFailureKind::Launch => "Reviewer launch failed",
                    ReviewFailureKind::Model => "Reviewer model unavailable",
                    _ => "Reviewer turn failed",
                };
                crate::endpoint_routing::record(
                    state,
                    failure.endpoint,
                    Some(message.into()),
                    None,
                )
                .await;
            }
        }
        notices
    };
    if !notices.is_empty() {
        tell_brain(state, ticket, notices).await;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The tool.

fn issue_list(arguments: &Value, field: &str) -> Result<Vec<String>, ApiError> {
    let Some(list) = arguments.get(field) else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| ApiError::bad(format!("{field} is a list of strings")))?;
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

fn validate_verdict_condition(ticket: &Ticket, index: usize) -> Result<(), ApiError> {
    if !reviewing(ticket) {
        return Err(ApiError::conflict(format!(
            "Ticket {} is no longer waiting for acceptance",
            ticket.key
        )));
    }
    let condition = ticket
        .acceptance
        .get(index)
        .ok_or_else(|| ApiError::missing("Condition"))?;
    if condition.status == AcceptanceStatus::Skipped {
        return Err(ApiError::conflict("This review was skipped"));
    }
    if (ticket.stage == TicketStage::Delivered || condition.manual) && !post_delivery(condition) {
        return Err(ApiError::conflict(
            "The person already decided this condition",
        ));
    }
    Ok(())
}

async fn validate_review_verdict(
    state: &AppState,
    ticket: &Ticket,
    index: usize,
    reviewer: SessionId,
    round: Option<Uuid>,
) -> Result<(), ApiError> {
    let condition = &ticket.acceptance[index];
    if !is_running_review(condition) {
        return Err(ApiError::conflict("This review round is no longer active"));
    }
    let assigned = condition
        .review_retry
        .as_ref()
        .and_then(|retry| retry.round);
    let matches_round = match assigned {
        Some(assigned) => round == Some(assigned.id) && reviewer == assigned.reviewer,
        // Older running reviews received a prompt without a round ID.
        None => round.is_none(),
    };
    if !matches_round || session_of(state, ticket, AgentRole::Reviewer).await != Some(reviewer) {
        return Err(ApiError::conflict(
            "This verdict does not match the active review round and reviewer",
        ));
    }
    Ok(())
}

pub async fn call(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let Caller::Session(me) = caller else {
        return Err(ApiError::bad("Only a verifier session can give a verdict"));
    };
    let role = db(state, move |store| store.session_role(me)).await?;
    if role != Some(AgentRole::Reviewer) {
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
        .ok_or_else(|| ApiError::bad("verdict must be pass or blocking"))?;
    let summary = text(arguments, "summary")
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .ok_or_else(|| ApiError::bad("summary is required"))?;
    if summary.chars().count() > SUMMARY_LIMIT {
        return Err(ApiError::bad(format!(
            "summary is longer than {SUMMARY_LIMIT} characters"
        )));
    }
    let issues = issue_list(arguments, "issues")?;
    let suggestions = issue_list(arguments, "suggestions")?;
    let limited = arguments
        .get("limited")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let uncovered = issue_list(arguments, "uncovered")?;

    let condition = ticket
        .acceptance
        .get(index)
        .ok_or_else(|| ApiError::missing("Condition"))?;
    if condition.check != AcceptanceCheck::Review {
        return Err(ApiError::bad(
            "A reviewer can only judge a review condition",
        ));
    }
    if !matches!(verdict, Verdict::Pass | Verdict::Blocking) {
        return Err(ApiError::bad("A review's verdict is pass or blocking"));
    }
    if verdict == Verdict::Blocking && issues.is_empty() {
        return Err(ApiError::bad("A blocking verdict lists its issues"));
    }
    let round = arguments
        .get("review_round")
        .map(|value| {
            value
                .as_str()
                .and_then(|id| id.parse::<Uuid>().ok())
                .ok_or_else(|| ApiError::bad("review_round must be the UUID from the review job"))
        })
        .transpose()?;
    let ticket_id = ticket.id;
    // A fast reviewer can call back before dispatch saves Started.
    ReviewDispatch::wait_until_idle(ticket_id).await;
    let current = crate::orchestrator::ticket_record(state, ticket_id).await?;
    validate_verdict_condition(&current, index)?;
    validate_review_verdict(state, &current, index, me, round).await?;
    unchanged(state, &ticket, index).await?;
    // Dispatch may have changed the assignment while the snapshot ran.
    let review_dispatch = ReviewDispatch::wait(ticket_id).await;

    let budget_usage = clear_budget_for_round(me, round);
    let mut note = VerifierNote {
        session_id: me,
        verdict,
        summary: summary.to_owned(),
        issues,
        suggestions,
        reviewed_head: None,
        limited,
        uncovered,
        budget: budget_usage.clone(),
        at: Utc::now(),
    };
    let saved = {
        let _change = CHANGES.lock().await;
        let mut current = crate::orchestrator::ticket_record(state, ticket_id).await?;
        validate_verdict_condition(&current, index)?;
        validate_review_verdict(state, &current, index, me, round).await?;
        let evidence_only = current.stage == TicketStage::Delivered;
        let condition = &mut current.acceptance[index];
        let now = Utc::now();
        match verdict {
            Verdict::Pass => {
                // Keep the verdict below, but leave acceptance to the requested round.
                condition.met = evidence_only || !requested_review(condition);
                if !evidence_only {
                    condition.met_at = condition.met.then_some(now);
                }
                condition.status = if condition.met {
                    AcceptanceStatus::Passed
                } else {
                    AcceptanceStatus::Pending
                };
                if !evidence_only {
                    condition.judged_by = Some(Judge::Verifier);
                }
                condition.output = None;
            }
            Verdict::Blocking => {
                if !evidence_only {
                    condition.met = false;
                    condition.met_at = None;
                }
                condition.status = AcceptanceStatus::Failed;
                if !evidence_only {
                    condition.judged_by = Some(Judge::Verifier);
                }
                let mut output = summary.to_owned();
                for issue in &note.issues {
                    output.push_str(&format!("\n- {issue}"));
                }
                condition.output = Some(output);
            }
            // Refused above: a review is pass or blocking.
            Verdict::Environment | Verdict::RealFailure => {}
        }
        condition.checked_at = Some(now);
        let retry = condition.review_retry.get_or_insert_default();
        note.reviewed_head = retry.active_head.take();
        if note.budget.is_none() {
            note.budget = retry.budget.clone().map(|mut b| {
                b.duration_secs = condition
                    .checked_at
                    .map_or(b.duration_secs, |at| (now - at).num_seconds().max(0) as u64);
                b
            });
        }
        retry.budget = note.budget.clone();
        retry.reviewed_head.clone_from(&note.reviewed_head);
        retry.rounds.push(note.clone());
        condition.verifier = Some(note);
        if let Some(retry) = &mut condition.review_retry {
            if evidence_only && !retry.requested {
                retry.post_delivery = false;
            }
            retry.round = None;
            retry.paused = false;
            for endpoint in retry.endpoints.values_mut() {
                endpoint.failures = 0;
                endpoint.retry_at = None;
            }
        }
        if evidence_only {
            repair::follow_up(state, &current).await?;
        }
        crate::orchestrator::save_ticket(state, current).await?
    };
    if let Some(endpoint) = db(state, move |store| store.get_session(me))
        .await?
        .and_then(|session| session.endpoint_profile_id)
    {
        crate::endpoint_routing::record(state, endpoint, None, None).await;
    }
    snapshots(|all| all.remove(&(ticket_id, index)));
    drop(review_dispatch);
    let condition = &saved.acceptance[index];
    let answer = match verdict {
        Verdict::Pass | Verdict::Blocking if saved.stage == TicketStage::Delivered => {
            json!({ "recorded": verdict.as_str(), "next": "Recorded as post-delivery evidence." })
        }
        Verdict::Pass if !condition.met => {
            json!({ "recorded": "pass", "next": "Recorded. A follow-up review was already requested." })
        }
        Verdict::Pass => {
            crate::orchestrator::condition_met(state, saved.clone()).await?;
            json!({ "recorded": "pass", "next": "Recorded. Nothing more is needed for this condition." })
        }
        Verdict::Blocking => {
            repair::reconcile(state, ticket_id).await?;
            json!({ "recorded": "blocking", "next": "Recorded. Tendly handles the next step." })
        }
        Verdict::Environment | Verdict::RealFailure => unreachable!("refused above"),
    };
    crate::scheduler::wake();
    Ok(answer)
}

// ---------------------------------------------------------------------------
// Review budget tracking and timeout hook (REPORT-LOOP integration point).

struct ActiveReviewBudget {
    ticket_id: TicketId,
    round_id: Uuid,
    started_at: DateTime<Utc>,
    max_tool_calls: usize,
    max_duration_secs: u64,
    seen_tool_ids: HashSet<String>,
    warning_sent: bool,
    limit_reached: bool,
    timed_out: bool,
    watcher: Option<tokio::task::AbortHandle>,
}

impl ActiveReviewBudget {
    fn snapshot(&self, now: DateTime<Utc>) -> ReviewBudgetUsage {
        ReviewBudgetUsage {
            tool_calls: self.seen_tool_ids.len(),
            max_tool_calls: self.max_tool_calls,
            duration_secs: (now - self.started_at).num_seconds().max(0) as u64,
            max_duration_secs: self.max_duration_secs,
            warning_sent: self.warning_sent,
            limit_reached: self.limit_reached,
            timed_out: self.timed_out,
        }
    }
}

static BUDGET_TRACKERS: LazyLock<Mutex<HashMap<SessionId, ActiveReviewBudget>>> =
    LazyLock::new(Mutex::default);

fn budgets<T>(use_it: impl FnOnce(&mut HashMap<SessionId, ActiveReviewBudget>) -> T) -> T {
    use_it(&mut BUDGET_TRACKERS.lock().expect("review budgets"))
}

fn warning_tool_threshold(max_tool_calls: usize) -> usize {
    if max_tool_calls <= 1 {
        1
    } else {
        (max_tool_calls * 4 / 5).max(1).min(max_tool_calls - 1)
    }
}

fn is_budget_limit_reached(reviewer: SessionId) -> bool {
    budgets(|all| all.get(&reviewer).is_some_and(|b| b.limit_reached))
}

pub(crate) fn live_budget(ticket_id: TicketId) -> Option<ReviewBudgetUsage> {
    let now = Utc::now();
    budgets(|all| {
        all.values()
            .find(|b| b.ticket_id == ticket_id)
            .map(|b| b.snapshot(now))
    })
}

pub(crate) fn clear_budget_for_ticket(ticket_id: TicketId) {
    let removed = budgets(|all| {
        let keys: Vec<SessionId> = all
            .iter()
            .filter(|(_, b)| b.ticket_id == ticket_id)
            .map(|(k, _)| *k)
            .collect();
        keys.into_iter()
            .filter_map(|k| all.remove(&k))
            .collect::<Vec<_>>()
    });
    for entry in removed {
        if let Some(watcher) = entry.watcher {
            watcher.abort();
        }
    }
}

fn clear_budget_for_round(reviewer: SessionId, round: Option<Uuid>) -> Option<ReviewBudgetUsage> {
    let now = Utc::now();
    let removed = budgets(|all| {
        let matches = all
            .get(&reviewer)
            .is_some_and(|b| round.is_none_or(|id| id == b.round_id));
        matches.then(|| all.remove(&reviewer)).flatten()
    })?;
    if let Some(watcher) = &removed.watcher {
        watcher.abort();
    }
    Some(removed.snapshot(now))
}

#[allow(clippy::too_many_arguments)]
fn start_budget_tracking(
    state: &AppState,
    ticket_id: TicketId,
    reviewer: SessionId,
    round_id: Uuid,
    started_at: DateTime<Utc>,
    max_tool_calls: usize,
    max_duration_secs: u64,
) {
    clear_budget_for_ticket(ticket_id);
    let handle = tokio::spawn(watch_review_duration(
        state.clone(),
        ticket_id,
        reviewer,
        round_id,
        started_at,
        max_duration_secs,
    ))
    .abort_handle();
    let replaced = budgets(|all| {
        all.insert(
            reviewer,
            ActiveReviewBudget {
                ticket_id,
                round_id,
                started_at,
                max_tool_calls,
                max_duration_secs,
                seen_tool_ids: HashSet::new(),
                warning_sent: false,
                limit_reached: false,
                timed_out: false,
                watcher: Some(handle),
            },
        )
    });
    if let Some(old) = replaced
        && let Some(watcher) = old.watcher
    {
        watcher.abort();
    }
}

async fn persist_budget(
    state: &AppState,
    ticket_id: TicketId,
    round_id: Uuid,
    budget: ReviewBudgetUsage,
) {
    let _change = CHANGES.lock().await;
    let Ok(mut current) = crate::orchestrator::ticket_record(state, ticket_id).await else {
        return;
    };
    if !reviewing(&current) {
        return;
    }
    let mut changed = false;
    for condition in &mut current.acceptance {
        if condition.check == AcceptanceCheck::Review
            && let Some(retry) = &mut condition.review_retry
            && retry.round.is_some_and(|r| r.id == round_id)
        {
            retry.budget = Some(budget.clone());
            changed = true;
        }
    }
    if changed {
        let _ = crate::orchestrator::save_ticket(state, current).await;
    }
}

pub(crate) async fn note_reviewer_tool_call(state: &AppState, reviewer: SessionId, event: &Value) {
    let tool_id = event["id"].as_str().unwrap_or_default();
    if tool_id.is_empty() {
        return;
    }
    let now = Utc::now();
    let action = budgets(|all| {
        let tracker = all.get_mut(&reviewer)?;
        if !tracker.seen_tool_ids.insert(tool_id.to_owned()) {
            return None;
        }
        let count = tracker.seen_tool_ids.len();
        let warn_at = warning_tool_threshold(tracker.max_tool_calls);
        let notice = if !tracker.limit_reached && count >= tracker.max_tool_calls {
            tracker.limit_reached = true;
            tracker.warning_sent = true;
            Some((
                true,
                format!(
                    "Tendly review budget reached: {count}/{} tool calls used ({}s/{}s). Stop exploring and call tendly_verdict immediately. You may set limited: true and list uncovered areas in uncovered.",
                    tracker.max_tool_calls,
                    (now - tracker.started_at).num_seconds().max(0),
                    tracker.max_duration_secs,
                ),
            ))
        } else if !tracker.warning_sent && count >= warn_at {
            tracker.warning_sent = true;
            Some((
                false,
                format!(
                    "Tendly review budget notice: {count}/{} tool calls used ({}s/{}s). Wrap up soon and call tendly_verdict.",
                    tracker.max_tool_calls,
                    (now - tracker.started_at).num_seconds().max(0),
                    tracker.max_duration_secs,
                ),
            ))
        } else {
            None
        };
        notice.map(|(persist_it, msg)| {
            (
                tracker.ticket_id,
                tracker.round_id,
                tracker.snapshot(now),
                persist_it,
                msg,
            )
        })
    });
    if let Some((ticket_id, round_id, budget, _persist, message)) = action {
        persist_budget(state, ticket_id, round_id, budget).await;
        nudge_later(state.clone(), reviewer, message);
    }
}

fn nudge_later(state: AppState, reviewer: SessionId, message: String) {
    let task: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(
        async move {
            if let Err(error) = crate::conversations::nudge_running(&state, reviewer, message).await
            {
                tracing::debug!(session = %reviewer, "could not nudge reviewer budget: {}", error.message);
            }
        },
    );
    tokio::spawn(task);
}

async fn watch_review_duration(
    state: AppState,
    ticket_id: TicketId,
    reviewer: SessionId,
    round_id: Uuid,
    started_at: DateTime<Utc>,
    max_duration_secs: u64,
) {
    let total_ms = max_duration_secs.saturating_mul(1_000).max(1);
    let warn_ms = (total_ms * 70 / 100).max(1);
    let limit_ms = (total_ms * 90 / 100).max(warn_ms);

    let elapsed_ms = (Utc::now() - started_at).num_milliseconds().max(0) as u64;
    if elapsed_ms < warn_ms {
        tokio::time::sleep(Duration::from_millis(warn_ms - elapsed_ms)).await;
    }
    let warn_action = budgets(|all| {
        let tracker = all.get_mut(&reviewer)?;
        if tracker.round_id != round_id || tracker.warning_sent {
            return None;
        }
        tracker.warning_sent = true;
        let now = Utc::now();
        let snap = tracker.snapshot(now);
        let msg = format!(
            "Tendly review budget notice: {}s/{}s elapsed ({}/{} tool calls). Wrap up soon and call tendly_verdict.",
            snap.duration_secs, snap.max_duration_secs, snap.tool_calls, snap.max_tool_calls
        );
        Some((snap, msg))
    });
    if let Some((snap, msg)) = warn_action {
        persist_budget(&state, ticket_id, round_id, snap).await;
        let _ = crate::conversations::nudge_running(&state, reviewer, msg).await;
    }

    let elapsed_ms = (Utc::now() - started_at).num_milliseconds().max(0) as u64;
    if elapsed_ms < limit_ms {
        tokio::time::sleep(Duration::from_millis(limit_ms - elapsed_ms)).await;
    }
    let limit_action = budgets(|all| {
        let tracker = all.get_mut(&reviewer)?;
        if tracker.round_id != round_id || tracker.limit_reached {
            return None;
        }
        tracker.limit_reached = true;
        tracker.warning_sent = true;
        let now = Utc::now();
        let snap = tracker.snapshot(now);
        let msg = format!(
            "Tendly review budget nearly exhausted: {}s/{}s elapsed ({}/{} tool calls). Stop exploring and call tendly_verdict immediately (you may set limited: true and list uncovered areas in uncovered).",
            snap.duration_secs, snap.max_duration_secs, snap.tool_calls, snap.max_tool_calls
        );
        Some((snap, msg))
    });
    if let Some((snap, msg)) = limit_action {
        persist_budget(&state, ticket_id, round_id, snap).await;
        let _ = crate::conversations::nudge_running(&state, reviewer, msg).await;
    }

    let elapsed_ms = (Utc::now() - started_at).num_milliseconds().max(0) as u64;
    if elapsed_ms < total_ms {
        tokio::time::sleep(Duration::from_millis(total_ms - elapsed_ms)).await;
    }
    let timed_out = budgets(|all| {
        let matches = all
            .get(&reviewer)
            .is_some_and(|b| b.round_id == round_id && !b.timed_out);
        if !matches {
            return None;
        }
        let mut tracker = all.remove(&reviewer)?;
        tracker.timed_out = true;
        tracker.limit_reached = true;
        tracker.warning_sent = true;
        Some(tracker.snapshot(Utc::now()))
    });
    if let Some(budget) = timed_out
        && let Err(error) = handle_unsubmitted_verdict(
            &state,
            ticket_id,
            reviewer,
            round_id,
            UnsubmittedVerdictReason::BudgetTimeout(budget),
        )
        .await
    {
        tracing::warn!(
            ticket = %ticket_id,
            reviewer = %reviewer,
            "could not handle timed-out review without verdict: {}",
            error.message
        );
    }
}

/// Reason a reviewer exited or timed out without submitting `tendly_verdict`.
pub(crate) enum UnsubmittedVerdictReason {
    BudgetTimeout(ReviewBudgetUsage),
}

/// Hook for handling a reviewer that failed to submit a verdict before timing
/// out. When REPORT-LOOP's unsubmitted-verdict handler lands, connect it here.
pub(crate) async fn handle_unsubmitted_verdict(
    state: &AppState,
    ticket_id: TicketId,
    reviewer: SessionId,
    round_id: Uuid,
    reason: UnsubmittedVerdictReason,
) -> Result<(), ApiError> {
    let UnsubmittedVerdictReason::BudgetTimeout(budget) = reason;
    let (ticket, failures) = {
        let _change = CHANGES.lock().await;
        let mut current = crate::orchestrator::ticket_record(state, ticket_id).await?;
        if !reviewing(&current) {
            return Ok(());
        }
        let mut matched = false;
        let mut failures = Vec::new();
        let now = Utc::now();
        for condition in &mut current.acceptance {
            if !is_running_review(condition) {
                continue;
            }
            let same_round = condition
                .review_retry
                .as_ref()
                .and_then(|r| r.round)
                .is_some_and(|r| r.id == round_id && r.reviewer == reviewer);
            if !same_round {
                continue;
            }
            matched = true;
            let retry = condition.review_retry.get_or_insert_default();
            retry.round = None;
            retry.requested = false;
            retry.paused = true;
            retry.budget = Some(budget.clone());
            condition.status = AcceptanceStatus::Failed;
            condition.checked_at = Some(now);
            condition.output = Some(format!(
                "Review timed out without a verdict ({}/{} tools, {}s/{}s). Recheck to try again.",
                budget.tool_calls,
                budget.max_tool_calls,
                budget.duration_secs,
                budget.max_duration_secs
            ));
            let mut item = crate::orchestrator::failed_item(condition);
            item.analysis = Some(
                "The reviewer hit the duration budget without submitting a verdict. Automatic retries are paused; recheck or accept manually."
                    .into(),
            );
            failures.push(item);
        }
        if !matched {
            return Ok(());
        }
        let saved = crate::orchestrator::save_ticket(state, current).await?;
        (saved, failures)
    };
    if crate::agent::live(state, reviewer) {
        let _ = state.chats.stop(reviewer).await;
    }
    tell_brain(state, &ticket, failures).await;
    crate::scheduler::wake();
    Ok(())
}
