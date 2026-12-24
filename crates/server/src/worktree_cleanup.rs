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
//! What may go is decided again, from nothing remembered, before it goes. The
//! operations lock is held only to claim the worktree, which keeps sessions
//! from starting there; reading, measuring and deleting gigabytes happens
//! outside it. A worktree is first moved aside in one step, so nothing can be
//! written to its path any more, then checked a last time where it is now, and
//! moved back unless all still holds.
//!
//! A record stays when its worktree goes: whatever is made at that path later
//! without a record of its own is then known not to be the ticket's.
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
const MAX_PATHS: usize = 200;
const MAX_NAMES: usize = 20;
/// In the worktree's own Git directory, holding its record's id.
const MARKER: &str = "tendly-ticket-worktree";
/// Beside the worktrees: build output on its way out.
const TRASH: &str = ".tendly-trash";
/// In Tendly's state: what was moved there, and nothing else is deleted there.
const JOURNAL: &str = "worktree-trash";
/// Added to the path of a worktree while it is checked a last time, and the
/// file in its Git directory naming the record it is removed under.
const REMOVING: &str = "tendly-removing";
/// The extension of a journal file about to replace the one it is named for.
const NEXT: &str = "next";

type FactsByPath = HashMap<String, (Instant, Arc<Facts>)>;

/// One cleanup at a time.
static CLEANING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static FACTS: LazyLock<Mutex<FactsByPath>> = LazyLock::new(Mutex::default);
static SIZES: LazyLock<Mutex<HashMap<String, Sized>>> = LazyLock::new(Mutex::default);
static PENDING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
static MEASURER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static NEXT_LOOK: LazyLock<Mutex<HashMap<Uuid, DateTime<Utc>>>> = LazyLock::new(Mutex::default);

/// Worktrees being cleaned up, which nothing may start in.
static CLAIMED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// A worktree's path, and the one it has while it is moved aside.
struct Claim([String; 2]);

impl Claim {
    fn new(path: &str) -> Self {
        let paths = [path.to_owned(), format!("{path}.{REMOVING}")];
        CLAIMED.lock().expect("claims").extend(paths.clone());
        Self(paths)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut claimed = CLAIMED.lock().expect("claims");
        for path in &self.0 {
            claimed.remove(path);
        }
    }
}

pub(crate) fn cleaning(path: &str) -> bool {
    CLAIMED.lock().expect("claims").contains(path)
}

