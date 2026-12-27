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
//! The worktree is claimed first, in memory, under the operations lock: from
//! then on no session starts there and no request of Tendly's works in it.
//! Outside that lock it is measured, checked in full a last time, and what may
//! go is deleted where it is: build output by itself, then the rest by
//! `git worktree remove` without force, which refuses changed and untracked
//! files once more. Nothing is renamed, set aside or noted down, so whatever
//! fails or is cut off is simply looked at again later, by the same rules, and
//! cleaning one worktree never touches another.
//!
//! Between that last check and the deletion there is a very short time that is
//! accepted as it is: a program other than Tendly that writes into an ignored
//! directory just then, or replaces a directory on purpose, is not guarded
//! against. Tendly's own sessions and operations are kept out.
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
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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

type FactsByPath = HashMap<String, (Instant, Arc<Facts>)>;

/// One cleanup at a time.
static CLEANING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// What is in the worktrees the rules did not need to look into.
static SEEN: LazyLock<Mutex<FactsByPath>> = LazyLock::new(Mutex::default);
static FACTS: LazyLock<Mutex<FactsByPath>> = LazyLock::new(Mutex::default);
static SIZES: LazyLock<Mutex<HashMap<String, Sized>>> = LazyLock::new(Mutex::default);
static PENDING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
static MEASURER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static NEXT_LOOK: LazyLock<Mutex<HashMap<Uuid, DateTime<Utc>>>> = LazyLock::new(Mutex::default);

/// Worktrees being cleaned up, which nothing may start in.
static CLAIMED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

pub(crate) struct Claim(String);

