//! Taking back the disk space of finished tickets' worktrees.
//!
//! Only a worktree Tendly made for a ticket and recorded as it did
//! (`ticket_worktrees`, and its id in the worktree's own Git directory) is
//! ever cleaned up by itself. One from before that record existed is listed,
//! and goes only when the person asks. The rules are in docs/api.md
//! ("Worktree cleanup"); in short: nothing uncommitted, untracked, ignored
//! but not rebuildable, or committed only here is ever removed, and nothing a
//! session or an open ticket may still need.
//!
//! What may go is decided twice: once to list it, and again, from nothing
//! remembered, with the operations lock held just before it goes, so no
//! session starts there meanwhile. Build output is only renamed under the
//! lock and deleted after it, since deleting gigabytes takes a while.
//!
//! Sessions stay bound to a worktree removed here. Reopening one is then
//! refused (`checkouts::session_cwd`) rather than letting a finished worker
//! go on in the person's own checkout.
use crate::{
    ApiError, AppState, Result,
    agent::{Caller, text, tool},
    db, root,
    workspace_io::{self, GIT_TIMEOUT, GitWorktree, git_text, run_git},
};
use axum::{
    Json, Router,
    extract::{Path as UrlPath, State},
    routing::get,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration as StdDuration, Instant},
};
use tendly_domain::{AgentRole, Session, SessionId, Ticket, TicketId, TicketStage, WorkspaceId};
use tendly_persistence::TicketWorktree;
use uuid::Uuid;

/// Directories a build makes again. One is removed only where Git ignores it
/// as a whole and tracks nothing in it.
const REBUILDABLE: [&str; 8] = [
    "target",
    "node_modules",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".turbo",
    ".gradle",
];
/// How long the worktree of finished work stays once its commits are safe.
const KEEP_DAYS: i64 = 3;
const FIRST_SWEEP: StdDuration = StdDuration::from_secs(5 * 60);
const SWEEP_INTERVAL: StdDuration = StdDuration::from_secs(30 * 60);
/// When a worktree that could not go is looked at again.
const LOOK_AGAIN_HOURS: i64 = 6;
/// How long a listing may reuse what Git said, and a size stays good.
const FACTS_TTL: StdDuration = StdDuration::from_secs(60);
const SIZE_TTL: StdDuration = StdDuration::from_secs(30 * 60);
/// Changes to tickets wait this long at most for a cleanup, and the reverse.
/// Bounded because others take this lock and `operations` in either order.
const LEDGER_WAIT: StdDuration = StdDuration::from_secs(2);
const MAX_PATHS: usize = 200;
const MAX_NAMES: usize = 20;
/// In the worktree's own Git directory, holding its record's id.
const MARKER: &str = "tendly-ticket-worktree";
/// Beside the worktrees: build output on its way out.
const TRASH: &str = ".tendly-trash";

type FactsByPath = HashMap<String, (Instant, Arc<Facts>)>;

/// One cleanup at a time.
static CLEANING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static FACTS: LazyLock<Mutex<FactsByPath>> = LazyLock::new(Mutex::default);
static SIZES: LazyLock<Mutex<HashMap<String, Sized>>> = LazyLock::new(Mutex::default);
static PENDING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
static MEASURER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static NEXT_LOOK: LazyLock<Mutex<HashMap<Uuid, DateTime<Utc>>>> = LazyLock::new(Mutex::default);

/// Record a worktree just made for a ticket. One that cannot be recorded is
/// left out of automatic cleanup, which is no reason to fail the ticket.
pub(crate) async fn record(
    state: &AppState,
    workspace_id: WorkspaceId,
    ticket_id: TicketId,
    made: &crate::checkouts::Isolated,
) {
    let (Some(path), Some(branch)) = (&made.checkout.path, &made.checkout.branch) else {
        return;
    };
    let recorded = async {
        let tree = Path::new(path);
        let row = TicketWorktree {
            id: Uuid::new_v4(),
            path: path.clone(),
            workspace_id,
            ticket_id,
            branch: branch.clone(),
            base: made.base.clone(),
            base_commit: said(tree, &["rev-parse", "--verify", "HEAD"]).await?,
            created_at: Utc::now(),
        };
        let admin = said(tree, &["rev-parse", "--absolute-git-dir"]).await?;
        tokio::fs::write(Path::new(&admin).join(MARKER), row.id.to_string())
            .await
            .map_err(ApiError::internal)?;
        db(state, move |store| store.record_ticket_worktree(&row)).await
    };
    if let Err(error) = recorded.await {
        tracing::warn!(worktree = %path, "ticket worktree was not recorded for cleanup: {}", error.message);
    }
}

/// What Git answered; a refusal is an error, never an empty answer.
async fn said(root: &Path, args: &[&str]) -> Result<String> {
    git_text(root, args)
        .await?
        .ok_or_else(|| ApiError::conflict(format!("git {} failed", args[0])))
}