/// Where a test steps in, as another program would.
#[cfg(test)]
pub(crate) type Step = Box<dyn FnOnce() + Send>;
#[cfg(test)]
pub(crate) static STEPS: LazyLock<Mutex<HashMap<(String, &'static str), Step>>> =
    LazyLock::new(Mutex::default);

fn reached(_step: &'static str, _path: &str) {
    #[cfg(test)]
    {
        let step = STEPS
            .lock()
            .expect("steps")
            .remove(&(_path.to_owned(), _step));
        if let Some(step) = step {
            step();
        }
    }
}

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
    /// Which directory this is, and which worktree Git says it is.
    identity: Identity,
    admin: PathBuf,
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
    /// Which directory each of those was.
    artifact_identities: HashMap<String, Identity>,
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
        identity: identity(tree).map_err(ApiError::internal)?,
        admin: admin.clone(),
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
                        let found = identity(&tree.join(directory)).map_err(ApiError::internal)?;
                        facts
                            .artifact_identities
                            .insert(directory.to_owned(), found);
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

/// Whether the branch's work is in the base it was started from, squashed or
/// not. Anything Git cannot tell, a base that is gone included, counts as not
/// merged; another branch holding the work is not the base.
async fn merged(repo: &Path, branch: &str, base: Option<&str>) -> Result<bool> {
    let Some(base) = base.filter(|base| *base != branch) else {
        return Ok(false);
    };
    let Ok(commit) = workspace_io::valid_rev(repo, base).await else {
        return Ok(false);
    };
    Ok(workspace_io::merged_into(repo, &commit, branch)
        .await?
        .is_some())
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
    /// The branch it was made on.
    branch: Option<String>,
    /// Rebuildable directories that hold, or may hold, another checkout.
    nested: Vec<String>,
    /// Its rebuildable directories may go now.
    artifacts_may_go: bool,
}

impl Assessed {
    /// The rebuildable directories that may be deleted.
    fn artifacts(&self) -> Vec<String> {
        let found = self.facts.iter().flat_map(|facts| &facts.artifacts);
        found
            .filter(|directory| !self.nested.contains(directory))
            .cloned()
            .collect()
    }
    /// What it was started from: the base, and the commit.
    fn start(&self) -> (Option<&str>, Option<&str>) {
        match &self.record {
            Some(record) => (Some(&record.base), Some(&record.base_commit)),
            None => (
                self.sessions
                    .iter()
                    .find_map(|session| session.checkout_base.as_deref()),
                self.ticket
                    .as_ref()
                    .and_then(|ticket| ticket.review_base.as_deref()),
            ),
        }
    }
    fn why(&self) -> &'static str {
        let mut reasons = self.reasons.iter().copied();
        reasons
            .find(|reason| *reason != "legacy")
            .unwrap_or("legacy")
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

/// Whose a worktree is, and whether anything may still need it: what the
/// ledger and memory say, without looking at the disk.
async fn standing(
    state: &AppState,
    ledger: &Ledger,
    all: &[GitWorktree],
    tree: &GitWorktree,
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
        branch,
        nested: Vec::new(),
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
        let name = assessed.branch.clone().unwrap_or_default();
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
    Ok(assessed)
}

/// Why what a worktree holds keeps it.
fn holding(facts: &Facts, branch: Option<&str>) -> Vec<&'static str> {
    let on_branch = facts.branch.is_some() && facts.branch.as_deref() == branch;
    [
        (facts.locked, "locked"),
        (facts.operation, "git_operation"),
        (facts.uncommitted, "uncommitted_changes"),
        (facts.untracked, "untracked_files"),
        (facts.hidden, "hidden_changes"),
        (!facts.ignored.is_empty(), "ignored_files"),
        (!on_branch, "branch_changed"),
        (on_branch && !facts.saved, "local_commits"),
    ]
    .into_iter()
    .filter_map(|(holds, reason)| holds.then_some(reason))
    .collect()
}

/// The directories among these that hold another checkout, of any repository.
async fn with_checkouts(tree: &str, directories: Vec<String>) -> Result<Vec<String>> {
    let tree = PathBuf::from(tree);
    tokio::task::spawn_blocking(move || {
        directories
            .into_iter()
            .filter(|directory| walk(&tree.join(directory)).checkout)
            .collect()
    })
    .await
    .map_err(ApiError::internal)
}

/// Apply the rules to one worktree. `fresh` asks Git and the disk again
/// whatever a listing remembers.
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
    let mut assessed = standing(state, ledger, all, tree).await?;
    if !assessed.reasons.is_empty() {
        return Ok(assessed);
    }
    let legacy = assessed.legacy;
    let (base, commit) = assessed.start();
    let start = (base.map(str::to_owned), commit.map(str::to_owned));
    let reasons = &mut assessed.reasons;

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
            let (base, start) = start;
            match facts(
                repo,
                &tree.path,
                assessed.branch.as_deref(),
                base.as_deref(),
                start.as_deref(),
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
    let held = reasons.len();
    reasons.extend(holding(&facts, assessed.branch.as_deref()));
    assessed.nested = if fresh {
        with_checkouts(&tree.path, facts.artifacts.clone()).await?
    } else {
        // Found while measuring; a listing does not search the disk.
        let sizes = SIZES.lock().expect("sizes");
        let size = sizes.get(&tree.path);
        size.map_or_else(Vec::new, |size| size.nested.clone())
    };
    if !assessed.nested.is_empty() {
        reasons.push("nested_worktree");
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
    /// Those of them another checkout keeps, which are not in the bytes.
    nested: Vec<String>,
    artifact_bytes: u64,
}

#[derive(Debug, Default)]
struct Walk {
    bytes: u64,
    /// A Git checkout is in it, or part of it could not be read.
    checkout: bool,
}

/// Bytes on disk under `path`, links not followed. A file linked twice in
/// here counts once; one also linked from elsewhere (a pnpm store) counts,
/// so this is an estimate of what removing it frees.
fn walk(path: &Path) -> Walk {
    let mut found = Walk::default();
    #[cfg(unix)]
    let mut linked = HashSet::new();
    let mut left = vec![path.to_owned()];
    while let Some(path) = left.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            found.checkout = true;
            continue;
        };
        found.checkout |= path.file_name().is_some_and(|name| name == ".git");
        if meta.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => left.push(entry.path()),
                            Err(_) => found.checkout = true,
                        }
                    }
                }
                Err(_) => found.checkout = true,
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.is_dir() || meta.nlink() < 2 || linked.insert((meta.dev(), meta.ino())) {
                found.bytes += meta.blocks() * 512;
            }
        }
        #[cfg(not(unix))]
        {
            found.bytes += meta.len();
        }
    }
    found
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
                let (mut nested, mut artifact_bytes) = (Vec::new(), 0);
                for directory in &artifacts {
                    let found = walk(&tree.join(directory));
                    if found.checkout {
                        nested.push(directory.clone());
                    } else {
                        artifact_bytes += found.bytes;
                    }
                }
                Sized {
                    at: Instant::now(),
                    total: walk(tree).bytes,
                    artifacts,
                    nested,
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
    // One moved aside for its last check is there only for that moment.
    let moving = |tree: &GitWorktree| {
        let original = tree.path.strip_suffix(&format!(".{REMOVING}"));
        original.is_some_and(cleaning)
    };
    let mut shown: Vec<_> = all
        .iter()
        .filter(|tree| !tree.main && !moving(tree))
        .cloned()
        .collect();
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
            let artifacts = entry.facts.as_ref().map(|facts| facts.artifacts.clone());
            wanted.push((entry.tree.path.clone(), artifacts.unwrap_or_default()));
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

type Identity = (u64, u64);

/// A rebuildable directory on its way out, as written down before it moved.
#[derive(Debug, Serialize, Deserialize)]
struct Aside {
    /// The worktree's own path, wherever it was at the moment.
    tree: PathBuf,
    /// Which directory that worktree is, so it is found again under either
    /// path and nothing is put into another one made there.
    home: Identity,
    directory: String,
    path: PathBuf,
    identity: Identity,
    /// Checked once more since it moved: it may be deleted. Until then it
    /// goes back where it was.
    settled: bool,
}

impl Aside {
    fn read(file: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(file).ok()?).ok()
    }
    /// Replaces the file in one step, so a run that ends here leaves it
    /// saying one or the other.
    fn write(&self, file: &Path) -> std::io::Result<()> {
        let next = file.with_extension(NEXT);
        std::fs::write(&next, serde_json::to_vec(self)?)?;
        std::fs::rename(&next, file)
    }
    /// Whether what is there now is the very directory that was moved there.
    fn is_there(&self) -> bool {
        plain_directory(&self.path)
            && identity(&self.path).is_ok_and(|found| found == self.identity)
    }
    /// Whether it is certain that nothing is left to put back.
    fn is_gone(&self) -> bool {
        let missing = |path: &Path| {
            std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        };
        let Some(trash) = self.path.parent() else {
            return false;
        };
        missing(&self.path)
            && (plain_directory(trash)
                || missing(trash) && trash.parent().is_some_and(plain_directory))
    }
    fn put_back(&self) -> bool {
        if !self.is_there() {
            return false;
        }
        let home = [moved_aside(&self.tree), self.tree.clone()]
            .into_iter()
            .find(|tree| {
                plain_directory(tree) && identity(tree).is_ok_and(|found| found == self.home)
            });
        let Some(from) = home.map(|home| home.join(&self.directory)) else {
            return false;
        };
        if !from.parent().is_some_and(plain_directory) {
            return false;
        }
        // An empty directory made there since holds nothing; anything more
        // keeps this one waiting.
        let _ = std::fs::remove_dir(&from);
        std::fs::symlink_metadata(&from).is_err() && std::fs::rename(&self.path, &from).is_ok()
    }
}