impl Claim {
    /// Refused while another cleanup or deletion has it.
    pub(crate) fn take(path: &str) -> Result<Self> {
        if !CLAIMED.lock().expect("claims").insert(path.to_owned()) {
            return Err(being_cleaned());
        }
        Ok(Self(path.to_owned()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMED.lock().expect("claims").remove(&self.0);
    }
}

/// Refuse to work in a worktree while it is being cleaned up.
pub(crate) fn unclaimed(path: &str) -> Result<()> {
    if CLAIMED.lock().expect("claims").contains(path) {
        return Err(being_cleaned());
    }
    Ok(())
}

fn being_cleaned() -> ApiError {
    ApiError::conflict("This worktree is being cleaned up. Try again in a moment.")
}

/// Where a test steps in, as another program would.
#[cfg(test)]
pub(crate) type Step = Box<dyn FnOnce() + Send>;
#[cfg(test)]
pub(crate) static STEPS: LazyLock<Mutex<Steps>> = LazyLock::new(Mutex::default);

/// What tests do at which place. Its two ways in both go through `one_name`,
/// so that a test may name a place as git does and the server in its own way.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Steps(HashMap<(PathBuf, &'static str), Step>);

#[cfg(test)]
impl Steps {
    pub(crate) fn insert(&mut self, (path, step): (String, &'static str), act: Step) {
        self.0.insert((one_name(&path), step), act);
    }

    fn take(&mut self, path: &str, step: &'static str) -> Option<Step> {
        self.0.remove(&(one_name(path), step))
    }
}

/// One name for a place, however it is written. On Windows git writes
/// `C:/Users/runneradmin/x`, the server `C:\Users\runneradmin\x`, and the
/// temporary directory may be `C:\Users\RUNNER~1`:
/// - slashes: all are made `\` first, as `/` is no separator behind `\\?\`;
/// - short names, and the case of what is there: `canonicalize` opens the
///   directory and asks Windows for its name, which is the long one as it is on
///   disk;
/// - `\\?\`: `dunce` drops it, or keeps it on both sides where the path needs it;
/// - the case of the drive and of the last part: all is made lower case, as
///   Windows takes them for the same.
///
/// The last part is not looked up: a step may come once the worktree is gone,
/// or something else is in its place, and has to be found all the same. So a
/// short name in the last part alone is not made long; no test has one.
#[cfg(test)]
fn one_name(path: &str) -> PathBuf {
    let written = if cfg!(windows) {
        PathBuf::from(path.replace('/', "\\"))
    } else {
        PathBuf::from(path)
    };
    let named = match (written.parent(), written.file_name()) {
        (Some(parent), Some(last)) => dunce::canonicalize(parent)
            .map(|parent| parent.join(last))
            .unwrap_or(written),
        _ => written,
    };
    if cfg!(windows) {
        PathBuf::from(named.to_string_lossy().to_lowercase())
    } else {
        named
    }
}

pub(crate) fn reached(_step: &'static str, _path: &str) {
    #[cfg(test)]
    {
        let step = STEPS.lock().expect("steps").take(_path, _step);
        if let Some(step) = step {
            step();
        }
    }
}

/// Look at everything anew, as after a minute.
#[cfg(test)]
pub(crate) fn forget_facts() {
    FACTS.lock().expect("worktree facts").clear();
    SEEN.lock().expect("worktree contents").clear();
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
            saved_commit: None,
            saved_at: None,
        };
        register(state, row).await
    };
    if let Err(error) = recorded.await {
        tracing::warn!(worktree = %path, "ticket worktree was not recorded for cleanup: {}", error.message);
    }
}

/// Write a record's id into its worktree, then the record itself. Only both
/// make it one Tendly cleans up by itself.
async fn register(state: &AppState, mut row: TicketWorktree) -> Result<()> {
    let admin = said(Path::new(&row.path), &["rev-parse", "--absolute-git-dir"]).await?;
    let (marker, id) = (Path::new(&admin).join(MARKER), row.id);
    row.id = tokio::task::spawn_blocking(move || mark(&marker, id))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    let new = row.id == id;
    db(state, move |store| {
        // An id found there may name another worktree's record.
        let free = new || store.ticket_worktrees()?.iter().all(|one| one.id != row.id);
        if free {
            store.record_ticket_worktree(&row)?;
        }
        Ok(free)
    })
    .await?
    .then_some(())
    .ok_or_else(|| ApiError::conflict("the worktree has another one's id"))
}

/// The only place that writes the marker; the id it holds. It is made anew,
/// never through a link or over anything there. An id left by a run that did
/// not get to the record is used again; whatever else is there is refused.
fn mark(marker: &Path, id: Uuid) -> std::io::Result<Uuid> {
    use std::io::{Error, ErrorKind, Write};
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker);
    match made {
        Ok(mut file) => {
            file.write_all(id.to_string().as_bytes()).inspect_err(|_| {
                let _ = std::fs::remove_file(marker);
            })?;
            Ok(id)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let unknown = || Error::new(ErrorKind::AlreadyExists, "something else is there");
            if !std::fs::symlink_metadata(marker)?.is_file() {
                return Err(unknown());
            }
            let text = std::fs::read_to_string(marker)?;
            let found = Uuid::parse_str(&text).map_err(|_| unknown())?;
            if found.to_string() == text {
                Ok(found)
            } else {
                Err(unknown())
            }
        }
        Err(error) => Err(error),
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
    /// What a confirmation to delete it is bound to: see `contents`.
    seal: String,
    head: Option<String>,
    /// Which directory this is, whatever its path.
    identity: (u64, u64),
    marker: Option<String>,
    locked: bool,
    operation: bool,
    branch: Option<String>,
    uncommitted: bool,
    untracked: bool,
    /// Changed files Git was told not to look at, or that it may be hiding.
    hidden: Vec<String>,
    /// Rebuildable directories, relative.
    artifacts: Vec<String>,
    /// Other ignored files, by name only.
    ignored: Vec<String>,
    /// No commit past the one it started at.
    unchanged: bool,
    /// Every commit is on a remote or in the base.
    saved: bool,
}

/// What another directory put at the same path does not share.
fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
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

/// Add what is at `path` to a seal, without following links or reading files:
/// each file under it by name, size and time. A directory a build makes again
/// is left out, so that building does not undo a confirmation; a file or a link
/// that only has the name is not.
fn seal_path(seal: &mut Sha256, path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return seal.update(b"\0gone");
    };
    if meta.is_dir() {
        let mut names: Vec<_> = match std::fs::read_dir(path) {
            Ok(entries) => entries.flatten().map(|entry| entry.file_name()).collect(),
            Err(_) => return seal.update(b"\0unreadable"),
        };
        names.sort();
        seal.update(b"\0(");
        for name in names {
            seal.update(name.as_encoded_bytes());
            let place = path.join(&name);
            let built = REBUILDABLE.iter().any(|one| name == *one)
                && std::fs::symlink_metadata(&place).is_ok_and(|meta| meta.is_dir());
            if !built {
                seal_path(seal, &place);
            }
            seal.update(b"\0");
        }
        return seal.update(b"\0)");
    }
    let inode = identity(path).unwrap_or_default().1;
    seal.update(format!(
        "\0{} {inode} {:?}",
        meta.len(),
        meta.modified().ok()
    ));
}

/// What a worktree holds now, its commits aside.
///
/// `seal` changes with the worktree itself (its Git directory, the directory's
/// identity, its branch and commit), with what is staged, and with every
/// changed, untracked and ignored file in it, build output aside.
async fn contents(tree: &Path) -> Result<Facts> {
    look(tree, true).await
}