async fn raw(root: &Path, args: &[&str]) -> Result<String> {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (stdout, stderr, success) = run_git(root, args, GIT_TIMEOUT).await?;
    if !success {
        return Err(ApiError::conflict(workspace_io::git_error(&stderr)));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// What a worktree holds, as Git and the disk say.
#[derive(Debug, Default)]
struct Facts {
    marker: Option<String>,
    locked: bool,
    operation: bool,
    branch: Option<String>,
    head: String,
    uncommitted: bool,
    untracked: bool,
    /// Changed files Git was told not to look at, or that it may be hiding.
    hidden: bool,
    /// Rebuildable directories, relative.
    artifacts: Vec<String>,
    /// Other ignored files, by name only.
    ignored: Vec<String>,
    /// No commit past the one it started at.
    unchanged: bool,
    /// Every commit is on a remote or in the base.
    saved: bool,
}

/// Whether every step from `root` to `relative` is a directory of its own,
/// not a link to one.
fn real_directory(root: &Path, relative: &str) -> bool {
    let mut current = root.to_owned();
    Path::new(relative).components().all(|part| {
        current.push(part);
        matches!(part, std::path::Component::Normal(_))
            && std::fs::symlink_metadata(&current).is_ok_and(|meta| meta.is_dir())
    })
}

async fn facts(
    repo: &Path,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    base_commit: Option<&str>,
) -> Result<Facts> {
    let tree = Path::new(path);
    let admin = PathBuf::from(said(tree, &["rev-parse", "--absolute-git-dir"]).await?);
    let mut facts = Facts {
        marker: tokio::fs::read_to_string(admin.join(MARKER)).await.ok(),
        locked: admin.join("locked").exists(),
        operation: workspace_io::git_operation(tree).await.is_some(),
        branch: git_text(tree, &["symbolic-ref", "--short", "-q", "HEAD"]).await?,
        head: said(tree, &["rev-parse", "--verify", "HEAD"]).await?,
        ..Facts::default()
    };
    // Spelled out, so no configuration of the person's hides anything.
    let status = raw(
        tree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--ignore-submodules=none",
        ],
    )
    .await?;
    let mut entries = status.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let (Some(code), Some(name)) = (entry.get(..2), entry.get(3..)) else {
            facts.uncommitted = true;
            continue;
        };
        match code {
            "??" => facts.untracked = true,
            "!!" => {
                let directory = name.strip_suffix('/').filter(|directory| {
                    let last = directory.rsplit('/').next().unwrap_or_default();
                    REBUILDABLE.contains(&last) && real_directory(tree, directory)
                });
                match directory {
                    Some(directory)
                        if raw(tree, &["ls-files", "-z", "--", directory])
                            .await?
                            .is_empty() =>
                    {
                        facts.artifacts.push(directory.to_owned());
                    }
                    _ => facts.ignored.push(name.to_owned()),
                }
            }
            _ => {
                facts.uncommitted = true;
                // A rename is followed by the name it had.
                if code.contains(['R', 'C']) {
                    entries.next();
                }
            }
        }
    }
    facts.hidden = raw(tree, &["ls-files", "-v", "-z"])
        .await?
        .split('\0')
        .any(|entry| {
            let Some((tag, name)) = entry.split_once(' ') else {
                return false;
            };
            // Lower case is assume-unchanged. `S` is skip-worktree, which a
            // sparse checkout sets on files it leaves out.
            tag.starts_with(|c: char| c.is_ascii_lowercase())
                || (tag == "S" && std::fs::symlink_metadata(tree.join(name)).is_ok())
        });
    if facts.branch.is_none() || facts.branch.as_deref() != branch {
        return Ok(facts);
    }
    if let Some(start) = base_commit {
        let past = said(tree, &["rev-list", "--count", "HEAD", "--not", start]).await?;
        facts.unchanged = past == "0";
    }
    facts.saved = facts.unchanged
        || said(tree, &["rev-list", "--count", "HEAD", "--not", "--remotes"]).await? == "0"
        || merged(repo, branch.unwrap_or_default(), base).await?;
    Ok(facts)
}

