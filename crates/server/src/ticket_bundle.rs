//! Moving a ticket's code between two paired machines as a git bundle, with no
//! remote in between: pack what the other side lacks, check what came back, and
//! only then let it into a repository.
//!
//! Everything read out of a bundle, and every commit id the other machine
//! names, is untrusted. A bundle is unpacked into a throwaway bare repository
//! that borrows the real one's objects; its tree is checked there, and only
//! then fetched into the real one with Git's object checks on. A bundle that is
//! refused leaves no ref and no object behind.
//!
//! The network side and the scheduler that call this come with later tickets.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
};

use axum::http::StatusCode;
use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::{
    ApiError,
    workspace_io::{
        COMMIT_TIMEOUT, IoError, git_error, parse_worktrees, run_git, valid_branch, valid_rev,
    },
};

/// The largest bundle that is sent or taken in.
#[allow(dead_code)] // For the transfer and dispatch tickets.
pub(crate) const MAX_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;

/// The one ref a bundle carries. Fixed, so that no name the other machine
/// chose ever reaches Git.
const BUNDLE_REF: &str = "refs/tendly/bundle";
const MAX_HEADER_BYTES: u64 = 1024 * 1024;
const MAX_PREREQUISITES: usize = 8192;
/// How many commits one side may report for matching histories.
const MAX_REPORTED_COMMITS: usize = 1024;
/// The LFS specification keeps a pointer file below this.
const LFS_POINTER_LIMIT: u64 = 1024;
const LISTED: usize = 10;

/// Settings every command here runs with: no hooks, Git's object checks on
/// whatever is received, and no housekeeping started behind the caller's back.
const HARDENED: [&str; 12] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "fetch.fsckObjects=true",
    "-c",
    "transfer.fsckObjects=true",
    "-c",
    "protocol.file.allow=always",
    "-c",
    "gc.auto=0",
    "-c",
    "maintenance.auto=false",
];

type Result<T> = std::result::Result<T, BundleError>;

/// Why code could not be packed or taken in.
#[derive(Debug)]
pub(crate) enum BundleError {
    /// Over the limit. `whole` says whether `size` is the full size or only
    /// what had arrived when reading stopped.
    TooLarge {
        size: u64,
        limit: u64,
        whole: bool,
    },
    /// A commit id, ref name, branch or bundle header that is not acceptable.
    Invalid(String),
    /// The bundle is damaged or cut short.
    Corrupt(String),
    /// Git's object check refused what the bundle holds.
    Integrity(String),
    /// The bundle does not hold the commit it was said to.
    CommitMismatch {
        declared: String,
        found: String,
    },
    /// Commits that are needed and not in this repository.
    MissingCommits(Vec<String>),
    /// The result does not build on the commit the work started from.
    NotDescendant {
        base: String,
        head: String,
    },
    /// Names that are one file where case and normalization are ignored.
    CaseCollision(Vec<(String, String)>),
    Submodules(Vec<String>),
    LfsPointers(Vec<String>),
    /// File names that are not UTF-8.
    UnreadableNames(Vec<String>),
    /// The branch has commits the result does not. The result stays at `kept`.
    NotFastForward {
        branch: String,
        tip: String,
        head: String,
        kept: String,
    },
    /// Git would not move the branch, for instance over uncommitted or ignored
    /// files. The result stays at `kept`.
    BranchBlocked {
        branch: String,
        reason: String,
        kept: String,
    },
    /// The run's ref already names another commit.
    RefTaken(String),
    /// Git or the file system failed here.
    Git(String),
}

fn listed<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    let mut text = items
        .iter()
        .take(LISTED)
        .map(show)
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > LISTED {
        text.push_str(&format!(" and {} more", items.len() - LISTED));
    }
    text
}