/// `contents`, without the seal unless `sealed`: that goes through every
/// ignored file, which is too much for what is asked every few seconds.
async fn look(tree: &Path, sealed: bool) -> Result<Facts> {
    let admin = PathBuf::from(said(tree, &["rev-parse", "--absolute-git-dir"]).await?);
    let mut facts = Facts {
        identity: identity(tree).map_err(ApiError::internal)?,
        head: git_text(tree, &["rev-parse", "--verify", "-q", "HEAD"]).await?,
        marker: tokio::fs::read_to_string(admin.join(MARKER)).await.ok(),
        locked: admin.join("locked").exists(),
        operation: workspace_io::git_operation(tree).await.is_some(),
        branch: git_text(tree, &["symbolic-ref", "--short", "-q", "HEAD"]).await?,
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
    // Every entry but build output, and where to look for what is in it.
    let (mut listed, mut places) = (Vec::new(), Vec::new());
    let mut entries = status.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let (Some(code), Some(name)) = (entry.get(..2), entry.get(3..)) else {
            facts.uncommitted = true;
            listed.push(entry.to_owned());
            continue;
        };
        let place = tree.join(name);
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
                        continue;
                    }
                    _ => facts.ignored.push(name.to_owned()),
                }
            }
            _ => {
                facts.uncommitted = true;
                // A rename is followed by the name it had.
                if code.contains(['R', 'C']) {
                    listed.extend(entries.next().map(str::to_owned));
                }
            }
        }
        listed.push(entry.to_owned());
        places.push(place);
    }
    for entry in raw(tree, &["ls-files", "-v", "-z"]).await?.split('\0') {
        let Some((tag, name)) = entry.split_once(' ') else {
            continue;
        };
        // Lower case is assume-unchanged. `S` is skip-worktree, which a
        // sparse checkout sets on files it leaves out.
        let place = tree.join(name);
        if tag.starts_with(|c: char| c.is_ascii_lowercase())
            || (tag == "S" && std::fs::symlink_metadata(&place).is_ok())
        {
            facts.hidden.push(name.to_owned());
            listed.push(entry.to_owned());
            places.push(place);
        }
    }
    if !sealed {
        return Ok(facts);
    }
    // The mode and object each changed file has in the index, which the letters
    // above do not tell: staging another part of a file leaves them as they are.
    let staged = raw(
        tree,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--no-show-stash",
            "--untracked-files=no",
            "--ignore-submodules=none",
        ],
    )
    .await?;
    let mut seal = Sha256::new();
    let own = (&admin, facts.identity, identity(&admin).ok());
    seal.update(format!(
        "{own:?} {:?} {:?} {listed:?} {staged:?}",
        facts.branch, facts.head
    ));
    facts.seal = tokio::task::spawn_blocking(move || {
        for place in places {
            seal_path(&mut seal, &place);
        }
        format!("{:x}", seal.finalize())
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(facts)
}

async fn facts(
    repo: &Path,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    base_commit: Option<&str>,
) -> Result<Facts> {
    let tree = Path::new(path);
    let mut facts = contents(tree).await?;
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
            // One that was `legacy` may have been recorded without knowing.
            Some(record) => (
                Some(record.base.as_str()).filter(|base| !base.is_empty()),
                Some(record.base_commit.as_str()).filter(|commit| !commit.is_empty()),
            ),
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

/// A workspace whose directory is `place` or in it.
fn workspace_in<'a>(ledger: &'a Ledger, place: &Path) -> Option<&'a Path> {
    let mut roots = ledger.workspaces.iter().map(PathBuf::as_path);
    roots.find(|root| root.starts_with(place))
}

/// Another worktree of the repository, inside `place`.
fn worktree_in<'a>(all: &'a [GitWorktree], place: &Path) -> Option<&'a Path> {
    let mut paths = all.iter().map(|tree| Path::new(&tree.path));
    paths.find(|path| *path != place && path.starts_with(place))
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
    // The ticket is another machine's, which has not confirmed it, or its
    // worker is on another machine, which still has code for this worktree.
    if crate::remote_runs::keeps(state, &tree.path).await?
        || crate::remote_dispatch::keeps(state, &tree.path).await?
    {
        reasons.push("ticket_active");
    }
    if workspace_in(ledger, place).is_some() {
        reasons.push("workspace_root");
    }
    if worktree_in(all, place).is_some() {
        reasons.push("nested_worktree");
    }
    Ok(assessed)
}