/// Whether the branch's work is in its base or the repository's main branch,
/// squashed or not. Anything Git cannot tell counts as not merged.
async fn merged(repo: &Path, branch: &str, base: Option<&str>) -> Result<bool> {
    let fallback = workspace_io::cleanup_base(repo).await?;
    for base in [base, fallback.as_deref()].into_iter().flatten() {
        if base == branch {
            continue;
        }
        if let Ok(commit) = workspace_io::valid_rev(repo, base).await
            && workspace_io::merged_into(repo, &commit, branch)
                .await?
                .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    InUse,
    Removable,
    ArtifactsOnly,
    NeedsDecision,
}

/// One worktree, and what may become of it.
struct Assessed {
    tree: GitWorktree,
    ticket: Option<Ticket>,
    sessions: Vec<Session>,
    record: Option<TicketWorktree>,
    /// Made for a ticket before Tendly kept a record.
    legacy: bool,
    status: Status,
    reasons: Vec<&'static str>,
    auto_at: Option<DateTime<Utc>>,
    facts: Option<Arc<Facts>>,
    /// Its rebuildable directories may go now.
    artifacts_may_go: bool,
}

impl Assessed {
    fn artifacts(&self) -> &[String] {
        self.facts.as_ref().map_or(&[], |facts| &facts.artifacts)
    }
    /// What a cleanup now would free, once measured.
    fn reclaimable(&self, size: Option<&Sized>) -> Option<u64> {
        match self.status {
            Status::Removable => size.map(|size| size.total),
            _ if self.artifacts_may_go && !self.artifacts().is_empty() => {
                size.map(|size| size.artifact_bytes)
            }
            _ => Some(0),
        }
    }
}

/// What the ledger knows, read once for a whole listing.
struct Ledger {
    sessions: Vec<Session>,
    records: Vec<TicketWorktree>,
    workspaces: Vec<PathBuf>,
}

async fn ledger(state: &AppState) -> Result<Ledger> {
    db(state, |store| {
        Ok(Ledger {
            sessions: store.list_sessions(None)?,
            records: store.ticket_worktrees()?,
            workspaces: store
                .list_workspaces()?
                .into_iter()
                .map(|workspace| {
                    dunce::canonicalize(&workspace.root_path)
                        .unwrap_or_else(|_| workspace.root_path.into())
                })
                .collect(),
        })
    })
    .await
}

fn finished(ticket: &Ticket) -> bool {
    matches!(
        ticket.stage,
        TicketStage::Delivered | TicketStage::Cancelled
    )
}

/// Apply the rules to one worktree. `fresh` asks Git again whatever a listing
/// remembers.
async fn assess(
    state: &AppState,
    repo: &Path,
    ledger: &Ledger,
    all: &[GitWorktree],
    tree: &GitWorktree,
    now: DateTime<Utc>,
    fresh: bool,
) -> Result<Assessed> {
    let place = Path::new(&tree.path);
    let sessions: Vec<Session> = ledger
        .sessions
        .iter()
        .filter(|session| session.checkout_path.as_deref() == Some(tree.path.as_str()))
        .cloned()
        .collect();
    let record = ledger
        .records
        .iter()
        .find(|record| record.path == tree.path)
        .cloned();
    let ids: Vec<(SessionId, bool)> = sessions
        .iter()
        .map(|session| (session.id, session.checkout_base.is_some()))
        .collect();
    let recorded = record.as_ref().map(|record| record.ticket_id);
    // Its own ticket, and every ticket whose worker works there.
    let (own, others) = db(state, move |store| {
        let (mut own, mut others) = (None, Vec::new());
        if let Some(id) = recorded {
            own = store.ticket(id)?;
        }
        for (session, isolated) in ids {
            if let Some(ticket) = store.ticket_of_session(session)? {
                if own.is_none() && recorded.is_none() && isolated && ticket.isolated {
                    own = Some(ticket.clone());
                }
                others.push(ticket);
            }
        }
        Ok((own, others))
    })
    .await?;
    let branch = match (&record, &own) {
        (Some(record), _) => Some(record.branch.clone()),
        (None, Some(ticket)) => sessions
            .iter()
            .find(|session| Some(session.id) == ticket.session_id)
            .and_then(|session| session.checkout_branch.clone()),
        _ => None,
    };
    let legacy = record.is_none()
        && own.is_some()
        && branch
            .as_deref()
            .is_some_and(|name| name.starts_with("tendly/"));
    let mut assessed = Assessed {
        tree: tree.clone(),
        sessions,
        record,
        legacy,
        status: Status::InUse,
        reasons: Vec::new(),
        auto_at: None,
        facts: None,
        artifacts_may_go: false,
        ticket: own,
    };
    let reasons = &mut assessed.reasons;

    if crate::checkouts::running(state, &assessed.sessions) > 0 {
        reasons.push("session_running");
    }
    if crate::worktree_setup::preparing(state, &tree.path) {
        reasons.push("preparing");
    }
    let tickets = || assessed.ticket.iter().chain(&others);
    if tickets().any(|ticket| !finished(ticket)) {
        reasons.push("ticket_active");
    }
    if tickets().any(|ticket| {
        finished(ticket)
            && (crate::verifier::review_endable(ticket)
                || crate::orchestrator::ticket_check_running(ticket.id))
    }) {
        reasons.push("review_open");
    }
    if let Some(id) = assessed.ticket.as_ref().map(|ticket| ticket.id) {
        let name = branch.clone().unwrap_or_default();
        if db(state, move |store| store.ticket_needed(id, &name)).await? {
            reasons.push("needed_by_ticket");
        }
    }
    if ledger.workspaces.iter().any(|root| root.starts_with(place)) {
        reasons.push("workspace_root");
    }
    if all
        .iter()
        .any(|other| other.path != tree.path && Path::new(&other.path).starts_with(place))
    {
        reasons.push("nested_worktree");
    }
    if !reasons.is_empty() {
        return Ok(assessed);
    }

    assessed.status = Status::NeedsDecision;
    let ticket = match &assessed.ticket {
        Some(ticket) if assessed.record.is_some() || legacy => ticket,
        _ => {
            reasons.push("not_managed");
            return Ok(assessed);
        }
    };
    if legacy {
        reasons.push("legacy");
    }
    match workspace_io::check_worktree_for_removal(place).await {
        Ok(true) => {}
        Ok(false) => {
            reasons.push("missing");
            return Ok(assessed);
        }
        Err(_) => {
            reasons.push("unsafe_path");
            return Ok(assessed);
        }
    }
    let remembered = (!fresh)
        .then(|| {
            FACTS
                .lock()
                .expect("worktree facts")
                .get(&tree.path)
                .cloned()
        })
        .flatten()
        .filter(|(at, _)| at.elapsed() < FACTS_TTL);
    let facts = match remembered {
        Some((_, facts)) => facts,
        None => {
            let (base, start) = match &assessed.record {
                Some(record) => (Some(&record.base), Some(&record.base_commit)),
                None => (
                    assessed
                        .sessions
                        .iter()
                        .find_map(|session| session.checkout_base.as_ref()),
                    ticket.review_base.as_ref(),
                ),
            };
            match facts(
                repo,
                &tree.path,
                branch.as_deref(),
                base.map(String::as_str),
                start.map(String::as_str),
            )
            .await
            {
                Ok(found) => {
                    let found = Arc::new(found);
                    FACTS
                        .lock()
                        .expect("worktree facts")
                        .insert(tree.path.clone(), (Instant::now(), found.clone()));
                    found
                }
                Err(error) => {
                    tracing::warn!(worktree = %tree.path, "worktree could not be checked for cleanup: {}", error.message);
                    reasons.push("check_failed");
                    return Ok(assessed);
                }
            }
        }
    };
    // Another worktree made where the recorded one was.
    if let Some(record) = &assessed.record
        && facts.marker.as_deref().map(str::trim) != Some(record.id.to_string().as_str())
    {
        reasons.push("not_managed");
        return Ok(assessed);
    }
    assessed.artifacts_may_go = true;
    let on_branch = facts.branch.is_some() && facts.branch == branch;
    let held = reasons.len();
    for (holds, reason) in [
        (facts.locked, "locked"),
        (facts.operation, "git_operation"),
        (facts.uncommitted, "uncommitted_changes"),
        (facts.untracked, "untracked_files"),
        (facts.hidden, "hidden_changes"),
        (!facts.ignored.is_empty(), "ignored_files"),
        (!on_branch, "branch_changed"),
        (on_branch && !facts.saved, "local_commits"),
    ] {
        if holds {
            reasons.push(reason);
        }
    }
    if reasons.len() == held {
        // A ticket's last change is its end: nothing changes it afterwards.
        let due = if facts.unchanged {
            ticket.updated_at
        } else {
            ticket.updated_at + Duration::days(KEEP_DAYS)
        };
        if now >= due {
            assessed.status = Status::Removable;
        } else {
            assessed.status = Status::ArtifactsOnly;
            reasons.push("waiting_period");
        }
        assessed.auto_at = (!legacy).then_some(due);
    }
    assessed.facts = Some(facts);
    Ok(assessed)
}

// ---------------------------------------------------------------------------
// Sizes.

#[derive(Debug, Clone)]
struct Sized {
    at: Instant,
    total: u64,
    artifacts: Vec<String>,
    artifact_bytes: u64,
}

/// Bytes on disk under `path`, links not followed. A file linked twice in
/// here counts once; one also linked from elsewhere (a pnpm store) counts,
/// so this is an estimate of what removing it frees.
fn disk_usage(path: &Path) -> u64 {
    let mut total = 0;
    #[cfg(unix)]
    let mut linked = HashSet::new();
    let mut left = vec![path.to_owned()];
    while let Some(path) = left.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&path)
        {
            left.extend(entries.flatten().map(|entry| entry.path()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.is_dir() || meta.nlink() < 2 || linked.insert((meta.dev(), meta.ino())) {
                total += meta.blocks() * 512;
            }
        }
        #[cfg(not(unix))]
        {
            total += meta.len();
        }
    }
    total
}

/// Measure in the background, one worktree at a time.
fn measure(wanted: Vec<(String, Vec<String>)>) {
    let new: Vec<_> = {
        let mut pending = PENDING.lock().expect("pending sizes");
        wanted
            .into_iter()
            .filter(|(path, _)| pending.insert(path.clone()))
            .collect()
    };
    if new.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let _turn = MEASURER.acquire().await;
        for (path, artifacts) in new {
            let place = path.clone();
            let measured = tokio::task::spawn_blocking(move || {
                let tree = Path::new(&place);
                let artifact_bytes = artifacts
                    .iter()
                    .map(|directory| disk_usage(&tree.join(directory)))
                    .sum();
                Sized {
                    at: Instant::now(),
                    total: disk_usage(tree),
                    artifacts,
                    artifact_bytes,
                }
            })
            .await;
            if let Ok(size) = measured {
                SIZES.lock().expect("sizes").insert(path.clone(), size);
            }
            PENDING.lock().expect("pending sizes").remove(&path);
        }
    });
}