/// Where a worktree is during its last check.
fn moved_aside(tree: &Path) -> PathBuf {
    let mut path = tree.as_os_str().to_owned();
    path.push(format!(".{REMOVING}"));
    path.into()
}

/// What stays the same about a directory when it is renamed, and differs for
/// another one put in its place.
fn identity(path: &Path) -> std::io::Result<Identity> {
    let meta = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok((0, meta.creation_time()))
    }
}

/// Whether `path` is a directory with no link anywhere on the way to it.
fn plain_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
        && dunce::canonicalize(path).is_ok_and(|canonical| canonical == path)
}

/// Move rebuildable directories out of the worktree of `path`, now at `place`,
/// beside it, to delete later. Only the very directories `facts` found go.
/// Returns the journal's file for each; stops at the first that cannot go.
fn set_aside(
    journal: &Path,
    path: &Path,
    place: &Path,
    directories: &[(String, Identity)],
) -> (Vec<PathBuf>, std::io::Result<()>) {
    let mut moved = Vec::new();
    let mut run = || {
        let refused = || std::io::Error::from(std::io::ErrorKind::NotADirectory);
        let parent = place.parent().ok_or_else(refused)?;
        if !plain_directory(parent) {
            return Err(refused());
        }
        let trash = parent.join(TRASH);
        match std::fs::create_dir(&trash) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        if !plain_directory(&trash) {
            return Err(refused());
        }
        std::fs::create_dir_all(journal)?;
        for (directory, expected) in directories {
            let from = place.join(directory);
            if !real_directory(place, directory) || identity(&from)? != *expected {
                return Err(refused());
            }
            let name = Uuid::new_v4().to_string();
            let aside = Aside {
                tree: path.to_owned(),
                home: identity(place)?,
                directory: directory.clone(),
                path: trash.join(&name),
                identity: *expected,
                settled: false,
            };
            let file = journal.join(name);
            aside.write(&file)?;
            if let Err(error) = std::fs::rename(&from, &aside.path) {
                let _ = std::fs::remove_file(&file);
                return Err(error);
            }
            moved.push(file);
        }
        Ok(())
    };
    let outcome = run();
    (moved, outcome)
}