/// Since when the commits a recorded worktree is at are known to be safe.
/// Kept with the record from the first look that finds them so; other commits
/// start it over.
async fn saved_since(
    state: &AppState,
    record: &TicketWorktree,
    facts: &Facts,
    branch: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    if facts.branch.as_deref() != branch {
        return Ok(record.saved_at);
    }
    let head = facts.head.clone().filter(|_| facts.saved);
    if head == record.saved_commit {
        return Ok(record.saved_at);
    }
    let (id, saved) = (record.id, head.map(|head| (head, now)));
    let at = saved.as_ref().map(|(_, at)| *at);
    db(state, move |store| {
        store.set_ticket_worktree_saved(id, saved.as_ref())
    })
    .await?;
    Ok(at)
}

/// Why what a worktree holds keeps it.
fn holding(facts: &Facts, branch: Option<&str>) -> Vec<&'static str> {
    let on_branch = facts.branch.is_some() && facts.branch.as_deref() == branch;
    [
        (facts.locked, "locked"),
        (facts.operation, "git_operation"),
        (facts.uncommitted, "uncommitted_changes"),
        (facts.untracked, "untracked_files"),
        (!facts.hidden.is_empty(), "hidden_changes"),
        (!facts.ignored.is_empty(), "ignored_files"),
        (!on_branch, "branch_changed"),
        (on_branch && !facts.saved, "local_commits"),
    ]
    .into_iter()
    .filter_map(|(holds, reason)| holds.then_some(reason))
    .collect()
}

/// How closely to look.
#[derive(Clone, Copy)]
enum Look<'a> {
    /// For a listing: what Git said a moment ago will do.
    Listing,
    /// Git and the disk now, before anything was measured.
    Now,
    /// The last look before deleting what was measured just now.
    Last(&'a Sized),
}

/// Apply the rules to one worktree.
async fn assess(
    state: &AppState,
    repo: &Path,
    ledger: &Ledger,
    all: &[GitWorktree],
    tree: &GitWorktree,
    now: DateTime<Utc>,
    look: Look<'_>,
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
    let remembered = matches!(look, Look::Listing)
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
    if let Look::Last(size) = look
        && size.artifacts != facts.artifacts
    {
        reasons.push("changed");
        return Ok(assessed);
    }
    let saved_at = match &assessed.record {
        Some(record) => saved_since(state, record, &facts, assessed.branch.as_deref(), now).await?,
        None => None,
    };
    assessed.artifacts_may_go = true;
    let held = reasons.len();
    reasons.extend(holding(&facts, assessed.branch.as_deref()));
    assessed.nested = match look {
        Look::Last(size) => size.nested.clone(),
        Look::Now => Vec::new(),
        Look::Listing => {
            // Found while measuring; a listing does not search the disk.
            let sizes = SIZES.lock().expect("sizes");
            let size = sizes.get(&tree.path);
            size.map_or_else(Vec::new, |size| size.nested.clone())
        }
    };
    if !assessed.nested.is_empty() {
        reasons.push("nested_worktree");
    }
    if reasons.len() == held {
        // A ticket's last change is its end: nothing changes it afterwards.
        // Work saved only later stays as long from then on.
        let due = if facts.unchanged {
            ticket.updated_at
        } else {
            saved_at.map_or(ticket.updated_at, |at| at.max(ticket.updated_at))
                + Duration::days(KEEP_DAYS)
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
    /// The first Git checkout found in it, or part of it that could not be
    /// read and so may hold one.
    checkout: Option<PathBuf>,
}

/// Whether a `.git` is a repository's or leads to one. A file that only has
/// the name does not.
fn is_git_entry(path: &Path, meta: &std::fs::Metadata) -> bool {
    use std::io::Read;
    let mut start = [0; 7];
    !meta.is_file()
        || match std::fs::File::open(path) {
            Ok(mut file) => file.read_exact(&mut start).is_ok() && &start == b"gitdir:",
            Err(_) => true,
        }
}

/// Bytes on disk under `path`, links not followed. A file linked twice in
/// here counts once; one also linked from elsewhere (a pnpm store) counts,
/// so this is an estimate of what removing it frees. A checkout is anything
/// with a `.git`, submodules included, and a bare repository; `path`'s own
/// counts too.
fn walk(path: &Path) -> Walk {
    let mut found = Walk::default();
    #[cfg(unix)]
    let mut linked = HashSet::new();
    let mut left = vec![path.to_owned()];
    while let Some(path) = left.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            found.checkout.get_or_insert(path);
            continue;
        };
        if path.file_name().is_some_and(|name| name == ".git") && is_git_entry(&path, &meta) {
            let holder = path.parent().unwrap_or(&path).to_owned();
            found.checkout.get_or_insert(holder);
        } else if meta.is_dir()
            && path.join("HEAD").is_file()
            && path.join("objects").is_dir()
            && path.join("refs").is_dir()
        {
            found.checkout.get_or_insert_with(|| path.clone());
        }
        if meta.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => left.push(entry.path()),
                            Err(_) => {
                                found.checkout.get_or_insert_with(|| path.clone());
                            }
                        }
                    }
                }
                Err(_) => {
                    found.checkout.get_or_insert_with(|| path.clone());
                }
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