/// The last size, and whether it should be taken again.
fn size_of(entry: &Assessed) -> (Option<Sized>, bool) {
    let size = SIZES.lock().expect("sizes").get(&entry.tree.path).cloned();
    let size = size.filter(|size| {
        entry
            .facts
            .as_ref()
            .is_none_or(|facts| facts.artifacts == size.artifacts)
    });
    let stale = size
        .as_ref()
        .is_none_or(|size| size.at.elapsed() > SIZE_TTL);
    (size, stale)
}

fn forget_readings(path: &str) {
    FACTS.lock().expect("worktree facts").remove(path);
    SIZES.lock().expect("sizes").remove(path);
}

// ---------------------------------------------------------------------------
// Listing.

async fn assess_all(
    state: &AppState,
    repo: &Path,
    all: &[GitWorktree],
    shown: &[GitWorktree],
) -> Result<Vec<Assessed>> {
    let ledger = ledger(state).await?;
    let now = Utc::now();
    let mut entries = Vec::with_capacity(shown.len());
    for tree in shown {
        entries.push(assess(state, repo, &ledger, all, tree, now, false).await?);
    }
    Ok(entries)
}

fn view(entry: &Assessed, size: Option<&Sized>) -> Value {
    let mut view = json!({
        "path": entry.tree.path,
        "branch": entry.tree.branch,
        "ticket": entry.ticket.as_ref().map(|ticket| json!({
            "id": ticket.id, "key": ticket.key, "title": ticket.title, "stage": ticket.stage,
        })),
        "size_bytes": size.map(|size| size.total),
        "reclaimable_bytes": entry.reclaimable(size),
        "status": entry.status,
        "reasons": entry.reasons,
        "auto_at": entry.auto_at,
    });
    if let Some(facts) = &entry.facts
        && !facts.ignored.is_empty()
    {
        view["ignored_files"] = json!(facts.ignored.iter().take(MAX_NAMES).collect::<Vec<_>>());
    }
    view
}