/// Two names that look the same on screen say why they are not.
fn collision(pair: &(String, String)) -> String {
    let (first, second) = pair;
    let nfc = ComposingNormalizer::new_nfc();
    let note = if nfc.normalize(first) == nfc.normalize(second) {
        " (the same name in two Unicode normalizations)"
    } else {
        ""
    };
    format!("{first:?} and {second:?}{note}")
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MIB: f64 = 1024.0 * 1024.0;
        let quoted = |path: &String| format!("{path:?}");
        match self {
            Self::TooLarge { size, limit, whole } => write!(
                f,
                "The code bundle is {}{:.1} MiB ({size} bytes); the limit is {:.1} MiB",
                if *whole { "" } else { "at least " },
                *size as f64 / MIB,
                *limit as f64 / MIB,
            ),
            Self::Invalid(what) => write!(f, "{what}"),
            Self::Corrupt(why) => write!(f, "The code bundle is damaged or incomplete: {why}"),
            Self::Integrity(why) => {
                write!(f, "The code bundle failed Git's object check: {why}")
            }
            Self::CommitMismatch { declared, found } => write!(
                f,
                "The code bundle holds commit {found}, not the declared {declared}"
            ),
            Self::MissingCommits(commits) => write!(
                f,
                "This repository lacks commits that are needed: {}",
                listed(commits, String::clone)
            ),
            Self::NotDescendant { base, head } => write!(
                f,
                "Commit {head} does not build on {base}, the commit the work started from"
            ),
            Self::CaseCollision(pairs) => write!(
                f,
                "Some names differ only in case or Unicode normalization, so macOS would keep \
                 only one file of each and the worktree would always show changes. Rename them: {}",
                listed(pairs, collision)
            ),
            Self::Submodules(paths) => write!(
                f,
                "Submodules are not supported when a ticket runs on another machine: {}",
                listed(paths, quoted)
            ),
            Self::LfsPointers(paths) => write!(
                f,
                "Git LFS files are not supported when a ticket runs on another machine, since \
                 only their pointers would be sent: {}",
                listed(paths, quoted)
            ),
            Self::UnreadableNames(paths) => write!(
                f,
                "Some file names are not valid UTF-8: {}",
                listed(paths, quoted)
            ),
            Self::NotFastForward {
                branch,
                tip,
                head,
                kept,
            } => write!(
                f,
                "Branch {branch} is at {tip}, which {head} does not contain, so it cannot be \
                 fast-forwarded. The result is kept at {kept}"
            ),
            Self::BranchBlocked {
                branch,
                reason,
                kept,
            } => write!(
                f,
                "Branch {branch} could not be fast-forwarded: {reason}. The result is kept at {kept}"
            ),
            Self::RefTaken(name) => write!(f, "{name} already names another commit"),
            Self::Git(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for BundleError {}

impl From<IoError> for BundleError {
    fn from(error: IoError) -> Self {
        Self::Git(error.message)
    }
}

impl From<std::io::Error> for BundleError {
    fn from(error: std::io::Error) -> Self {
        Self::Git(error.to_string())
    }
}

impl From<BundleError> for ApiError {
    fn from(error: BundleError) -> Self {
        let status = match error {
            BundleError::TooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            BundleError::Invalid(_)
            | BundleError::Corrupt(_)
            | BundleError::Integrity(_)
            | BundleError::CommitMismatch { .. } => StatusCode::BAD_REQUEST,
            _ => StatusCode::CONFLICT,
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

/// A private temporary directory, removed with all it holds when dropped.
struct Scratch(PathBuf);

#[cfg(test)]
thread_local! {
    static SCRATCHES: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Scratch {
    fn new() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("tendly-bundle-{}", Uuid::new_v4()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        #[cfg(test)]
        SCRATCHES.with(|all| all.borrow_mut().push(path.clone()));
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A bundle in a temporary file, deleted when this is dropped.
pub(crate) struct BundleFile {
    _scratch: Scratch,
    path: PathBuf,
    size: u64,
}

impl fmt::Debug for BundleFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BundleFile")
            .field("path", &self.path)
            .field("size", &self.size)
            .finish()
    }
}

impl BundleFile {
    /// Where to read it from to send it.
    #[allow(dead_code)] // For the transfer ticket.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[allow(dead_code)] // For the transfer ticket.
    pub(crate) fn size(&self) -> u64 {
        self.size
    }

    /// Write what arrives from the other machine to a temporary file, a piece
    /// at a time, stopping as soon as it is over `max_bytes`.
    #[allow(dead_code)] // For the transfer ticket.
    pub(crate) async fn receive(
        mut reader: impl AsyncRead + Unpin,
        max_bytes: u64,
    ) -> Result<Self> {
        let scratch = Scratch::new()?;
        let path = scratch.0.join("in.bundle");
        let mut file = tokio::fs::File::create_new(&path).await?;
        let mut buffer = vec![0; 64 * 1024];
        let mut size = 0u64;
        loop {
            let read = reader.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            size += read as u64;
            if size > max_bytes {
                return Err(BundleError::TooLarge {
                    size,
                    limit: max_bytes,
                    whole: false,
                });
            }
            file.write_all(&buffer[..read]).await?;
        }
        file.flush().await?;
        Ok(Self {
            _scratch: scratch,
            path,
            size,
        })
    }
}

/// What to send so that the other machine has a commit.
#[derive(Debug)]
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) enum Outbound {
    /// It has the commit already.
    NotNeeded,
    Bundle(BundleFile),
}

/// What a run has to send back.
#[derive(Debug)]
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) enum Returned {
    /// No commit past the one the work started from.
    NoChanges,
    Bundle {
        head: String,
        bundle: BundleFile,
    },
}

/// A repository by its Git directory, shared by all of its worktrees.
struct Repo(PathBuf);

struct Ran {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    ok: bool,
}

impl Ran {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    fn error(&self) -> String {
        git_error(&self.stderr)
    }

    fn lines(&self) -> Vec<String> {
        self.text().lines().map(str::to_owned).collect()
    }
}

async fn run_in(directory: &Path, args: &[&str]) -> Result<Ran> {
    let args = HARDENED
        .iter()
        .chain(args)
        .map(|arg| (*arg).to_owned())
        .collect();
    let (stdout, stderr, ok) = run_git(directory, args, COMMIT_TIMEOUT).await?;
    Ok(Ran { stdout, stderr, ok })
}

impl Repo {
    async fn of(path: &Path) -> Result<Self> {
        let found = run_in(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?;
        if !found.ok {
            return Err(BundleError::Git(found.error()));
        }
        Ok(Self(PathBuf::from(found.text())))
    }

    /// Run Git on this repository, whatever it answers.
    async fn run(&self, args: &[&str]) -> Result<Ran> {
        let mut all = vec!["--git-dir=."];
        all.extend_from_slice(args);
        run_in(&self.0, &all).await
    }

    /// Run Git on this repository; a refusal is an error.
    async fn said(&self, args: &[&str]) -> Result<Ran> {
        let ran = self.run(args).await?;
        if !ran.ok {
            return Err(BundleError::Git(ran.error()));
        }
        Ok(ran)
    }

    async fn object_format(&self) -> Result<String> {
        Ok(self
            .said(&["rev-parse", "--show-object-format"])
            .await?
            .text())
    }

    async fn is_commit(&self, oid: &str) -> Result<bool> {
        let kind = self.run(&["cat-file", "-t", oid]).await?;
        Ok(kind.ok && kind.text() == "commit")
    }

    /// Those of `oids` that are commits here. They must be checked ids.
    async fn present(&self, oids: &[String]) -> Result<Vec<String>> {
        if oids.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["rev-list", "--no-walk=unsorted", "--ignore-missing"];
        args.extend(oids.iter().map(String::as_str));
        Ok(self.said(&args).await?.lines())
    }

    async fn is_ancestor(&self, ancestor: &str, of: &str) -> Result<bool> {
        let ran = self
            .run(&["merge-base", "--is-ancestor", ancestor, of])
            .await?;
        // A plain "no" is silent; a failure says what went wrong.
        if !ran.ok && !ran.stderr.is_empty() {
            return Err(BundleError::Git(ran.error()));
        }
        Ok(ran.ok)
    }

    /// Point a ref that is the run's own at `oid`, never moving it.
    async fn create_ref(&self, name: &str, oid: &str) -> Result<()> {
        let absent = "0".repeat(oid.len());
        let made = self
            .run(&["update-ref", "--no-deref", name, oid, &absent])
            .await?;
        if made.ok {
            return Ok(());
        }
        let now = self
            .run(&["rev-parse", "--verify", "--quiet", name])
            .await?;
        if !now.ok {
            Err(BundleError::Git(made.error()))
        } else if now.text() == oid {
            Ok(())
        } else {
            Err(BundleError::RefTaken(name.to_owned()))
        }
    }
}

/// A commit id from the other machine or a caller: full, lowercase hex, so it
/// can be neither an option nor any other way of naming a revision.
fn checked_oid(oid: &str) -> Result<&str> {
    if matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(oid)
    } else {
        let shown: String = oid.chars().take(80).collect();
        Err(BundleError::Invalid(format!(
            "Not a full commit id: {shown:?}"
        )))
    }
}

/// A bare repository of our own that reads `real`'s objects and writes only
/// its own.
struct Quarantine {
    repo: Repo,
    _scratch: Scratch,
}

impl Quarantine {
    async fn new(real: &Repo) -> Result<Self> {
        let scratch = Scratch::new()?;
        let directory = scratch.0.join("repo.git");
        let format = format!("--object-format={}", real.object_format().await?);
        let name = directory
            .to_str()
            .ok_or_else(|| BundleError::Git("The temporary directory is not UTF-8".into()))?;
        let made = run_in(
            &scratch.0,
            &[
                // `packed-refs` is written by hand below.
                "-c",
                "init.defaultRefFormat=files",
                "init",
                "--bare",
                "--quiet",
                "--template=",
                &format,
                name,
            ],
        )
        .await?;
        if !made.ok {
            return Err(BundleError::Git(made.error()));
        }
        let info = directory.join("objects/info");
        tokio::fs::create_dir_all(&info).await?;
        let objects = real.0.join("objects");
        tokio::fs::write(
            info.join("alternates"),
            format!("{}\n", objects.to_string_lossy()),
        )
        .await?;
        // A shallow repository's history ends where it says it does.
        match tokio::fs::copy(real.0.join("shallow"), directory.join("shallow")).await {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Self {
            repo: Repo(directory),
            _scratch: scratch,
        })
    }
}

/// Pack `tip` and the history behind it that `^have` does not cover.
async fn create_bundle(
    real: &Repo,
    tip: &str,
    have: &[String],
    max_bytes: u64,
) -> Result<BundleFile> {
    // The ref a bundle needs is made in a repository of our own, so the real
    // one is only ever read.
    let quarantine = Quarantine::new(real).await?;
    quarantine
        .repo
        .said(&["update-ref", BUNDLE_REF, tip])
        .await?;
    let scratch = Scratch::new()?;
    let path = scratch.0.join("out.bundle");
    let name = path
        .to_str()
        .ok_or_else(|| BundleError::Git("The temporary directory is not UTF-8".into()))?;
    let excluded: Vec<String> = have.iter().map(|oid| format!("^{oid}")).collect();
    let mut args = vec!["bundle", "create", "--quiet", name, BUNDLE_REF];
    args.extend(excluded.iter().map(String::as_str));
    quarantine.repo.said(&args).await?;
    let size = tokio::fs::metadata(&path).await?.len();
    if size > max_bytes {
        return Err(BundleError::TooLarge {
            size,
            limit: max_bytes,
            whole: true,
        });
    }
    Ok(BundleFile {
        _scratch: scratch,
        path,
        size,
    })
}

/// On the machine that owns the ticket: pack what the other one lacks of
/// `commit`, given the commits it `have`s. Ids it has that are unknown here are
/// ignored.
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn pack_for_peer(
    repo: &Path,
    commit: &str,
    have: &[String],
    max_bytes: u64,
) -> Result<Outbound> {
    let commit = checked_oid(commit)?;
    let repo = Repo::of(repo).await?;
    if !repo.is_commit(commit).await? {
        return Err(BundleError::MissingCommits(vec![commit.to_owned()]));
    }
    let have = common_in(&repo, have).await?;
    let mut args = vec!["rev-list", "--max-count=1", commit, "--not"];
    args.extend(have.iter().map(String::as_str));
    if repo.said(&args).await?.text().is_empty() {
        return Ok(Outbound::NotNeeded);
    }
    Ok(Outbound::Bundle(
        create_bundle(&repo, commit, &have, max_bytes).await?,
    ))
}

/// On the machine that runs the ticket: pack what the work in `worktree` added
/// to `base`.
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn pack_result(worktree: &Path, base: &str, max_bytes: u64) -> Result<Returned> {
    let base = checked_oid(base)?;
    let repo = Repo::of(worktree).await?;
    if !repo.is_commit(base).await? {
        return Err(BundleError::MissingCommits(vec![base.to_owned()]));
    }
    // HEAD is the worktree's own, not the shared directory's.
    let head = valid_rev(worktree, "HEAD").await?;
    let range = format!("{base}..{head}");
    if repo
        .said(&["rev-list", "--max-count=1", &range])
        .await?
        .text()
        .is_empty()
    {
        return Ok(Returned::NoChanges);
    }
    if !repo.is_ancestor(base, &head).await? {
        return Err(BundleError::NotDescendant {
            base: base.to_owned(),
            head,
        });
    }
    let bundle = create_bundle(&repo, &head, &[base.to_owned()], max_bytes).await?;
    Ok(Returned::Bundle { head, bundle })
}

/// What a bundle says about itself, checked.
struct Header {
    format: &'static str,
    prerequisites: Vec<String>,
    tip: String,
}

async fn read_header(path: &Path) -> Result<Header> {
    let file = tokio::fs::File::open(path).await?;
    let mut reader = tokio::io::BufReader::new(file.take(MAX_HEADER_BYTES));
    let mut line = Vec::new();
    let mut version = None;
    let mut format = "sha1";
    let mut prerequisites = Vec::new();
    let mut refs = Vec::new();
    loop {
        line.clear();
        reader.read_until(b'\n', &mut line).await?;
        if line.pop() != Some(b'\n') {
            return Err(BundleError::Corrupt("its header does not end".into()));
        }
        let Some(version) = version else {
            version = Some(match line.as_slice() {
                b"# v2 git bundle" => 2,
                b"# v3 git bundle" => 3,
                _ => return Err(BundleError::Corrupt("it is not a git bundle".into())),
            });
            continue;
        };
        if line.is_empty() {
            break;
        }
        if let Some(prerequisite) = line.strip_prefix(b"-") {
            // The rest of the line is the commit's subject, which is not read.
            let oid = prerequisite
                .split(|b| *b == b' ')
                .next()
                .unwrap_or_default();
            prerequisites.push(checked_oid(&String::from_utf8_lossy(oid))?.to_owned());
            if prerequisites.len() > MAX_PREREQUISITES {
                return Err(BundleError::Invalid(
                    "The code bundle names too many prerequisite commits".into(),
                ));
            }
            continue;
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| BundleError::Invalid("The code bundle header is not UTF-8".into()))?;
        if let Some(capability) = text.strip_prefix('@') {
            format = match (version, capability) {
                (3, "object-format=sha1") => "sha1",
                (3, "object-format=sha256") => "sha256",
                _ => {
                    return Err(BundleError::Invalid(format!(
                        "Unsupported code bundle capability: {capability:?}"
                    )));
                }
            };
            continue;
        }
        let (oid, name) = text.split_once(' ').unwrap_or((text, ""));
        let oid = checked_oid(oid)?.to_owned();
        if name != BUNDLE_REF || !refs.is_empty() {
            let shown: String = name.chars().take(80).collect();
            return Err(BundleError::Invalid(format!(
                "The code bundle must carry only {BUNDLE_REF}, not {shown:?}"
            )));
        }
        refs.push(oid);
    }
    let tip = refs
        .pop()
        .ok_or_else(|| BundleError::Invalid("The code bundle carries no commit".into()))?;
    Ok(Header {
        format,
        prerequisites,
        tip,
    })
}

/// Unpack a received bundle where it can do no harm, and see that it is what
/// it was said to be.
async fn unpack(real: &Repo, bundle: &BundleFile, declared: &str) -> Result<Quarantine> {
    let header = read_header(&bundle.path).await?;
    let format = real.object_format().await?;
    if header.format != format {
        return Err(BundleError::Invalid(format!(
            "The code bundle uses {} object ids; this repository uses {format}",
            header.format
        )));
    }
    if header.tip != declared {
        return Err(BundleError::CommitMismatch {
            declared: declared.to_owned(),
            found: header.tip,
        });
    }
    let found: HashSet<String> = real
        .present(&header.prerequisites)
        .await?
        .into_iter()
        .collect();
    let missing: Vec<String> = header
        .prerequisites
        .iter()
        .filter(|oid| !found.contains(*oid))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(BundleError::MissingCommits(missing));
    }
    let quarantine = Quarantine::new(real).await?;
    // Git wants a bundle's prerequisites reachable from a ref.
    let refs: String = header
        .prerequisites
        .iter()
        .enumerate()
        .map(|(index, oid)| format!("{oid} refs/prerequisite/{index}\n"))
        .collect();
    tokio::fs::write(quarantine.repo.0.join("packed-refs"), refs).await?;
    let name = bundle
        .path
        .to_str()
        .ok_or_else(|| BundleError::Git("The temporary directory is not UTF-8".into()))?;
    let unbundled = quarantine.repo.run(&["bundle", "unbundle", name]).await?;
    if !unbundled.ok {
        // Newer Git checks objects while unbundling too.
        return Err(if unbundled.error().contains("fsck") {
            BundleError::Integrity(unbundled.error())
        } else {
            BundleError::Corrupt(unbundled.error())
        });
    }
    if !quarantine.repo.is_commit(declared).await? {
        return Err(BundleError::Corrupt(format!(
            "it does not hold commit {declared}"
        )));
    }
    quarantine
        .repo
        .said(&["update-ref", BUNDLE_REF, declared])
        .await?;
    Ok(quarantine)
}

/// Bring the unpacked commit into the real repository, every new object going
/// through Git's object check on the way. No ref is made.
async fn admit(real: &Repo, quarantine: &Quarantine) -> Result<()> {
    let from = quarantine
        .repo
        .0
        .to_str()
        .ok_or_else(|| BundleError::Git("The temporary directory is not UTF-8".into()))?;
    let fetched = real
        .run(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            from,
            BUNDLE_REF,
        ])
        .await?;
    if fetched.ok {
        Ok(())
    } else if fetched.error().contains("fsck") {
        Err(BundleError::Integrity(fetched.error()))
    } else {
        Err(BundleError::Git(fetched.error()))
    }
}

/// On the machine that runs the ticket: check `commit` and keep it at
/// `refs/tendly/run/<run>`, which is returned. No branch is touched. `bundle`
/// is none when the sender found it was not needed.
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn import_for_run(
    repo: &Path,
    run: Uuid,
    commit: &str,
    bundle: Option<&BundleFile>,
) -> Result<String> {
    let commit = checked_oid(commit)?;
    let repo = Repo::of(repo).await?;
    if let Some(bundle) = bundle {
        let quarantine = unpack(&repo, bundle, commit).await?;
        check_tree(&quarantine.repo, commit).await?;
        admit(&repo, &quarantine).await?;
    } else {
        if !repo.is_commit(commit).await? {
            return Err(BundleError::MissingCommits(vec![commit.to_owned()]));
        }
        check_tree(&repo, commit).await?;
    }
    let name = format!("refs/tendly/run/{run}");
    repo.create_ref(&name, commit).await?;
    Ok(name)
}

/// On the machine that owns the ticket: check the result `head`, keep it at
/// `refs/tendly/in/<run>` (returned) and fast-forward `branch` to it. When the
/// branch cannot be fast-forwarded it is left alone and the ref stays.
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn import_result(
    repo: &Path,
    run: Uuid,
    base: &str,
    head: &str,
    bundle: &BundleFile,
    branch: &str,
) -> Result<String> {
    let base = checked_oid(base)?;
    let head = checked_oid(head)?;
    // `check-ref-format --branch` would expand `@{-1}`.
    if branch.contains("@{") || valid_branch(repo, branch).await.is_err() {
        return Err(BundleError::Invalid(format!(
            "Invalid branch name: {branch:?}"
        )));
    }
    let real = Repo::of(repo).await?;
    if !real.is_commit(base).await? {
        return Err(BundleError::MissingCommits(vec![base.to_owned()]));
    }
    let tip = format!("refs/heads/{branch}^{{commit}}");
    let tip = real
        .run(&["rev-parse", "--verify", "--quiet", &tip])
        .await?;
    if !tip.ok {
        return Err(BundleError::Invalid(format!(
            "Branch {branch} does not exist"
        )));
    }
    let tip = tip.text();

    let quarantine = unpack(&real, bundle, head).await?;
    if !quarantine.repo.is_ancestor(base, head).await? {
        return Err(BundleError::NotDescendant {
            base: base.to_owned(),
            head: head.to_owned(),
        });
    }
    check_tree(&quarantine.repo, head).await?;
    admit(&real, &quarantine).await?;
    let kept = format!("refs/tendly/in/{run}");
    real.create_ref(&kept, head).await?;

    if tip == head {
        return Ok(kept);
    }
    if !real.is_ancestor(&tip, head).await? {
        return Err(BundleError::NotFastForward {
            branch: branch.to_owned(),
            tip,
            head: head.to_owned(),
            kept,
        });
    }
    let listing = real.said(&["worktree", "list", "--porcelain"]).await?;
    let checkout = parse_worktrees(&listing.text())
        .into_iter()
        .find(|tree| tree.branch.as_deref() == Some(branch));
    let moved = if let Some(checkout) = checkout {
        // Merging there moves the files with the branch, and refuses to write
        // over anything uncommitted, untracked or ignored.
        run_in(
            Path::new(&checkout.path),
            &[
                "merge",
                "--ff-only",
                "--no-squash",
                "--no-autostash",
                "--no-overwrite-ignore",
                "--quiet",
                head,
            ],
        )
        .await?
    } else {
        // Without `+` a fetch only fast-forwards, and it will not move a
        // branch that is checked out or being rebased.
        let update = format!("{kept}:refs/heads/{branch}");
        real.run(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            ".",
            &update,
        ])
        .await?
    };
    if !moved.ok {
        return Err(BundleError::BranchBlocked {
            branch: branch.to_owned(),
            reason: moved.error(),
            kept,
        });
    }
    Ok(kept)
}

/// How a case- and normalization-insensitive file system compares a name.
fn folded(name: &str) -> String {
    let nfd = DecomposingNormalizer::new_nfd();
    let lower: String = nfd
        .normalize(name)
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    nfd.normalize(&lower).into_owned()
}

/// Pairs of files or directories that would be one on such a file system.
fn collisions<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut found = BTreeSet::new();
    for path in paths {
        let mut key = String::new();
        let ends = path.match_indices('/').map(|(at, _)| at);
        for end in ends.chain([path.len()]) {
            let original = &path[..end];
            let name = original.rsplit('/').next().unwrap_or(original);
            if !key.is_empty() {
                key.push('/');
            }
            key.push_str(&folded(name));
            let first = *seen.entry(key.clone()).or_insert(original);
            if first != original {
                // What is below two such directories is not listed again.
                found.insert((first.to_owned(), original.to_owned()));
                break;
            }
        }
    }
    found.into_iter().collect()
}

fn is_lfs_pointer(content: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(content) else {
        return false;
    };
    let mut lines = text.lines();
    let version = lines.next().is_some_and(|line| {
        line == "version https://git-lfs.github.com/spec/v1"
            || line == "version https://hawser.github.com/spec/v1"
    });
    version
        && lines.clone().any(|line| line.starts_with("oid sha256:"))
        && lines.any(|line| line.starts_with("size "))
}

async fn lfs_pointers(repo: &Repo, commit: &str) -> Result<Vec<String>> {
    let grep = repo
        .run(&[
            "grep",
            "--no-color",
            "--full-name",
            "-z",
            "-l",
            "-E",
            "-e",
            r"^version https://(git-lfs|hawser)\.github\.com/spec/v1",
            commit,
        ])
        .await?;
    // Finding nothing is a silent "no".
    if !grep.ok && !grep.stderr.is_empty() {
        return Err(BundleError::Git(grep.error()));
    }
    let mut pointers = Vec::new();
    // Files that only mention the address are not pointers.
    for found in grep.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let object = String::from_utf8_lossy(found).into_owned();
        let size = repo.said(&["cat-file", "-s", &object]).await?.text();
        if size
            .parse::<u64>()
            .is_ok_and(|size| size < LFS_POINTER_LIMIT)
            && is_lfs_pointer(&repo.said(&["cat-file", "blob", &object]).await?.stdout)
        {
            let path = object.split_once(':').map_or(object.as_str(), |(_, p)| p);
            pointers.push(path.to_owned());
        }
    }
    Ok(pointers)
}