/// Let what was set aside be deleted.
fn settle(files: &[PathBuf]) -> std::io::Result<()> {
    for file in files {
        let mut aside = Aside::read(file).ok_or(std::io::ErrorKind::InvalidData)?;
        aside.settled = true;
        aside.write(file)?;
    }
    Ok(())
}

/// Put one directory back where it was set aside from. While that cannot be
/// done, because something else is there now, it is kept with its record and
/// tried again later.
fn give_back(file: &Path) {
    let Some(mut aside) = Aside::read(file) else {
        return;
    };
    if !aside.put_back() && !aside.is_gone() {
        tracing::warn!(path = %aside.path.display(), worktree = %aside.tree.display(), directory = %aside.directory, "what was set aside could not be moved back yet; it is kept");
        if aside.settled {
            aside.settled = false;
            if let Err(error) = aside.write(file) {
                // Without a record it is never deleted.
                tracing::warn!(%error, "the journal could not be changed");
                let _ = std::fs::remove_file(file);
            }
        }
        return;
    }
    let _ = std::fs::remove_file(file);
    if let Some(trash) = aside.path.parent() {
        // Only once it is empty.
        let _ = std::fs::remove_dir(trash);
    }
}

/// Go through what earlier runs set aside: delete what was settled, put back
/// the rest.
fn finish_all(journal: &Path) {
    for file in std::fs::read_dir(journal).into_iter().flatten().flatten() {
        let file = file.path();
        if file.extension().is_some_and(|extension| extension == NEXT) {
            // Never took its place; the one it is named for still holds.
            let _ = std::fs::remove_file(file);
        } else {
            finish(&file);
        }
    }
}

/// Whether something set aside from this worktree still waits to go back.
fn waiting(journal: &Path, path: &Path) -> bool {
    let files = std::fs::read_dir(journal).into_iter().flatten().flatten();
    files
        .filter_map(|file| Aside::read(&file.path()))
        .any(|aside| !aside.settled && aside.tree == path)
}

async fn give_all_back(moved: &mut Vec<PathBuf>) {
    let files = std::mem::take(moved);
    let _ =
        tokio::task::spawn_blocking(move || files.iter().for_each(|file| give_back(file))).await;
}