/// Every added worktree of a workspace's repository, in one order.
async fn added(repo: &Path) -> Result<(Vec<GitWorktree>, Vec<GitWorktree>)> {
    let all = workspace_io::git_branches(repo).await?.worktrees;
    let mut shown: Vec<_> = all.iter().filter(|tree| !tree.main).cloned().collect();
    shown.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((all, shown))
}

/// The views, with sizes as far as they are known and the rest under way.
fn views(state: &AppState, entries: &[Assessed]) -> (Vec<Value>, bool) {
    let mut wanted = Vec::new();
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let (size, stale) = size_of(entry);
        if stale && !entry.reasons.contains(&"missing") {
            wanted.push((entry.tree.path.clone(), entry.artifacts().to_vec()));
        }
        let mut row = view(entry, size.as_ref());
        row["sessions"] = entry
            .sessions
            .iter()
            .map(|session| {
                json!({
                    "id": session.id,
                    "title": session.title,
                    "running": crate::checkouts::running(state, std::slice::from_ref(session)) > 0,
                })
            })
            .collect();
        rows.push(row);
    }
    let measuring = !wanted.is_empty();
    measure(wanted);
    (rows, measuring)
}

async fn list(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<WorkspaceId>,
) -> Result<Json<Value>> {
    let repo = root(&state, id).await?;
    let (all, shown) = added(&repo).await?;
    let entries = assess_all(&state, &repo, &all, &shown).await?;
    let (rows, measuring) = views(&state, &entries);
    let reclaimable: Option<u64> = rows
        .iter()
        .map(|row| row["reclaimable_bytes"].as_u64())
        .sum();
    Ok(Json(json!({
        "worktrees": rows,
        "reclaimable_bytes": reclaimable,
        "measuring": measuring,
    })))
}

// ---------------------------------------------------------------------------
// Cleaning.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Artifacts,
    Worktree,
}

/// Who asked. A worktree from before the record goes only for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    Person,
    Brain,
    Tendly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Removed,
    ArtifactsRemoved,
    Skipped,
}

#[derive(Debug, Serialize)]
struct Cleaned {
    path: String,
    outcome: Outcome,
    freed_bytes: u64,
    reason: Option<&'static str>,
}

fn skipped(path: &str, reason: &'static str) -> Cleaned {
    Cleaned {
        path: path.to_owned(),
        outcome: Outcome::Skipped,
        freed_bytes: 0,
        reason: Some(reason),
    }
}

/// Move rebuildable directories out of a worktree, beside it, to delete later.
/// Returns where each went; stops at the first that cannot be moved.
fn set_aside(tree: &Path, directories: &[String]) -> (Vec<PathBuf>, std::io::Result<()>) {
    let mut moved = Vec::new();
    let mut run = || {
        let trash = tree
            .parent()
            .ok_or(std::io::ErrorKind::NotFound)?
            .join(TRASH);
        match std::fs::create_dir(&trash) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        if !std::fs::symlink_metadata(&trash)?.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
        for directory in directories {
            if !real_directory(tree, directory) {
                return Err(std::io::ErrorKind::NotADirectory.into());
            }
            let to = trash.join(Uuid::new_v4().to_string());
            std::fs::rename(tree.join(directory), &to)?;
            moved.push(to);
        }
        Ok(())
    };
    let outcome = run();
    (moved, outcome)
}

/// Delete what was set aside; how much that freed.
async fn delete(moved: Vec<PathBuf>) -> u64 {
    tokio::task::spawn_blocking(move || {
        moved
            .iter()
            .map(|path| {
                let size = disk_usage(path);
                match std::fs::remove_dir_all(path) {
                    Ok(()) => size,
                    Err(error) => {
                        tracing::warn!(%error, path = %path.display(), "build output was not deleted; it is tried again later");
                        size.saturating_sub(disk_usage(path))
                    }
                }
            })
            .sum()
    })
    .await
    .unwrap_or(0)
}