/// Refuse a commit whose files cannot be checked out faithfully elsewhere.
async fn check_tree(repo: &Repo, commit: &str) -> Result<()> {
    let listing = repo
        .said(&["ls-tree", "-r", "-z", "--full-tree", commit])
        .await?;
    let mut paths = Vec::new();
    let mut submodules = Vec::new();
    let mut unreadable = Vec::new();
    for entry in listing.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| BundleError::Git("Unexpected output from git ls-tree".into()))?;
        let (about, path) = (&entry[..tab], &entry[tab + 1..]);
        let Ok(path) = std::str::from_utf8(path) else {
            unreadable.push(String::from_utf8_lossy(path).into_owned());
            continue;
        };
        if about.starts_with(b"160000 ") {
            submodules.push(path.to_owned());
        }
        paths.push(path);
    }
    if !unreadable.is_empty() {
        return Err(BundleError::UnreadableNames(unreadable));
    }
    if !submodules.is_empty() {
        return Err(BundleError::Submodules(submodules));
    }
    let collisions = collisions(paths.into_iter());
    if !collisions.is_empty() {
        return Err(BundleError::CaseCollision(collisions));
    }
    let pointers = lfs_pointers(repo, commit).await?;
    if !pointers.is_empty() {
        return Err(BundleError::LfsPointers(pointers));
    }
    Ok(())
}