/// Measure a worktree and its rebuildable directories, and find the checkouts
/// in those.
async fn size_up(path: &str, artifacts: Vec<String>) -> Result<Sized> {
    let tree = PathBuf::from(path);
    tokio::task::spawn_blocking(move || {
        let (mut nested, mut artifact_bytes) = (Vec::new(), 0);
        for directory in &artifacts {
            let found = walk(&tree.join(directory));
            if found.checkout.is_some() {
                nested.push(directory.clone());
            } else {
                artifact_bytes += found.bytes;
            }
        }
        Sized {
            at: Instant::now(),
            total: walk(&tree).bytes,
            artifacts,
            nested,
            artifact_bytes,
        }
    })
    .await
    .map_err(ApiError::internal)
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
            if let Ok(size) = size_up(&path, artifacts).await {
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
        entries.push(assess(state, repo, &ledger, all, tree, now, Look::Listing).await?);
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
    if let Some(facts) = &entry.facts {
        show_contents(&mut view, facts);
    }
    view
}

/// What the person must know to delete it, and what binds their word to it.
fn show_contents(view: &mut Value, facts: &Facts) {
    view["confirm"] = json!(facts.seal);
    if !facts.ignored.is_empty() {
        view["ignored_files"] = json!(facts.ignored.iter().take(MAX_NAMES).collect::<Vec<_>>());
    }
}

/// The contents of a worktree the rules had no reason to look into, for the
/// person who may delete it all the same. None where that is refused anyway.
async fn seen(entry: &Assessed) -> Option<Arc<Facts>> {
    let path = &entry.tree.path;
    let refused = ["session_running", "preparing"];
    if entry.facts.is_some() || refused.iter().any(|one| entry.reasons.contains(one)) {
        return entry.facts.clone();
    }
    let remembered = SEEN.lock().expect("worktree contents").get(path).cloned();
    if let Some((at, facts)) = remembered
        && at.elapsed() < FACTS_TTL
    {
        return Some(facts);
    }
    let tree = Path::new(path);
    let found = match workspace_io::check_worktree_for_removal(tree).await {
        Ok(true) => contents(tree).await,
        Ok(false) => Ok(Facts {
            seal: "missing".to_owned(),
            ..Facts::default()
        }),
        Err(error) => Err(error.into()),
    };
    let found = found
        .inspect_err(|error| tracing::warn!(worktree = %path, "worktree could not be looked into: {}", error.message))
        .ok()
        .map(Arc::new)?;
    SEEN.lock()
        .expect("worktree contents")
        .insert(path.clone(), (Instant::now(), found.clone()));
    Some(found)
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
    let (mut rows, measuring) = views(&state, &entries);
    // Several at a time: a repository may have hundreds.
    let looks: Vec<_> = futures_util::stream::iter(entries.iter().map(seen))
        .buffered(8)
        .collect()
        .await;
    for (row, facts) in rows.iter_mut().zip(looks) {
        if let Some(facts) = facts {
            show_contents(row, &facts);
        }
    }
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

/// Clean one worktree if the rules allow it now. Never forces anything.
async fn clean(
    state: &AppState,
    repo: &Path,
    path: &str,
    mode: Mode,
    asker: Asker,
    now: DateTime<Utc>,
) -> Cleaned {
    let result = match clean_claimed(state, repo, path, mode, asker, now).await {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(worktree = %path, "worktree was not cleaned up: {}", error.message);
            skipped(path, "failed")
        }
    };
    // Whatever was read of it may have changed, also when it stays.
    FACTS.lock().expect("worktree facts").remove(path);
    if result.outcome != Outcome::Skipped || result.reason == Some("failed") {
        SIZES.lock().expect("sizes").remove(path);
    }
    if result.outcome != Outcome::Skipped {
        tracing::info!(worktree = %path, outcome = ?result.outcome, reason = ?result.reason, freed = result.freed_bytes, by = ?asker, "worktree cleaned up");
    }
    result
}

/// Measure a worktree and then check all of it, so that nothing slow comes
/// between the check and what is deleted after it.
async fn last_look(
    state: &AppState,
    repo: &Path,
    tree: &GitWorktree,
    now: DateTime<Utc>,
) -> Result<(Assessed, Sized)> {
    let all = workspace_io::git_branches(repo).await?.worktrees;
    let known = ledger(state).await?;
    let first = assess(state, repo, &known, &all, tree, now, Look::Now).await?;
    let artifacts = first.facts.as_ref().map(|facts| facts.artifacts.clone());
    let size = size_up(&tree.path, artifacts.unwrap_or_default()).await?;
    reached("measured", &tree.path);
    let all = workspace_io::git_branches(repo).await?.worktrees;
    if !all.iter().any(|other| other.path == tree.path) {
        return Err(ApiError::conflict("the worktree changed meanwhile"));
    }
    let known = ledger(state).await?;
    let entry = assess(state, repo, &known, &all, tree, now, Look::Last(&size)).await?;
    Ok((entry, size))
}

async fn clean_claimed(
    state: &AppState,
    repo: &Path,
    path: &str,
    mode: Mode,
    asker: Asker,
    now: DateTime<Utc>,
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
        Claim::take(path)?
    };
    reached("claimed", path);
    let (mut entry, mut size) = last_look(state, repo, tree, now).await?;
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
    if mode == Mode::Worktree && entry.legacy {
        // Before anything goes, so that whatever is made at its path later is
        // not taken for it because sessions are still bound there.
        adopt(state, &entry).await?;
        (entry, _) = last_look(state, repo, tree, now).await?;
        if entry.status != Status::Removable {
            return Ok(skipped(path, entry.why()));
        }
    }
    // Build output first also when all of it goes: that is nearly all there is
    // to delete, and Git, which has little time for it, cut off halfway would
    // leave tracked files missing.
    let gone = delete(&entry).await;
    let stays = |reason| Cleaned {
        path: path.to_owned(),
        outcome: if gone.any {
            Outcome::ArtifactsRemoved
        } else {
            Outcome::Skipped
        },
        freed_bytes: gone.bytes,
        reason,
    };
    if mode == Mode::Artifacts {
        let nested = (!entry.nested.is_empty()).then_some("nested_worktree");
        let none = (!gone.any).then_some("no_artifacts");
        return Ok(stays(gone.reason.or(nested).or(none)));
    }
    if gone.reason.is_some() {
        return Ok(stays(gone.reason));
    }
    if gone.any {
        (entry, size) = last_look(state, repo, tree, now).await?;
        if entry.status != Status::Removable {
            return Ok(stays(Some(entry.why())));
        }
        // Made again meanwhile. Git would delete it without looking.
        if !entry.artifacts().is_empty() {
            return Ok(stays(Some("changed")));
        }
    }
    reached("checked", path);
    if let Err(error) = workspace_io::git_worktree_remove(repo, path, false).await {
        tracing::warn!(worktree = %path, "worktree was not removed: {}", error.message);
        return Ok(stays(Some("failed")));
    }
    Ok(Cleaned {
        path: path.to_owned(),
        outcome: Outcome::Removed,
        freed_bytes: gone.bytes + size.total,
        reason: None,
    })
}