/// Delete what an earlier run set aside and did not get to.
async fn empty_trash(repo: &Path) {
    let Ok(all) = workspace_io::git_branches(repo).await else {
        return;
    };
    let Some(parent) = all
        .worktrees
        .iter()
        .find(|tree| tree.main)
        .and_then(|tree| workspace_io::worktree_path(Path::new(&tree.path), "x").ok())
        .and_then(|path| path.parent().map(Path::to_owned))
    else {
        return;
    };
    let trash = parent.join(TRASH);
    let left = tokio::task::spawn_blocking(move || {
        if !std::fs::symlink_metadata(&trash).is_ok_and(|meta| meta.is_dir()) {
            return Vec::new();
        }
        // Gone once empty; otherwise this does nothing.
        let _ = std::fs::remove_dir(&trash);
        std::fs::read_dir(&trash)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            // Only names given here.
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| Uuid::parse_str(name).is_ok())
            })
            .collect()
    })
    .await
    .unwrap_or_default();
    delete(left).await;
}

/// Clean one worktree if the rules allow it now. Never forces anything.
async fn clean(
    state: &AppState,
    repo: &Path,
    path: &str,
    mode: Mode,
    asker: Asker,
    now: DateTime<Utc>,
) -> Cleaned {
    let mut moved = Vec::new();
    let mut result = {
        // No session starts, and no ticket changes, until this is done.
        let _operations = state.operations.lock().await;
        let Ok(_changes) =
            tokio::time::timeout(LEDGER_WAIT, crate::orchestrator::CHANGES.lock()).await
        else {
            return skipped(path, "busy");
        };
        match clean_locked(state, repo, path, mode, asker, now, &mut moved).await {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(worktree = %path, "worktree was not cleaned up: {}", error.message);
                skipped(path, "failed")
            }
        }
    };
    if !moved.is_empty() {
        // Build output that did go counts, even when the rest had to stay.
        if result.outcome == Outcome::Skipped {
            result.outcome = Outcome::ArtifactsRemoved;
        }
        result.freed_bytes += delete(moved).await;
        if let Some(trash) = Path::new(path).parent().map(|parent| parent.join(TRASH)) {
            let _ = tokio::fs::remove_dir(trash).await;
        }
    }
    if result.outcome != Outcome::Skipped {
        forget_readings(path);
        tracing::info!(worktree = %path, outcome = ?result.outcome, freed = result.freed_bytes, by = ?asker, "worktree cleaned up");
    }
    result
}

async fn clean_locked(
    state: &AppState,
    repo: &Path,
    path: &str,
    mode: Mode,
    asker: Asker,
    now: DateTime<Utc>,
    moved: &mut Vec<PathBuf>,
) -> Result<Cleaned> {
    let all = workspace_io::git_branches(repo).await?.worktrees;
    let Some(tree) = all.iter().find(|tree| tree.path == path) else {
        return Ok(skipped(path, "not_a_worktree"));
    };
    if tree.main {
        return Ok(skipped(path, "main_checkout"));
    }
    let entry = assess(state, repo, &ledger(state).await?, &all, tree, now, true).await?;
    let why = |entry: &Assessed| {
        entry
            .reasons
            .iter()
            .copied()
            .find(|reason| *reason != "legacy")
            .unwrap_or("legacy")
    };
    if entry.legacy && asker != Asker::Person {
        return Ok(skipped(path, "legacy"));
    }
    let allowed = match mode {
        Mode::Artifacts => entry.artifacts_may_go,
        Mode::Worktree => entry.status == Status::Removable,
    };
    let (Some(before), true) = (&entry.facts, allowed) else {
        return Ok(skipped(path, why(&entry)));
    };
    if mode == Mode::Artifacts && before.artifacts.is_empty() {
        return Ok(skipped(path, "no_artifacts"));
    }
    if !before.artifacts.is_empty() {
        let (place, directories) = (PathBuf::from(path), before.artifacts.clone());
        let (gone, outcome) = tokio::task::spawn_blocking(move || set_aside(&place, &directories))
            .await
            .map_err(ApiError::internal)?;
        *moved = gone;
        outcome.map_err(|error| ApiError::conflict(error.to_string()))?;
    }
    if mode == Mode::Artifacts {
        return Ok(Cleaned {
            path: path.to_owned(),
            outcome: Outcome::ArtifactsRemoved,
            freed_bytes: 0,
            reason: None,
        });
    }
    // Once more: something outside Tendly may have written there meanwhile.
    let entry = assess(state, repo, &ledger(state).await?, &all, tree, now, true).await?;
    let same = entry
        .facts
        .as_ref()
        .is_some_and(|facts| facts.head == before.head && facts.artifacts.is_empty());
    if entry.status != Status::Removable || !same {
        return Ok(skipped(
            path,
            if entry.status == Status::Removable {
                "changed"
            } else {
                why(&entry)
            },
        ));
    }
    let place = PathBuf::from(path);
    let freed_bytes = tokio::task::spawn_blocking(move || disk_usage(&place))
        .await
        .unwrap_or(0);
    // Without force, Git itself refuses changed and untracked files again.
    workspace_io::git_worktree_remove(repo, path, false).await?;
    if let Some(id) = entry.record.as_ref().map(|record| record.id) {
        db(state, move |store| store.forget_ticket_worktree(id)).await?;
    }
    if before.unchanged
        && let Some(branch) = &before.branch
        && let Err(error) = drop_empty_branch(repo, branch, &before.head).await
    {
        tracing::warn!(%branch, "branch without work was kept: {}", error.message);
    }
    Ok(Cleaned {
        path: path.to_owned(),
        outcome: Outcome::Removed,
        freed_bytes,
        reason: None,
    })
}