/// Delete one directory the journal says was set aside, if it is still that
/// one; how much that freed. Anything else found there is kept.
fn finish(file: &Path) -> Option<u64> {
    let aside = Aside::read(file)?;
    if !aside.settled {
        give_back(file);
        return None;
    }
    let done = || {
        let _ = std::fs::remove_file(file);
    };
    let keep = || {
        tracing::warn!(path = %aside.path.display(), "not the build output set aside; it is kept");
        done();
        None
    };
    if !aside.is_there() {
        return keep();
    }
    let before = walk(&aside.path);
    reached("walked", &aside.path.to_string_lossy());
    if before.checkout {
        tracing::warn!(path = %aside.path.display(), "another checkout is in this build output");
        give_back(file);
        return None;
    }
    // Reading it all takes a while: it may have been replaced since.
    if !aside.is_there() {
        return keep();
    }
    if let Err(error) = std::fs::remove_dir_all(&aside.path) {
        tracing::warn!(%error, path = %aside.path.display(), "build output was not deleted; it is tried again later");
        return Some(before.bytes.saturating_sub(walk(&aside.path).bytes));
    }
    done();
    if let Some(trash) = aside.path.parent() {
        // Only once it is empty.
        let _ = std::fs::remove_dir(trash);
    }
    Some(before.bytes)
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
    let mut result = match clean_claimed(state, repo, path, mode, asker, now, &mut moved).await {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(worktree = %path, "worktree was not cleaned up: {}", error.message);
            skipped(path, "failed")
        }
    };
    if result.outcome == Outcome::Skipped {
        give_all_back(&mut moved).await;
    } else if !moved.is_empty() {
        let freed: Vec<u64> = tokio::task::spawn_blocking(move || {
            moved.iter().filter_map(|file| finish(file)).collect()
        })
        .await
        .unwrap_or_default();
        result.freed_bytes += freed.iter().sum::<u64>();
        if freed.is_empty() && result.outcome == Outcome::ArtifactsRemoved {
            result = skipped(path, "nested_worktree");
        }
    }
    // Whatever was read of it may have changed, also when it stays.
    FACTS.lock().expect("worktree facts").remove(path);
    if result.outcome != Outcome::Skipped {
        SIZES.lock().expect("sizes").remove(path);
        tracing::info!(worktree = %path, outcome = ?result.outcome, freed = result.freed_bytes, by = ?asker, "worktree cleaned up");
    }
    result
}

/// Set aside a worktree's build output, on a thread that may block. The
/// worktree of `path` is at `place` now, where `facts` were read.
async fn set_all_aside(
    state: &AppState,
    path: &str,
    place: &str,
    facts: &Facts,
    directories: Vec<String>,
    moved: &mut Vec<PathBuf>,
) -> Result<()> {
    let found = &facts.artifact_identities;
    let directories: Vec<(String, Identity)> = directories
        .into_iter()
        .filter_map(|directory| {
            let identity = *found.get(&directory)?;
            Some((directory, identity))
        })
        .collect();
    if directories.is_empty() {
        return Ok(());
    }
    let journal = state.state_dir.join(JOURNAL);
    let entry_path = path.to_owned();
    let (path, place) = (PathBuf::from(path), PathBuf::from(place));
    let (gone, outcome) =
        tokio::task::spawn_blocking(move || set_aside(&journal, &path, &place, &directories))
            .await
            .map_err(ApiError::internal)?;
    moved.extend(gone);
    reached("aside", &entry_path);
    outcome.map_err(|error| ApiError::conflict(error.to_string()))
}

async fn clean_claimed(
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
    // A session starts with this lock held, so one is either seen here or
    // finds the claim. Nothing under it asks Git or walks the disk.
    let _claim = {
        let _operations = state.operations.lock().await;
        let entry = standing(state, &ledger(state).await?, &all, tree).await?;
        if !entry.reasons.is_empty() {
            return Ok(skipped(path, entry.why()));
        }
        Claim::new(path)
    };
    reached("claimed", path);
    let record = db(state, |store| store.ticket_worktrees())
        .await?
        .into_iter()
        .find(|record| record.path == path);
    if let Some(record) = record {
        clear_leftover(state, &record).await?;
    }
    if mode == Mode::Worktree {
        let (journal, tree) = (state.state_dir.join(JOURNAL), PathBuf::from(path));
        let waits = tokio::task::spawn_blocking(move || {
            finish_all(&journal);
            waiting(&journal, &tree)
        })
        .await
        .map_err(ApiError::internal)?;
        if waits {
            return Ok(skipped(path, "changed"));
        }
    }
    let entry = assess(state, repo, &ledger(state).await?, &all, tree, now, true).await?;
    if entry.legacy && asker != Asker::Person {
        return Ok(skipped(path, "legacy"));
    }
    let allowed = match mode {
        Mode::Artifacts => entry.artifacts_may_go,
        Mode::Worktree => entry.status == Status::Removable,
    };
    if !allowed {
        return Ok(skipped(path, entry.why()));
    }
    reached("checked", path);
    if mode == Mode::Artifacts {
        let artifacts = entry.artifacts();
        if artifacts.is_empty() {
            let nested = !entry.nested.is_empty();
            return Ok(skipped(
                path,
                if nested {
                    "nested_worktree"
                } else {
                    "no_artifacts"
                },
            ));
        }
        if let Some(reason) = set_artifacts_aside(state, repo, &entry, artifacts, moved).await? {
            return Ok(skipped(path, reason));
        }
        return Ok(Cleaned {
            path: path.to_owned(),
            outcome: Outcome::ArtifactsRemoved,
            freed_bytes: 0,
            reason: None,
        });
    }
    remove(state, repo, &entry, moved).await
}