/// What became of a worktree's build output.
#[derive(Default)]
struct Gone {
    any: bool,
    bytes: u64,
    /// Why some of it stays.
    reason: Option<&'static str>,
}

/// Delete build output where it is, one directory after the other. One with a
/// checkout in it stays; anything else unexpected ends it there. What stops
/// halfway can be built again, or deleted next time.
async fn delete(entry: &Assessed) -> Gone {
    let mut gone = Gone::default();
    for directory in entry.artifacts() {
        match delete_one(entry, &directory).await {
            Ok(Ok(bytes)) => {
                gone.any = true;
                gone.bytes += bytes;
            }
            Ok(Err(reason)) => {
                gone.reason = Some(reason);
                if reason != "nested_worktree" {
                    break;
                }
            }
            Err(error) => {
                tracing::warn!(worktree = %entry.tree.path, directory, "build output was not deleted: {}", error.message);
                gone.reason = Some("failed");
                break;
            }
        }
        reached("deleted", &entry.tree.path);
    }
    gone
}

/// Delete one directory, following no link; how much that freed, or why it
/// stays. Deleting the ones before may have taken a while, so all that allows
/// it is asked again: the slow search for checkouts, then the rest.
async fn delete_one(
    entry: &Assessed,
    directory: &str,
) -> Result<std::result::Result<u64, &'static str>> {
    let tree = Path::new(&entry.tree.path);
    let place = tree.join(directory);
    let searched = place.clone();
    let found = tokio::task::spawn_blocking(move || walk(&searched))
        .await
        .map_err(ApiError::internal)?;
    if found.checkout.is_some() {
        return Ok(Err("nested_worktree"));
    }
    let Some(facts) = &entry.facts else {
        return Ok(Err("check_failed"));
    };
    let admin = said(tree, &["rev-parse", "--absolute-git-dir"]).await?;
    let marker = tokio::fs::read_to_string(Path::new(&admin).join(MARKER)).await;
    let same = workspace_io::check_worktree_for_removal(tree).await?
        && identity(tree).is_ok_and(|found| found == facts.identity)
        && marker.ok() == facts.marker;
    // The directory itself, not only what is in it. check-ignore refuses the
    // literal pathspecs run_git asks for; `./` keeps a leading colon a name.
    let name = format!("./{directory}");
    let ask = [
        "--no-literal-pathspecs",
        "check-ignore",
        "--no-index",
        "--",
        &name,
    ];
    let ignored = git_text(tree, &ask)
        .await?
        .is_some_and(|name| !name.is_empty());
    let tracked = raw(tree, &["ls-files", "-z", "--", directory]).await?;
    if !same || !ignored || !tracked.is_empty() || !real_directory(tree, directory) {
        return Ok(Err("changed"));
    }
    tokio::task::spawn_blocking(move || std::fs::remove_dir_all(place))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Ok(found.bytes))
}