/// Delete a task's branch that never had a commit and whose tip another ref
/// also holds. Its reflog is checked too: commits made and reset away are
/// still found there, and nowhere else.
async fn drop_empty_branch(repo: &Path, branch: &str, head: &str) -> Result<()> {
    let name = format!("refs/heads/{branch}");
    if !branch.starts_with("tendly/")
        || said(repo, &["rev-parse", "--verify", &name]).await? != head
        || !workspace_io::git_never_committed(repo, branch).await
    {
        return Ok(());
    }
    let exclude = format!("--exclude={name}");
    let own = said(
        repo,
        &["rev-list", "--count", &name, "--not", &exclude, "--all"],
    )
    .await?;
    if own == "0" {
        workspace_io::git_branch_delete(repo, branch, true).await?;
    }
    Ok(())
}

async fn clean_all(
    state: &AppState,
    repo: PathBuf,
    paths: Vec<String>,
    mode: Mode,
    asker: Asker,
) -> Result<Vec<Cleaned>> {
    // On its own task: a page that closes must not stop Git halfway.
    let state = state.clone();
    tokio::spawn(async move {
        let _turn = CLEANING.lock().await;
        let mut results = Vec::with_capacity(paths.len());
        for path in paths {
            results.push(clean(&state, &repo, &path, mode, asker, Utc::now()).await);
        }
        results
    })
    .await
    .map_err(ApiError::internal)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanInput {
    paths: Vec<String>,
    mode: Mode,
}

fn distinct<T: Clone + Eq + std::hash::Hash>(items: Vec<T>) -> Result<Vec<T>> {
    if items.is_empty() || items.len() > MAX_PATHS {
        return Err(ApiError::bad(format!(
            "Name between 1 and {MAX_PATHS} worktrees"
        )));
    }
    let mut seen = HashSet::new();
    Ok(items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect())
}

async fn clean_listed(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<WorkspaceId>,
    Json(input): Json<CleanInput>,
) -> Result<Json<Value>> {
    let paths = distinct(input.paths)?;
    let repo = root(&state, id).await?;
    let results = clean_all(&state, repo, paths, input.mode, Asker::Person).await?;
    Ok(Json(json!({ "results": results })))
}

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/workspaces/{id}/worktrees/cleanup",
        get(list).post(clean_listed),
    )
}

// ---------------------------------------------------------------------------
// By itself.

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_SWEEP).await;
        loop {
            if let Err(error) = sweep(&state, Utc::now()).await {
                tracing::warn!("worktree cleanup: {}", error.message);
            }
            tokio::time::sleep(SWEEP_INTERVAL).await;
        }
    });
}

/// Clean up what is due among the recorded worktrees. Those of open tickets
/// cost a look at the ledger and nothing on disk.
pub(crate) async fn sweep(state: &AppState, now: DateTime<Utc>) -> Result<()> {
    let _turn = CLEANING.lock().await;
    let records = db(state, |store| store.ticket_worktrees()).await?;
    NEXT_LOOK
        .lock()
        .expect("next looks")
        .retain(|_, next| *next > now);
    let mut emptied = HashSet::new();
    for record in records {
        if NEXT_LOOK
            .lock()
            .expect("next looks")
            .contains_key(&record.id)
        {
            continue;
        }
        let id = record.ticket_id;
        if !db(state, move |store| store.ticket(id))
            .await?
            .is_some_and(|ticket| finished(&ticket))
        {
            continue;
        }
        let next = match sweep_one(state, &record, now, &mut emptied).await {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(worktree = %record.path, "worktree cleanup: {}", error.message);
                Some(now + Duration::hours(1))
            }
        };
        if let Some(next) = next {
            NEXT_LOOK
                .lock()
                .expect("next looks")
                .insert(record.id, next);
        }
    }
    Ok(())
}

/// One finished ticket's worktree; when to look again, if not next time.
async fn sweep_one(
    state: &AppState,
    record: &TicketWorktree,
    now: DateTime<Utc>,
    emptied: &mut HashSet<WorkspaceId>,
) -> Result<Option<DateTime<Utc>>> {
    let repo = root(state, record.workspace_id).await?;
    if emptied.insert(record.workspace_id) {
        empty_trash(&repo).await;
    }
    let later = now + Duration::hours(LOOK_AGAIN_HOURS);
    let all = workspace_io::git_branches(&repo).await?.worktrees;
    let Some(tree) = all
        .iter()
        .find(|tree| tree.path == record.path && !tree.main)
    else {
        // Removed by hand, or with its task.
        if matches!(tokio::fs::try_exists(&record.path).await, Ok(false)) {
            let id = record.id;
            db(state, move |store| store.forget_ticket_worktree(id)).await?;
        }
        return Ok(Some(later));
    };
    // Looked at without the lock first; most have nothing to do.
    let entry = assess(state, &repo, &ledger(state).await?, &all, tree, now, true).await?;
    let mode = match entry.status {
        Status::InUse => return Ok(None),
        Status::Removable => Mode::Worktree,
        _ if entry.artifacts_may_go && !entry.artifacts().is_empty() => Mode::Artifacts,
        _ => return Ok(Some(entry.auto_at.map_or(later, |due| due.min(later)))),
    };
    let done = clean(state, &repo, &record.path, mode, Asker::Tendly, now).await;
    Ok(match (done.outcome, done.reason) {
        (Outcome::Skipped, Some("failed")) => Some(now + Duration::hours(1)),
        (Outcome::ArtifactsRemoved, None) => {
            Some(entry.auto_at.map_or(later, |due| due.min(later)))
        }
        _ => None,
    })
}