async fn common_in(repo: &Repo, reported: &[String]) -> Result<Vec<String>> {
    if reported.len() > MAX_REPORTED_COMMITS {
        return Err(BundleError::Invalid(format!(
            "More than {MAX_REPORTED_COMMITS} commits were reported"
        )));
    }
    for oid in reported {
        checked_oid(oid)?;
    }
    repo.present(reported).await
}

/// Those of the commits another machine `reported` that this repository has.
/// Any at all means the two share history, whatever they are called and
/// wherever they are; none means they are not the same repository. The answer
/// also serves as `have` for [`pack_for_peer`].
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn common_commits(repo: &Path, reported: &[String]) -> Result<Vec<String>> {
    common_in(&Repo::of(repo).await?, reported).await
}

/// The commits to report for [`common_commits`]: where the history began,
/// points ever further back from HEAD, and the branch tips. A side that is
/// ahead or behind still names one the other knows.
#[allow(dead_code)] // For the dispatch ticket.
pub(crate) async fn reported_commits(repo: &Path) -> Result<Vec<String>> {
    let shared = Repo::of(repo).await?;
    let mut commits = Vec::new();
    // An unborn HEAD has no history of its own; the branches may.
    if let Ok(head) = valid_rev(repo, "HEAD").await {
        let roots = shared
            .said(&["rev-list", "--max-parents=0", "--max-count=16", &head])
            .await?;
        commits.extend(roots.lines());
        let line = shared
            .said(&["rev-list", "--first-parent", "--max-count=4097", &head])
            .await?
            .lines();
        let back = std::iter::once(0).chain((0..13).map(|power| 1 << power));
        commits.extend(back.filter_map(|index: usize| line.get(index).cloned()));
    }
    let tips = shared
        .said(&[
            "for-each-ref",
            "--count=512",
            "--sort=-committerdate",
            "--format=%(objectname)",
            "refs/heads",
            "refs/remotes",
        ])
        .await?;
    commits.extend(tips.lines());
    let mut seen = HashSet::new();
    commits.retain(|oid| seen.insert(oid.clone()));
    commits.truncate(MAX_REPORTED_COMMITS);
    Ok(commits)
}

// Running a ticket on another machine is not supported on Windows.
#[cfg(all(test, unix))]
mod tests;