/// Take build output out of a worktree that stays: everything is asked again
/// just before it moves, and again after, when nothing reaches it by its path.
/// Returns why it may not go; the caller then moves it back.
async fn set_artifacts_aside(
    state: &AppState,
    repo: &Path,
    entry: &Assessed,
    artifacts: Vec<String>,
    moved: &mut Vec<PathBuf>,
) -> Result<Option<&'static str>> {
    let path = entry.tree.path.as_str();
    let (base, start) = entry.start();
    let now = facts(repo, path, entry.branch.as_deref(), base, start).await?;
    let Some(before) = &entry.facts else {
        return Ok(Some("check_failed"));
    };
    if !same_worktree(&now, before)
        || !artifacts
            .iter()
            .all(|directory| now.artifacts.contains(directory))
    {
        return Ok(Some("changed"));
    }
    if let Some(reason) = in_use(state, repo, entry, path).await? {
        return Ok(Some(reason));
    }
    reached("moving", path);
    set_all_aside(state, path, path, &now, artifacts.clone(), moved).await?;
    // Another worktree may have taken its place just before they moved.
    if !is_worktree(Path::new(path), before).await? {
        return Ok(Some("changed"));
    }
    if !still_rebuildable(Path::new(path), &artifacts).await? {
        return Ok(Some("changed"));
    }
    if let Some(reason) = in_use(state, repo, entry, path).await? {
        return Ok(Some(reason));
    }
    settle_all(moved).await?;
    Ok(None)
}

fn same_worktree(now: &Facts, before: &Facts) -> bool {
    now.identity == before.identity && now.admin == before.admin && now.marker == before.marker
}

/// Whether the worktree at `path` is still the one these facts are about.
async fn is_worktree(path: &Path, facts: &Facts) -> Result<bool> {
    let admin = PathBuf::from(said(path, &["rev-parse", "--absolute-git-dir"]).await?);
    let marker = tokio::fs::read_to_string(admin.join(MARKER)).await.ok();
    Ok(plain_directory(path)
        && identity(path).is_ok_and(|found| found == facts.identity)
        && admin == facts.admin
        && marker == facts.marker)
}

/// Whether Git still ignores directories that are gone from their place, each
/// as a whole, and tracks nothing in them.
async fn still_rebuildable(tree: &Path, directories: &[String]) -> Result<bool> {
    for directory in directories {
        let tracked = raw(tree, &["ls-files", "-z", "--", directory]).await?;
        let place = tree.join(directory);
        if !tracked.is_empty() || !place.parent().is_some_and(plain_directory) {
            return Ok(false);
        }
        // Git tells whether the directory itself is ignored, rather than some
        // of what is in it, only while there is one: an empty one stands in.
        let made = std::fs::create_dir(&place).is_ok();
        let ignored = if made || real_directory(tree, directory) {
            // check-ignore refuses the literal pathspecs run_git asks for,
            // and `./` keeps a leading colon from meaning anything.
            let name = format!("./{directory}");
            let args = ["--no-literal-pathspecs", "check-ignore", "--no-index", "--"];
            git_text(tree, &[&args[..], &[&name]].concat()).await
        } else {
            Ok(None)
        };
        if made {
            // Only while it is still empty.
            let _ = std::fs::remove_dir(&place);
        }
        if ignored?.is_none_or(|name| name.is_empty()) {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn settle_all(moved: &[PathBuf]) -> Result<()> {
    let files = moved.to_vec();
    tokio::task::spawn_blocking(move || settle(&files))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)
}

/// Whether anything uses a worktree now, by its own path or by `place`, where
/// it is at the moment.
async fn in_use(
    state: &AppState,
    repo: &Path,
    entry: &Assessed,
    place: &str,
) -> Result<Option<&'static str>> {
    let all = workspace_io::git_branches(repo).await?.worktrees;
    let ledger = ledger(state).await?;
    let own = standing(state, &ledger, &all, &entry.tree).await?;
    if place == entry.tree.path || !own.reasons.is_empty() {
        return Ok(own.reasons.first().copied());
    }
    let tree = GitWorktree {
        path: place.to_owned(),
        ..entry.tree.clone()
    };
    let there = standing(state, &ledger, &all, &tree).await?;
    // Even one that is stopped counts: it was bound to where this is only now.
    let bound = (!there.sessions.is_empty()).then_some("changed");
    Ok(there.reasons.first().copied().or(bound))
}

/// Make the note a removal leaves in the worktree's Git directory. It is never
/// written over or through anything already there.
fn make_note(note: &Path, id: Uuid) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(note)?;
    file.write_all(id.to_string().as_bytes()).inspect_err(|_| {
        let _ = std::fs::remove_file(note);
    })
}