/// Record a worktree from before the record, which the person chose to remove.
/// Should the removal fail it is one like any other from then on.
async fn adopt(state: &AppState, entry: &Assessed) -> Result<()> {
    let Some(ticket) = &entry.ticket else {
        return Err(ApiError::conflict("the worktree has no ticket"));
    };
    let (base, commit) = entry.start();
    let row = TicketWorktree {
        id: Uuid::new_v4(),
        path: entry.tree.path.clone(),
        workspace_id: ticket.workspace_id,
        ticket_id: ticket.id,
        branch: entry.branch.clone().unwrap_or_default(),
        base: base.unwrap_or_default().to_owned(),
        base_commit: commit.unwrap_or_default().to_owned(),
        created_at: Utc::now(),
        // The person chose it as it was listed: by the ticket's end alone.
        saved_commit: entry.facts.as_ref().and_then(|facts| facts.head.clone()),
        saved_at: Some(ticket.updated_at),
    };
    register(state, row).await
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
// By hand.

/// The worktree a request names, and all of them. Nothing is asked of a path
/// before Git says it is one.
async fn named(repo: &Path, path: &str) -> Result<Vec<GitWorktree>> {
    let all = workspace_io::git_branches(repo).await?.worktrees;
    match all.iter().find(|tree| tree.path == path) {
        Some(tree) if !tree.main => Ok(all),
        Some(_) => Err(ApiError::bad(
            "The repository's own checkout cannot be removed",
        )),
        None => Err(ApiError::bad("Not a worktree of this repository")),
    }
}

/// What a confirmation to delete a worktree is bound to, as it is now.
pub(crate) async fn confirmation(path: &str) -> Result<String> {
    let tree = Path::new(path);
    if !workspace_io::check_worktree_for_removal(tree).await? {
        return Ok("missing".to_owned());
    }
    Ok(contents(tree).await?.seal)
}

/// What a worktree holds that Git's status does not tell and deleting it would
/// lose, by name.
pub(crate) struct Unseen {
    /// Files Git was told not to look at.
    pub(crate) hidden: Vec<String>,
    /// Ignored files, but for what a build makes again.
    pub(crate) ignored: Vec<String>,
}

pub(crate) async fn unseen(tree: &Path) -> Result<Unseen> {
    let facts = look(tree, false).await?;
    Ok(Unseen {
        hidden: facts.hidden,
        ignored: facts.ignored,
    })
}

/// Refuse a worktree that is not on `branch`, or has any file the cleanup would
/// keep it for: for one that goes without the person being shown what is in it.
/// Answers what its deletion is bound to.
pub(crate) async fn holds_nothing(path: &str, branch: &str) -> Result<String> {
    let tree = Path::new(path);
    if !workspace_io::check_worktree_for_removal(tree).await? {
        return Ok("missing".to_owned());
    }
    let facts = contents(tree).await?;
    let why = if facts.branch.as_deref() != Some(branch) {
        "Its worktree is on another branch now.".to_owned()
    } else if facts.uncommitted || facts.untracked {
        "Its worktree has uncommitted changes.".to_owned()
    } else if !facts.hidden.is_empty() {
        "Its worktree has changes Git was told to hide.".to_owned()
    } else if !facts.ignored.is_empty() {
        let names = facts.ignored.iter().take(3).cloned().collect::<Vec<_>>();
        format!("Its worktree has files Git ignores: {}", names.join(", "))
    } else {
        return Ok(facts.seal);
    };
    Err(ApiError::conflict(why))
}

/// Refuse a worktree with another checkout or a workspace in it, whoever asks
/// and forced or not: Git deletes ignored ones without a word. Searches the
/// whole directory, which may take seconds, so call it before what is quick.
pub(crate) async fn nothing_inside(state: &AppState, repo: &Path, path: &str) -> Result<()> {
    registered_inside(state, repo, path).await?;
    let tree = PathBuf::from(path);
    let found = tokio::task::spawn_blocking(move || {
        let entries = match std::fs::read_dir(&tree) {
            Ok(entries) => entries,
            // Only its record is left to remove.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => return Some(tree),
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return Some(tree);
            };
            // Its own `.git` is what makes it a worktree.
            if entry.file_name() != ".git"
                && let Some(inside) = walk(&entry.path()).checkout
            {
                return Some(inside);
            }
        }
        None
    })
    .await
    .map_err(ApiError::internal)?;
    reached("searched", path);
    found.map_or(Ok(()), |inside| Err(holds_checkout(&inside)))
}