// ---------------------------------------------------------------------------
// For the brain.

const PAGE: usize = 20;
const MAX_PAGE: usize = 50;

pub(crate) fn tool_definition() -> Value {
    tool(
        "tendly_worktree",
        "List a workspace's Git worktrees with whether each can be cleaned up and why not, or clean up finished tickets' worktrees. Tendly does this by itself; use clean only when space is needed sooner. It checks the same rules again, skips what does not meet them with the reason, and has no force. A worktree without an id (made by hand, or before Tendly kept a record) is only listed: the person cleans it.",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["list", "clean"] },
                "workspace_id": { "type": "string", "format": "uuid", "description": "Only with list, and required there." },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_PAGE, "description": "Only with list. Default 20." },
                "cursor": { "type": "string", "description": "Only with list: the cursor from the last answer's next." },
                "ids": { "type": "array", "items": { "type": "string", "format": "uuid" }, "maxItems": MAX_PAGE, "description": "Only with clean: ids from list." },
                "mode": { "type": "string", "enum": ["artifacts", "worktree"], "description": "Only with clean: artifacts removes rebuildable output such as target and node_modules; worktree removes the whole directory and keeps the branch." }
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        workspace_id: WorkspaceId,
        limit: Option<usize>,
        #[serde(rename = "cursor")]
        _cursor: Option<String>,
    },
    Clean {
        ids: Vec<Uuid>,
        mode: Mode,
    },
}

pub(crate) async fn call(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value> {
    if crate::agent_roles::role_of(state, caller).await? != Some(AgentRole::Brain) {
        return Err(ApiError::forbidden(
            "Only a coordinating session cleans up worktrees",
        ));
    }
    if text(arguments, "action").is_none() {
        return Err(ApiError::bad("action must be list or clean"));
    }
    let request = serde_json::from_value(arguments.clone())
        .map_err(|error| ApiError::bad(format!("Invalid tendly_worktree call: {error}")))?;
    match request {
        Request::List {
            workspace_id,
            limit,
            ..
        } => {
            let limit = limit.unwrap_or(PAGE);
            if !(1..=MAX_PAGE).contains(&limit) {
                return Err(ApiError::bad(format!("limit is between 1 and {MAX_PAGE}")));
            }
            let offset = crate::agent::page_offset(arguments)?;
            let repo = root(state, workspace_id).await?;
            let (all, shown) = added(&repo).await?;
            let page: Vec<_> = shown.iter().skip(offset).take(limit).cloned().collect();
            let entries = assess_all(state, &repo, &all, &page).await?;
            let (rows, measuring) = views(state, &entries);
            let rows: Vec<Value> = entries
                .iter()
                .zip(rows)
                .map(|(entry, row)| {
                    let mut brief = json!({
                        "branch": row["branch"],
                        "status": row["status"],
                        "reasons": row["reasons"],
                        "size_bytes": row["size_bytes"],
                        "reclaimable_bytes": row["reclaimable_bytes"],
                    });
                    if let Some(record) = &entry.record
                        && !entry.reasons.contains(&"not_managed")
                    {
                        brief["id"] = json!(record.id);
                    }
                    if let Some(ticket) = &entry.ticket {
                        brief["ticket"] =
                            json!({ "id": ticket.id, "key": ticket.key, "stage": ticket.stage });
                    }
                    if entry.auto_at.is_some() {
                        brief["auto_at"] = row["auto_at"].clone();
                    }
                    brief
                })
                .collect();
            let end = offset + rows.len();
            let mut answer =
                json!({ "worktrees": rows, "total": shown.len(), "measuring": measuring });
            if end < shown.len() {
                answer["next"] = json!({
                    "action": "list", "workspace_id": workspace_id,
                    "limit": limit, "cursor": end.to_string(),
                });
            }
            Ok(answer)
        }
        Request::Clean { ids, mode } => {
            let ids = distinct(ids)?;
            let records = db(state, |store| store.ticket_worktrees()).await?;
            let mut results = Vec::with_capacity(ids.len());
            for id in ids {
                let Some(record) = records.iter().find(|record| record.id == id) else {
                    results.push(json!({ "id": id, "outcome": Outcome::Skipped, "freed_bytes": 0, "reason": "unknown_id" }));
                    continue;
                };
                let repo = root(state, record.workspace_id).await?;
                let paths = vec![record.path.clone()];
                for done in clean_all(state, repo, paths, mode, Asker::Brain).await? {
                    results.push(json!({ "id": id, "outcome": done.outcome, "freed_bytes": done.freed_bytes, "reason": done.reason }));
                }
            }
            Ok(json!({ "results": results }))
        }
    }
}