/// Whether the note there is the one made for this record.
fn is_note(note: &Path, id: Uuid) -> bool {
    std::fs::symlink_metadata(note).is_ok_and(|meta| meta.is_file())
        && std::fs::read_to_string(note).is_ok_and(|text| text == id.to_string())
}

fn drop_note(note: &Path, id: Uuid) {
    if is_note(note, id) {
        let _ = std::fs::remove_file(note);
    }
}

async fn move_worktree(repo: &Path, from: &str, to: &str) -> Result<()> {
    // Git would move it into a directory already there.
    if tokio::fs::symlink_metadata(to).await.is_ok() {
        return Err(ApiError::conflict(format!("{to} already exists")));
    }
    raw(repo, &["worktree", "move", from, to]).await.map(drop)
}

/// Remove a worktree the rules allow to go: move it aside, check it a last
/// time where nothing writes to it by its path, and move it back if anything
/// is different.
async fn remove(
    state: &AppState,
    repo: &Path,
    entry: &Assessed,
    moved: &mut Vec<PathBuf>,
) -> Result<Cleaned> {
    let path = entry.tree.path.as_str();
    let (Some(before), Some(ticket)) = (&entry.facts, &entry.ticket) else {
        return Ok(skipped(path, "check_failed"));
    };
    let admin = said(Path::new(path), &["rev-parse", "--absolute-git-dir"]).await?;
    let note = Path::new(&admin).join(REMOVING);
    // One from before the record gets one as it goes, for its path's sake.
    let id = match &entry.record {
        Some(record) => record.id,
        None => {
            let row = TicketWorktree {
                id: Uuid::new_v4(),
                path: path.to_owned(),
                workspace_id: ticket.workspace_id,
                ticket_id: ticket.id,
                branch: entry.branch.clone().unwrap_or_default(),
                base: entry.start().0.unwrap_or_default().to_owned(),
                base_commit: before.head.clone(),
                created_at: Utc::now(),
            };
            let id = row.id;
            db(state, move |store| store.record_ticket_worktree(&row)).await?;
            id
        }
    };
    let aside = format!("{path}.{REMOVING}");
    let started = async {
        make_note(&note, id).map_err(ApiError::internal)?;
        let moving = move_worktree(repo, path, &aside).await;
        if moving.is_err() {
            drop_note(&note, id);
        }
        moving
    };
    if let Err(error) = started.await {
        if entry.legacy {
            db(state, move |store| store.forget_ticket_worktree(id)).await?;
        }
        return Err(error);
    }
    reached("moved", path);
    let kept = match remove_aside(state, repo, entry, before, &aside, moved).await {
        Ok(Ok(freed_bytes)) => {
            return Ok(Cleaned {
                path: path.to_owned(),
                outcome: Outcome::Removed,
                freed_bytes,
                reason: None,
            });
        }
        Ok(Err(reason)) => Ok(skipped(path, reason)),
        Err(error) => Err(error),
    };
    // Its build output first, while the worktree is still where it was taken.
    give_all_back(moved).await;
    put_back(state, repo, path, &note, id, entry.legacy).await?;
    kept
}