fn holds_checkout(inside: &Path) -> ApiError {
    ApiError::conflict(format!(
        "Not deleted: {} is another Git checkout inside this worktree, or cannot be read. Move or remove it first.",
        inside.display()
    ))
}

/// The part of `nothing_inside` that takes no time.
async fn registered_inside(state: &AppState, repo: &Path, path: &str) -> Result<()> {
    let (all, place) = (named(repo, path).await?, Path::new(path));
    if let Some(inside) = worktree_in(&all, place) {
        return Err(holds_checkout(inside));
    }
    if let Some(root) = workspace_in(&ledger(state).await?, place) {
        return Err(ApiError::conflict(format!(
            "Not deleted: {} in this worktree is the directory of a workspace in Tendly.",
            root.display()
        )));
    }
    Ok(())
}

/// Refuse what is not what `confirm` was given for.
pub(crate) async fn still_confirmed(path: &str, confirm: Option<&str>) -> Result<()> {
    if confirm != Some(confirmation(path).await?.as_str()) {
        FACTS.lock().expect("worktree facts").remove(path);
        SEEN.lock().expect("worktree contents").remove(path);
        return Err(ApiError::conflict(
            "This worktree changed since it was shown. Check it again before deleting it.",
        ));
    }
    Ok(())
}

/// Delete a worktree by hand, after `nothing_inside`: only if it still is what
/// was confirmed, looked at last of all. The way every deletion but the
/// cleanup's own goes.
pub(crate) async fn remove(
    state: &AppState,
    repo: &Path,
    path: &str,
    force: bool,
    confirm: Option<&str>,
) -> Result<()> {
    registered_inside(state, repo, path).await?;
    still_confirmed(path, confirm).await?;
    workspace_io::git_worktree_remove(repo, path, force).await?;
    Ok(())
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
    for record in records {
        // Gone, by cleanup or by hand.
        if tokio::fs::symlink_metadata(&record.path).await.is_err() {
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
    // Looked at without the lock first; most have nothing to do.
    let known = ledger(state).await?;
    let entry = assess(state, &repo, &known, &all, tree, now, Look::Now).await?;
    let mode = match entry.status {
        Status::InUse => return Ok(None),
        Status::Removable => Mode::Worktree,
        _ if entry.artifacts_may_go && !entry.artifacts().is_empty() => Mode::Artifacts,
        _ => return Ok(Some(entry.auto_at.map_or(later, |due| due.min(later)))),
    };
    let mut done = clean(state, &repo, &record.path, mode, Asker::Tendly, now).await;
    if mode == Mode::Worktree && done.reason == Some("nested_worktree") {
        // Only measuring found that; what is not around the checkout goes.
        done = clean(
            state,
            &repo,
            &record.path,
            Mode::Artifacts,
            Asker::Tendly,
            now,
        )
        .await;
    }
    Ok(match (done.outcome, done.reason) {
        (_, Some("failed")) => Some(now + Duration::hours(1)),
        (Outcome::ArtifactsRemoved, None) => {
            Some(entry.auto_at.map_or(later, |due| due.min(later)))
        }
        // Nothing more to do while the checkout is in there.
        (_, Some("nested_worktree")) => Some(later),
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