/// The last check and the removal; what it freed, or why it has to stay.
async fn remove_aside(
    state: &AppState,
    repo: &Path,
    entry: &Assessed,
    before: &Facts,
    aside: &str,
    moved: &mut Vec<PathBuf>,
) -> Result<std::result::Result<u64, &'static str>> {
    let branch = entry.branch.as_deref();
    let (base, start) = entry.start();
    let differs = |now: &Facts| {
        let same = now.head == before.head && same_worktree(now, before);
        let held = holding(now, branch).first().copied();
        held.or((!same).then_some("changed"))
    };
    let now = facts(repo, aside, branch, base, start).await?;
    if let Some(reason) = differs(&now) {
        return Ok(Err(reason));
    }
    if !with_checkouts(aside, now.artifacts.clone())
        .await?
        .is_empty()
    {
        return Ok(Err("nested_worktree"));
    }
    let artifacts = now.artifacts.clone();
    set_all_aside(state, &entry.tree.path, aside, &now, artifacts, moved).await?;
    let place = PathBuf::from(aside);
    let freed = tokio::task::spawn_blocking(move || walk(&place).bytes)
        .await
        .map_err(ApiError::internal)?;
    let now = facts(repo, aside, branch, base, start).await?;
    let left = (!now.artifacts.is_empty()).then_some("changed");
    if let Some(reason) = differs(&now).or(left) {
        return Ok(Err(reason));
    }
    if let Some(reason) = in_use(state, repo, entry, aside).await? {
        return Ok(Err(reason));
    }
    settle_all(moved).await?;
    // Without force, Git itself refuses changed and untracked files again.
    workspace_io::git_worktree_remove(repo, aside, false).await?;
    Ok(Ok(freed))
}

/// Move a worktree back to its path, as it was before its removal began.
async fn put_back(
    state: &AppState,
    repo: &Path,
    path: &str,
    note: &Path,
    id: Uuid,
    legacy: bool,
) -> Result<()> {
    move_worktree(repo, &format!("{path}.{REMOVING}"), path).await?;
    drop_note(note, id);
    if legacy {
        db(state, move |store| store.forget_ticket_worktree(id)).await?;
    }
    Ok(())
}

/// Take away the note of a removal that ended before the worktree moved, or
/// after it moved back: its worktree is at its own path. Only this record's
/// own note counts, or an empty file: a run that ended before writing in it.
async fn clear_leftover(state: &AppState, record: &TicketWorktree) -> Result<()> {
    let admin = said(
        Path::new(&record.path),
        &["rev-parse", "--absolute-git-dir"],
    )
    .await?;
    let admin = Path::new(&admin);
    let note = admin.join(REMOVING);
    let empty =
        std::fs::symlink_metadata(&note).is_ok_and(|meta| meta.is_file() && meta.len() == 0);
    if !empty && !is_note(&note, record.id) {
        return Ok(());
    }
    // One from before the record was given its own only to be removed.
    let legacy = std::fs::symlink_metadata(admin.join(MARKER)).is_err();
    std::fs::remove_file(&note).map_err(ApiError::internal)?;
    if legacy {
        let id = record.id;
        db(state, move |store| store.forget_ticket_worktree(id)).await?;
    }
    Ok(())
}

/// Move back a worktree whose removal was cut off, if it is this record's.
async fn recover(state: &AppState, record: &TicketWorktree) -> Result<()> {
    let aside = format!("{}.{REMOVING}", record.path);
    let place = PathBuf::from(&aside);
    if !tokio::task::spawn_blocking(move || plain_directory(&place))
        .await
        .map_err(ApiError::internal)?
    {
        return Ok(());
    }
    let admin = said(Path::new(&aside), &["rev-parse", "--absolute-git-dir"]).await?;
    let admin = Path::new(&admin);
    let note = admin.join(REMOVING);
    if !is_note(&note, record.id) {
        return Ok(());
    }
    let legacy = tokio::fs::symlink_metadata(admin.join(MARKER))
        .await
        .is_err();
    let repo = root(state, record.workspace_id).await?;
    put_back(state, &repo, &record.path, &note, record.id, legacy).await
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
    let journal = state.state_dir.join(JOURNAL);
    let _ = tokio::task::spawn_blocking(move || {
        finish_all(&journal);
    })
    .await;
    for record in records {
        // Gone, by cleanup or by hand; or left halfway by a run that ended.
        if tokio::fs::symlink_metadata(&record.path).await.is_err() {
            if let Err(error) = recover(state, &record).await {
                tracing::warn!(worktree = %record.path, "worktree was not moved back: {}", error.message);
            }
            continue;
        }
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
        let next = match sweep_one(state, &record, now).await {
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
) -> Result<Option<DateTime<Utc>>> {
    let repo = root(state, record.workspace_id).await?;
    let later = now + Duration::hours(LOOK_AGAIN_HOURS);
    let all = workspace_io::git_branches(&repo).await?.worktrees;
    let Some(tree) = all
        .iter()
        .find(|tree| tree.path == record.path && !tree.main)
    else {
        return Ok(Some(later));
    };
    clear_leftover(state, record).await?;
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
