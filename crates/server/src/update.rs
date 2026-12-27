//! Updating Tendly in place: `tendly update`, and the same from the settings
//! page.
//!
//! A release is fetched from the npm registry (packages.rs) without npm, and
//! its files replace this install's own, whether npm made the install or it is
//! a single downloaded executable. A source build is told where releases are
//! instead: what built it is what updates it.
//!
//! Installing and restarting are separate steps on purpose. A restart stops
//! every running session but the terminals in their own hosts, which the new
//! server attaches to again (`reconcile_after_restart_keeping` marks the rest
//! stopped), so the new version waits on disk until someone chooses when to
//! pay that.
use crate::{ApiError, AppState, Result, daemon, db};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::IsTerminal,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tendly_domain::{AgentRole, SessionStatus};
use tokio::process::Command;

use crate::packages::{self, Progress, Registry, Staging};

pub const PACKAGE: &str = "@wnzzer/tendly";
pub const RELEASES_REPO: &str = "wnzzer/tendly";
const GITHUB_API_BASE: &str = "https://api.github.com";
/// How long a registry answer stands. Opening settings repeatedly should not
/// cost a registry round trip each time; a deliberate check skips this.
const CHECK_TTL: Duration = Duration::from_secs(10 * 60);
/// The official registry is a second opinion, not the check itself: when it
/// cannot be reached the check goes on as if it had not been asked.
const OFFICIAL_TIMEOUT: Duration = Duration::from_secs(10);
const GITHUB_TIMEOUT: Duration = Duration::from_secs(10);
/// How long release notes stand after GitHub could not be reached: short, so
/// a passing failure does not hide the notes for a whole `CHECK_TTL`.
const NOTES_BACKOFF: Duration = Duration::from_secs(60);
const MAX_RELEASE_NOTES: usize = 10;
const MAX_CHANGELOG_BYTES: usize = 512 * 1024;
/// What a supervised gateway exits with after an update restart: EX_TEMPFAIL,
/// so a unit with `Restart=on-failure` brings it back as `Restart=always` does.
pub const RESTART_EXIT_CODE: i32 = 75;

/// This executable's path, taken before anything can replace it.
///
/// npm swaps the package directory during an update, and afterwards Linux
/// reports the running executable as `… (deleted)`. The path that matters for
/// a restart is where the new binary now is, which is where this one started.
static EXECUTABLE: OnceLock<Option<PathBuf>> = OnceLock::new();
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);
/// The version an update put on disk, until a restart runs it.
static INSTALLED: Mutex<Option<String>> = Mutex::new(None);
static LATEST: Mutex<Option<(Instant, Latest)>> = Mutex::new(None);
static RELEASE_NOTES: Mutex<ReleaseNotesCache> = Mutex::new(ReleaseNotesCache { entry: None });
/// One install at a time: two over the same files would mix their versions.
static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn remember_executable() {
    EXECUTABLE.get_or_init(|| {
        env::current_exe()
            .ok()
            .and_then(|path| path.canonicalize().ok())
    });
}

pub(crate) fn executable() -> Option<&'static Path> {
    remember_executable();
    EXECUTABLE.get().and_then(|path| path.as_deref())
}

pub fn restart_requested() -> bool {
    RESTART_REQUESTED.load(Ordering::SeqCst)
}

/// Where SIGTERM is not to be had (Windows), a restart for an update asks the
/// server to shut down through this, along the same graceful path.
static SHUTDOWN: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[cfg_attr(unix, allow(dead_code))]
pub async fn shutdown_requested() {
    SHUTDOWN.notified().await;
}

/// What this copy of Tendly is, which decides what an update replaces.
#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    Npm(NpmInstall),
    /// A released executable on its own.
    File(PathBuf),
}
impl Install {
    pub fn this() -> Option<Self> {
        Self::at(executable()?, cfg!(debug_assertions))
    }
    fn at(program: &Path, debug: bool) -> Option<Self> {
        if let Some(npm) = npm_install(program) {
            return Some(Self::Npm(npm));
        }
        // Built here: replacing it would only undo the build.
        let built = debug
            || program
                .components()
                .any(|part| part.as_os_str() == "target");
        (!built).then(|| Self::File(program.to_path_buf()))
    }
    fn method(&self) -> &'static str {
        match self {
            Self::Npm(_) => "npm",
            Self::File(_) => "file",
        }
    }
    /// The directories whose entries an update replaces.
    #[cfg(unix)]
    fn directories(&self) -> Vec<PathBuf> {
        match self {
            Self::File(program) => program
                .parent()
                .map(Path::to_path_buf)
                .into_iter()
                .collect(),
            Self::Npm(install) => {
                let scope = install.node_modules.join("@wnzzer");
                let mut all = vec![scope.join("tendly"), scope.join("tendly/bin"), scope];
                if let Some(bin) = executable().and_then(Path::parent) {
                    all.extend(bin.parent().map(Path::to_path_buf));
                    all.push(bin.to_path_buf());
                }
                all
            }
        }
    }
}

/// Where npm keeps this install, if npm made it.
#[derive(Debug, Clone, PartialEq)]
pub struct NpmInstall {
    /// The global `node_modules` directory the package sits in.
    pub node_modules: PathBuf,
    /// What `npm --prefix` must be for an install to land in `node_modules`.
    pub prefix: PathBuf,
}

/// Recognise an npm global install from the binary's own path.
///
/// The platform binary lives at
/// `…/node_modules/@wnzzer/tendly[/node_modules]/@wnzzer/tendly-<platform>/bin/`,
/// so the outermost `node_modules` is the global one. Its prefix is two levels
/// up on Unix (`<prefix>/lib/node_modules`) and one on Windows
/// (`<prefix>\node_modules`). Passing that prefix explicitly is what makes the
/// update replace this install rather than add one wherever the user's npm
/// happens to point now.
pub fn npm_install(executable: &Path) -> Option<NpmInstall> {
    let mut node_modules = PathBuf::new();
    let mut found = false;
    for component in executable.components() {
        node_modules.push(component);
        if component.as_os_str() == "node_modules" {
            found = true;
            break;
        }
    }
    if !found || !node_modules.join("@wnzzer").join("tendly").is_dir() {
        return None;
    }
    let parent = node_modules.parent()?;
    let prefix = if !cfg!(windows) && parent.file_name().is_some_and(|name| name == "lib") {
        parent.parent()?
    } else {
        parent
    };
    Some(NpmInstall {
        prefix: prefix.to_path_buf(),
        node_modules,
    })
}

/// Whether this user can replace the install, decided before downloading.
/// A global install made with `sudo` is the common case where it cannot.
fn writable(install: &Install) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        install
            .directories()
            .iter()
            .filter(|path| path.exists())
            .all(|path| {
                let Ok(raw) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
                    return false;
                };
                // SAFETY: a NUL-terminated path that lives for the call.
                unsafe { libc::access(raw.as_ptr(), libc::W_OK) == 0 }
            })
    }
    #[cfg(not(unix))]
    {
        let _ = install;
        true
    }
}

/// The command a person would run for this install, shown where the button
/// cannot do it for them.
fn manual_command(install: Option<&Install>, writable: bool) -> String {
    let sudo = if !writable && cfg!(unix) { "sudo " } else { "" };
    match install {
        Some(Install::Npm(_)) => format!("{sudo}npm install -g {PACKAGE}@latest"),
        Some(Install::File(program)) => format!("{sudo}\"{}\" update", program.display()),
        None => "https://github.com/wnzzer/tendly/releases/latest".into(),
    }
}

/// The same install, by hand, from the official registry: for a release the
/// configured registry does not have yet.
fn official_command(install: &Install, version: &str, writable: bool) -> String {
    let sudo = if !writable && cfg!(unix) { "sudo " } else { "" };
    match install {
        Install::Npm(_) => format!(
            "{sudo}npm install -g {PACKAGE}@{version} --registry {}",
            packages::OFFICIAL
        ),
        Install::File(program) => format!("{sudo}\"{}\" update --official", program.display()),
    }
}

/// `major.minor.patch` as numbers. A pre-release suffix is ignored, so a
/// pre-release never counts as newer than its release.
fn version_key(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

pub fn newer(candidate: &str, than: &str) -> bool {
    matches!((version_key(candidate), version_key(than)), (Some(a), Some(b)) if a > b)
}

/// Normalize a release tag (`v0.1.153` / `0.1.153`) to `major.minor.patch`.
/// Prerelease tags and malformed versions are ignored.
fn release_version(tag: &str) -> Option<String> {
    let trimmed = tag.trim();
    let clean = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if clean.contains(['-', '+']) {
        return None;
    }
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseNote {
    pub version: String,
    pub body: String,
}

#[derive(Debug, Clone)]
struct CachedReleaseNotes {
    at: Instant,
    current: String,
    target: String,
    notes: Vec<ReleaseNote>,
    /// Shortens the cache's TTL for this entry (GitHub was unreachable).
    ttl_cap: Option<Duration>,
}

/// What a release-notes fetch found: the notes, and whether GitHub answered
/// at all (a failed request is not the same as an answer with nothing in it).
#[derive(Debug, Default, PartialEq)]
struct FetchedNotes {
    notes: Vec<ReleaseNote>,
    reached: bool,
}

#[derive(Default)]
struct ReleaseNotesCache {
    entry: Option<CachedReleaseNotes>,
}

impl ReleaseNotesCache {
    fn get_at(
        &self,
        current: &str,
        target: &str,
        ttl: Duration,
        now: Instant,
    ) -> Option<Vec<ReleaseNote>> {
        let entry = self.entry.as_ref()?;
        let ttl = entry.ttl_cap.map_or(ttl, |cap| cap.min(ttl));
        if entry.current == current
            && entry.target == target
            && now.saturating_duration_since(entry.at) < ttl
        {
            Some(entry.notes.clone())
        } else {
            None
        }
    }

    fn set_at(
        &mut self,
        current: &str,
        target: &str,
        notes: Vec<ReleaseNote>,
        ttl_cap: Option<Duration>,
        now: Instant,
    ) {
        self.entry = Some(CachedReleaseNotes {
            at: now,
            current: current.to_owned(),
            target: target.to_owned(),
            notes,
            ttl_cap,
        });
    }
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

fn normalize_note_body(body: &str) -> String {
    body.replace("\r\n", "\n").trim().to_owned()
}

fn finish_notes(mut notes: Vec<ReleaseNote>) -> Vec<ReleaseNote> {
    notes.sort_by_key(|note| std::cmp::Reverse(version_key(&note.version)));
    notes.dedup_by(|a, b| a.version == b.version);
    notes.truncate(MAX_RELEASE_NOTES);
    notes
}

fn extract_github_release_notes(
    releases: Vec<GitHubRelease>,
    current: &str,
    target: &str,
) -> (Vec<ReleaseNote>, bool) {
    let mut notes = Vec::new();
    let mut saw_target = false;
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(version) = release_version(&release.tag_name) else {
            continue;
        };
        if !newer(&version, current) || newer(&version, target) {
            continue;
        }
        if version == target {
            saw_target = true;
        }
        let body = release
            .body
            .as_deref()
            .map(normalize_note_body)
            .unwrap_or_default();
        if !body.is_empty() {
            notes.push(ReleaseNote { version, body });
        }
    }
    (finish_notes(notes), saw_target)
}

fn parse_changelog_heading_version(line: &str) -> Option<(usize, String)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=3).contains(&hashes) {
        return None;
    }
    let rest = line.get(hashes..)?.trim();
    if !line[hashes..].starts_with([' ', '\t']) || rest.is_empty() {
        return None;
    }
    for token in rest.split_whitespace() {
        let trimmed = token.trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | ':' | ','));
        if let Some(version) = release_version(trimmed) {
            return Some((hashes, version));
        }
    }
    None
}

fn parse_changelog(content: &str, current: &str, target: &str) -> Vec<ReleaseNote> {
    let mut notes = Vec::new();
    let mut active: Option<(usize, String, Vec<&str>)> = None;
    let flush = |active: Option<(usize, String, Vec<&str>)>, notes: &mut Vec<ReleaseNote>| {
        if let Some((_, version, lines)) = active
            && newer(&version, current)
            && !newer(&version, target)
        {
            let body = normalize_note_body(&lines.join("\n"));
            if !body.is_empty() {
                notes.push(ReleaseNote { version, body });
            }
        }
    };
    for line in content.lines() {
        if let Some((level, version)) = parse_changelog_heading_version(line) {
            flush(active.take(), &mut notes);
            active = Some((level, version, Vec::new()));
            continue;
        }
        if let Some((level, _, ref mut lines)) = active {
            let heading_level = line.bytes().take_while(|&b| b == b'#').count();
            if (1..=level).contains(&heading_level)
                && line[heading_level..].starts_with([' ', '\t'])
            {
                flush(active.take(), &mut notes);
            } else {
                lines.push(line);
            }
        }
    }
    flush(active.take(), &mut notes);
    finish_notes(notes)
}

fn read_local_changelog() -> Option<String> {
    let mut candidates = vec![PathBuf::from("CHANGELOG.md"), PathBuf::from("CHANGELOG")];
    if let Some(program) = executable() {
        if let Some(dir) = program.parent() {
            candidates.push(dir.join("CHANGELOG.md"));
        }
        if let Some(install) = npm_install(program) {
            candidates.push(
                install
                    .node_modules
                    .join("@wnzzer")
                    .join("tendly")
                    .join("CHANGELOG.md"),
            );
        }
    }
    for path in candidates {
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_CHANGELOG_BYTES as u64 {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            return Some(content);
        }
    }
    None
}

async fn github_get_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
) -> Option<T> {
    let response = client
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            concat!("tendly/", env!("CARGO_PKG_VERSION")),
        )
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<T>().await.ok()
}

async fn fetch_release_notes_with(
    client: &reqwest::Client,
    api_base: &str,
    current: &str,
    target: &str,
    changelog: Option<&str>,
) -> FetchedNotes {
    let base = api_base.trim_end_matches('/');
    let mut reached = false;
    let from_changelog = |reached: bool| FetchedNotes {
        notes: changelog
            .map(|content| parse_changelog(content, current, target))
            .unwrap_or_default(),
        reached,
    };
    let list_url = format!("{base}/repos/{RELEASES_REPO}/releases?per_page=30");
    if let Some(releases) = github_get_json::<Vec<GitHubRelease>>(client, &list_url).await {
        let (notes, saw_target) = extract_github_release_notes(releases, current, target);
        // A list without the target says nothing about it (a page of 30 may
        // not reach it): only the target's own release settles the answer.
        if !notes.is_empty() {
            return FetchedNotes {
                notes,
                reached: true,
            };
        }
        if saw_target {
            return from_changelog(true);
        }
    }

    let tag_url = format!("{base}/repos/{RELEASES_REPO}/releases/tags/v{target}");
    if let Some(release) = github_get_json::<GitHubRelease>(client, &tag_url).await {
        reached = true;
        if !release.draft && !release.prerelease {
            let body = release
                .body
                .as_deref()
                .map(normalize_note_body)
                .unwrap_or_default();
            if !body.is_empty() {
                return FetchedNotes {
                    notes: vec![ReleaseNote {
                        version: release_version(&release.tag_name)
                            .unwrap_or_else(|| target.to_owned()),
                        body,
                    }],
                    reached,
                };
            }
        }
    }

    from_changelog(reached)
}

async fn release_notes_cached<F, Fut>(
    cache: &Mutex<ReleaseNotesCache>,
    current: &str,
    target: &str,
    force: bool,
    ttl: Duration,
    fetch: F,
) -> Vec<ReleaseNote>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = FetchedNotes>,
{
    if !newer(target, current) {
        return Vec::new();
    }
    if !force
        && let Some(cached) =
            cache
                .lock()
                .expect("release notes cache")
                .get_at(current, target, ttl, Instant::now())
    {
        return cached;
    }
    let fetched = fetch().await;
    // GitHub not answering is not "no notes": retry soon instead of hiding
    // the notes for the whole TTL.
    let ttl_cap = (!fetched.reached).then_some(NOTES_BACKOFF);
    cache.lock().expect("release notes cache").set_at(
        current,
        target,
        fetched.notes.clone(),
        ttl_cap,
        Instant::now(),
    );
    fetched.notes
}

async fn release_notes(current: &str, target: &str, force: bool) -> Vec<ReleaseNote> {
    release_notes_cached(
        &RELEASE_NOTES,
        current,
        target,
        force,
        CHECK_TTL,
        || async {
            let changelog = tokio::task::spawn_blocking(read_local_changelog)
                .await
                .ok()
                .flatten();
            let Ok(client) = reqwest::Client::builder().timeout(GITHUB_TIMEOUT).build() else {
                return FetchedNotes {
                    notes: changelog
                        .map(|content| parse_changelog(&content, current, target))
                        .unwrap_or_default(),
                    reached: false,
                };
            };
            fetch_release_notes_with(
                &client,
                GITHUB_API_BASE,
                current,
                target,
                changelog.as_deref(),
            )
            .await
        },
    )
    .await
}

/// The package holding this machine's binary, `@wnzzer/tendly-<platform>`:
/// the one this executable sits in, or else the one published for it.
fn platform_package(executable: &Path) -> Option<String> {
    let mut parts = executable
        .components()
        .map(|part| part.as_os_str().to_string_lossy());
    while let Some(part) = parts.next() {
        if part == "@wnzzer"
            && let Some(name) = parts.clone().next()
            && name.starts_with("tendly-")
        {
            return Some(format!("@wnzzer/{name}"));
        }
    }
    packages::platform().map(|(system, machine)| format!("{PACKAGE}-{system}-{machine}"))
}

/// What the registry lookups found.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    /// The newest version the registry in use can fully give: its main
    /// package and the binary for this machine are both visible.
    pub version: String,
    /// A newer release the official registry has, binary included, that the
    /// configured registry does not show yet.
    pub mirror_behind: Option<String>,
}

/// Whether `registry` has `package@version` yet.
///
/// For a few minutes after a release a registry can have the new main package
/// and not yet the binary's, which is then not a release to offer.
async fn published(registry: &Registry, package: &str, version: &str) -> bool {
    matches!(registry.find(package, version).await, Ok(Some(_)))
}

/// A newer release the official registry has and the configured one does not.
///
/// `official` is the official registry's newest version, if it answered, and
/// `has_binary` whether it also has this machine's binary at that version.
/// Offering a version without the binary would install a Tendly that cannot
/// start, so it counts as not there yet.
fn behind_official(effective: &str, official: Option<&str>, has_binary: bool) -> Option<String> {
    official
        .filter(|official| newer(official, effective) && has_binary)
        .map(str::to_owned)
}

/// Ask the official registry whether a newer release exists than `effective`.
/// Silent about every way that can go wrong: this is an extra hint.
async fn official_ahead(effective: &str, platform: Option<&str>) -> Option<String> {
    let registry = Registry::official().ok()?;
    let official = registry.find(PACKAGE, "latest").await.ok()??.version;
    let has_binary = match platform {
        Some(package) if newer(&official, effective) => {
            published(&registry, package, &official).await
        }
        Some(_) => false,
        None => true,
    };
    behind_official(effective, Some(&official), has_binary)
}

/// The newest published version, as the registry in use has it.
///
/// A version whose binary for this machine is not there yet is not offered:
/// it is still arriving.
///
/// When that registry is not the official one, the official one is asked too,
/// so a release the mirror has not caught up with is reported as
/// `mirror_behind` instead of looking like no release at all.
pub async fn latest(force: bool) -> std::result::Result<Latest, String> {
    if !force
        && let Some((at, found)) = LATEST.lock().expect("update cache").as_ref()
        && at.elapsed() < CHECK_TTL
    {
        return Ok(found.clone());
    }
    let registry = Registry::configured()?;
    let version = registry
        .find(PACKAGE, "latest")
        .await?
        .ok_or_else(|| format!("{} does not have {PACKAGE}", registry.url))?
        .version;
    if version_key(&version).is_none() {
        return Err(format!(
            "{} gave an unreadable version: {version:?}",
            registry.url
        ));
    }
    let platform = executable().and_then(platform_package);
    let ready = match &platform {
        Some(package) => published(&registry, package, &version).await,
        None => true,
    };
    let effective = if ready {
        version
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    };
    let found = Latest {
        // Nothing could be ahead of the official registry itself.
        mirror_behind: if registry.is_official() {
            None
        } else {
            tokio::time::timeout(
                OFFICIAL_TIMEOUT,
                official_ahead(&effective, platform.as_deref()),
            )
            .await
            .unwrap_or_default()
        },
        version: effective,
    };
    // A version still arriving is not cached, so it is offered as soon as it does.
    if ready {
        *LATEST.lock().expect("update cache") = Some((Instant::now(), found.clone()));
    }
    Ok(found)
}

/// Put `version` in place of this install and return the version now on disk.
///
/// Everything is downloaded, checked and tried before the first file is
/// replaced, so whatever goes wrong until then leaves the install as it was.
pub async fn install(
    install: &Install,
    program: &Path,
    version: &str,
    registry: &Registry,
    progress: &Progress,
) -> std::result::Result<String, String> {
    let _only = INSTALLING
        .try_lock()
        .map_err(|_| "An update is already being installed".to_owned())?;
    let package = platform_package(program).ok_or("No Tendly is published for this machine")?;
    let find = async |package: &str| {
        registry.find(package, version).await?.ok_or_else(|| {
            format!(
                "{version} is still being published: {} does not have {package}@{version} yet. Try again in a few minutes.",
                registry.url
            )
        })
    };
    let beside = match install {
        Install::Npm(npm) => npm.node_modules.join("@wnzzer"),
        Install::File(program) => program.parent().ok_or("Tendly has no directory")?.into(),
    };
    let staging = Staging::beside(&beside)?;
    let stage = async |package: &str, name: &str| {
        let found = find(package).await?;
        let (archive, tree) = (staging.0.join(format!("{name}.tgz")), staging.0.join(name));
        registry.fetch(&found.download, &archive, progress).await?;
        packages::unpack(&archive, &tree).await?;
        Ok::<_, String>(tree)
    };
    let mut replacements = Vec::new();
    if let Install::Npm(npm) = install {
        let tree = stage(PACKAGE, "main").await?;
        replacements.extend(files(&tree, &npm.node_modules.join(PACKAGE)));
    }
    let tree = stage(&package, "platform").await?;
    progress.installing();
    let binary = tree.join("bin").join(if cfg!(windows) {
        "tendly-server.exe"
    } else {
        "tendly-server"
    });
    // Trust the binary, not the package's name for it.
    let answer = async {
        let mut command = Command::new(&binary);
        command
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        // A concurrent fork during unpack can keep the binary open for writing
        // until that child execs. Allow a short, bounded wait for ETXTBSY.
        for delay in [5, 10, 20, 40] {
            match command.output().await {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                result => return result,
            }
        }
        command.output().await
    };
    let answer = tokio::time::timeout(Duration::from_secs(30), answer)
        .await
        .map_err(|_| "The new binary did not answer".to_owned())?
        .map_err(|error| format!("The new binary does not run here: {error}"))?;
    let answered = String::from_utf8_lossy(&answer.stdout);
    let answered = answered.trim().trim_start_matches("tendly ");
    if answered != version {
        return Err(format!(
            "The new binary reports {answered:?} rather than {version}; nothing was changed"
        ));
    }
    match install {
        Install::File(program) => replacements.push((binary, program.clone())),
        Install::Npm(_) => {
            let root = program
                .parent()
                .and_then(Path::parent)
                .ok_or("Tendly's package has no directory")?;
            replacements.extend(files(&tree, root));
        }
    }
    tokio::task::spawn_blocking(move || replace(&replacements))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("The new version could not be put in place: {error}"))?;
    *INSTALLED.lock().expect("update state") = Some(version.to_owned());
    Ok(version.to_owned())
}

/// Every file below `from`, and where it goes below `to`.
fn files(from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if source.is_dir() {
            found.extend(files(&source, &target));
        } else {
            found.push((source, target));
        }
    }
    found
}

/// What a replaced file is called until it can be deleted. Windows cannot
/// delete the executable that is running, only rename it, so one stays until
/// the next update.
const REPLACED: &str = ".tendly-replaced-";

/// Move each file over its target, or, if one cannot be, put all back.
fn replace(replacements: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    let result = replacements.iter().try_for_each(|(source, target)| {
        let kept = replace_one(source, target)?;
        done.push((target, kept));
        Ok(())
    });
    for (target, kept) in done.into_iter().rev() {
        match (&result, kept) {
            (Ok(()), Some(kept)) => drop(std::fs::remove_file(kept)),
            (Err(_), Some(kept)) => {
                #[cfg(windows)]
                let _ = std::fs::remove_file(target);
                let _ = std::fs::rename(kept, target);
            }
            (Err(_), None) => drop(std::fs::remove_file(target)),
            (Ok(()), None) => {}
        }
    }
    result
}

/// Move `source` over `target`, and return where the file it replaced is kept.
fn replace_one(source: &Path, target: &Path) -> std::io::Result<Option<PathBuf>> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let directory = target.parent().ok_or_else(invalid)?;
    let name = target.file_name().ok_or_else(invalid)?.to_string_lossy();
    std::fs::create_dir_all(directory)?;
    for entry in std::fs::read_dir(directory)?.flatten() {
        let left = entry
            .file_name()
            .to_string_lossy()
            .starts_with(&format!("{name}{REPLACED}"));
        if left {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if !target.exists() {
        std::fs::rename(source, target)?;
        return Ok(None);
    }
    // npm makes a package's command runnable when it installs it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| Ok::<_, std::io::Error>(path.metadata()?.permissions().mode());
        let runnable = mode(source)? | (mode(target)? & 0o111);
        std::fs::set_permissions(source, std::fs::Permissions::from_mode(runnable))?;
    }
    let kept = directory.join(format!("{name}{REPLACED}{}", uuid::Uuid::new_v4()));
    // With a second name for the old file, the target is never missing.
    if cfg!(windows) || std::fs::hard_link(target, &kept).is_err() {
        std::fs::rename(target, &kept)?;
    }
    if let Err(error) = std::fs::rename(source, target) {
        let _ = std::fs::rename(&kept, target);
        return Err(error);
    }
    Ok(Some(kept))
}

/// How this gateway can be brought back after an update.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RestartMode {
    /// Started by `tendly` / `tendly start`: a detached helper runs
    /// `tendly restart` with the new binary.
    Daemon,
    /// A service manager runs `serve` and restarts it when it exits.
    Supervisor,
    /// Nothing would start it again; a person has to.
    Manual,
}

fn restart_mode(state_dir: &Path) -> RestartMode {
    if daemon::running(state_dir) == Some(std::process::id() as i32) {
        // A Windows watchdog starts the gateway again once it has gone, which
        // is the supervisor's part: a helper's `tendly restart` would kill
        // the tree it is itself a child of and leave the gateway held off.
        if cfg!(windows) && crate::watchdog::running(state_dir).is_some() {
            return RestartMode::Supervisor;
        }
        RestartMode::Daemon
    } else if supervised() {
        RestartMode::Supervisor
    } else {
        RestartMode::Manual
    }
}

/// Started by systemd as a service, directly or through the npm shim.
///
/// `INVOCATION_ID` alone is not enough: a terminal emulator that runs as a
/// user service passes it to every shell, and a `serve` typed into one of those
/// would exit on a restart with nothing to bring it back. The parent has to be
/// systemd itself.
fn supervised() -> bool {
    #[cfg(target_os = "linux")]
    {
        if env::var_os("INVOCATION_ID").is_none() {
            return false;
        }
        let parent = |pid: u32| -> Option<(u32, String)> {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // The command name is parenthesised and may itself contain spaces.
            let after = &stat[stat.rfind(')')? + 2..];
            let ppid: u32 = after.split_whitespace().nth(1)?.parse().ok()?;
            let name = std::fs::read_to_string(format!("/proc/{ppid}/comm")).ok()?;
            Some((ppid, name.trim().to_owned()))
        };
        let Some((ppid, name)) = parent(std::process::id()) else {
            return false;
        };
        if name == "systemd" || ppid == 1 {
            return true;
        }
        name == "node" && parent(ppid).is_some_and(|(pid, name)| name == "systemd" || pid == 1)
    }
    // launchd is pid 1, and the agent `tendly service install` writes keeps a
    // failed exit alive; a `serve` in a terminal has a shell for a parent.
    #[cfg(target_os = "macos")]
    {
        std::os::unix::process::parent_id() == 1
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        false
    }
}

#[derive(Debug, Serialize)]
pub struct UpdateStatus {
    current: &'static str,
    /// `None` when the check failed or was not possible; `check_error` says why.
    latest: Option<String>,
    available: bool,
    /// Installed by an update and waiting for a restart.
    installed: Option<String>,
    /// `npm` or `file` when this server can update itself; `manual` otherwise.
    method: &'static str,
    /// Whether this user may replace the install.
    writable: bool,
    /// What to run by hand when the button cannot.
    command: String,
    restart: RestartMode,
    /// Sessions a restart would stop.
    running_sessions: usize,
    /// How many of those are ticket workers, whose work a restart cuts off.
    running_workers: usize,
    check_error: Option<String>,
    /// A newer release the official npm registry has and the configured one
    /// does not show yet (a lagging mirror). Not `available`: the button
    /// installs it from the official registry only when asked to.
    mirror_behind: Option<String>,
    /// The by-hand install of `mirror_behind` from the official registry.
    official_command: Option<String>,
    /// Where packages come from.
    registry: String,
    /// The registry chosen in the page, if one was.
    registry_choice: Option<String>,
    /// The server's environment names the registry, so the page cannot.
    registry_fixed: bool,
    /// Release notes from `current` (exclusive) up to the target release,
    /// newest first. Empty when unavailable or up to date.
    release_notes: Vec<ReleaseNote>,
}

async fn status(state: &AppState, force: bool) -> Result<UpdateStatus> {
    let current = env!("CARGO_PKG_VERSION");
    let install = Install::this();
    let writable = install.as_ref().is_some_and(writable);
    let (latest, mirror_behind, check_error) = match &install {
        Some(_) => match latest(force).await {
            Ok(found) => (Some(found.version), found.mirror_behind, None),
            Err(error) => (None, None, Some(error)),
        },
        None => (None, None, None),
    };
    let installed = INSTALLED.lock().expect("update state").clone();
    let available = latest
        .as_deref()
        .is_some_and(|latest| newer(latest, installed.as_deref().unwrap_or(current)));
    let notes_target = installed
        .as_deref()
        .filter(|version| newer(version, current))
        .or_else(|| latest.as_deref().filter(|version| newer(version, current)))
        .or_else(|| {
            mirror_behind
                .as_deref()
                .filter(|version| newer(version, current))
        });
    let release_notes = match notes_target {
        Some(target) => release_notes(current, target, force).await,
        None => Vec::new(),
    };
    let (sessions, workers) = db(state, |store| {
        Ok((
            store.list_sessions(None)?,
            store.sessions_with_role(AgentRole::Worker, false)?,
        ))
    })
    .await?;
    let running: Vec<_> = sessions
        .iter()
        .filter(|session| {
            matches!(
                session.status,
                SessionStatus::Running | SessionStatus::Starting | SessionStatus::Waiting
            )
        })
        .map(|session| session.id)
        .collect();
    let running_sessions = running.len();
    let running_workers = running.iter().filter(|id| workers.contains(id)).count();
    Ok(UpdateStatus {
        current,
        available,
        latest,
        installed,
        method: install.as_ref().map_or("manual", Install::method),
        writable,
        command: manual_command(install.as_ref(), writable),
        restart: restart_mode(&state.state_dir),
        running_sessions,
        running_workers,
        check_error,
        official_command: mirror_behind
            .as_deref()
            .zip(install.as_ref())
            .map(|(version, install)| official_command(install, version, writable)),
        mirror_behind,
        registry: Registry::configured().map_or_else(|_| packages::OFFICIAL.into(), |r| r.url),
        registry_choice: packages::chosen(),
        registry_fixed: packages::fixed(),
        release_notes,
    })
}

#[derive(Deserialize, Default)]
struct CheckQuery {
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize, Default)]
struct ApplyQuery {
    /// Install the release the configured registry lacks, from the official one.
    #[serde(default)]
    official: bool,
}

async fn read(
    State(state): State<AppState>,
    Query(query): Query<CheckQuery>,
) -> Result<Json<UpdateStatus>> {
    Ok(Json(status(&state, query.refresh).await?))
}

async fn apply(
    State(state): State<AppState>,
    Query(query): Query<ApplyQuery>,
) -> Result<Json<UpdateStatus>> {
    let install = Install::this().ok_or_else(|| {
        ApiError::conflict("This Tendly was built from source; update it the way it was built")
    })?;
    if !writable(&install) {
        return Err(ApiError::conflict(format!(
            "This install is not writable by this user. Run `{}` on the server instead",
            manual_command(Some(&install), false)
        )));
    }
    let found = latest(true).await.map_err(ApiError::conflict)?;
    let (version, registry) = if query.official {
        let version = found.mirror_behind.ok_or_else(|| {
            ApiError::conflict(
                "The official npm registry has no newer Tendly with a binary for this machine",
            )
        })?;
        (version, Registry::official())
    } else {
        (found.version, Registry::configured())
    };
    let registry = registry.map_err(ApiError::internal)?;
    if !newer(&version, env!("CARGO_PKG_VERSION")) {
        return Err(ApiError::conflict(format!(
            "Already up to date ({version})"
        )));
    }
    let installed = INSTALLED.lock().expect("update state").clone();
    if installed
        .as_deref()
        .is_some_and(|installed| !newer(&version, installed))
    {
        return Err(ApiError::conflict(format!(
            "{version} is already installed; restart Tendly to use it"
        )));
    }
    tracing::info!(%version, method = install.method(), registry = registry.url, "installing update");
    install_or_report(&install, &version, &registry).await?;
    Ok(Json(status(&state, false).await?))
}

async fn install_or_report(this: &Install, version: &str, registry: &Registry) -> Result<String> {
    let program =
        executable().ok_or_else(|| ApiError::internal("cannot locate the Tendly executable"))?;
    let progress = Progress::new("tendly", false);
    install(this, program, version, registry, &progress)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "update failed");
            ApiError {
                status: axum::http::StatusCode::BAD_GATEWAY,
                message: error,
            }
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryChoice {
    /// `null` goes back to the registry the server's npm is configured with.
    url: Option<String>,
}
async fn choose_registry(
    State(state): State<AppState>,
    Json(input): Json<RegistryChoice>,
) -> Result<Json<UpdateStatus>> {
    packages::choose(input.url.as_deref()).map_err(ApiError::bad)?;
    // What another registry answered says nothing about this one.
    *LATEST.lock().expect("update cache") = None;
    Ok(Json(status(&state, false).await?))
}

#[derive(Serialize)]
struct Restarting {
    restart: RestartMode,
}

/// Answer first, then go: the page needs the reply to know the gap in service
/// that follows is the restart it asked for and not a crash.
async fn restart(State(state): State<AppState>) -> Result<Json<Restarting>> {
    let mode = restart_mode(&state.state_dir);
    if mode == RestartMode::Manual {
        return Err(ApiError::conflict(
            "Nothing would start Tendly again after it stops here; restart it where it was started",
        ));
    }
    let program = executable()
        .ok_or_else(|| ApiError::internal("cannot locate the Tendly executable"))?
        .to_path_buf();
    let address: SocketAddr = env::var("TENDLY_ADDR")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| ([127, 0, 0, 1], 28789).into());
    let state_dir = state.state_dir.clone();
    tracing::info!(?mode, "restarting for update");
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        match mode {
            RestartMode::Daemon => {
                if let Err(error) = daemon::relaunch(&state_dir, &program, address) {
                    tracing::error!(%error, "could not start the restart helper");
                }
            }
            RestartMode::Supervisor => {
                RESTART_REQUESTED.store(true, Ordering::SeqCst);
                // The same graceful path a service manager's stop takes, so
                // agents and the database close before the process exits.
                #[cfg(unix)]
                unsafe {
                    libc::kill(libc::getpid(), libc::SIGTERM);
                }
                #[cfg(not(unix))]
                SHUTDOWN.notify_one();
            }
            RestartMode::Manual => {}
        }
    });
    Ok(Json(Restarting { restart: mode }))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/update", get(read).post(apply))
        .route("/api/update/restart", post(restart))
        .route("/api/update/registry", put(choose_registry))
}

/// `tendly update [--check]`.
///
/// Installs but does not restart, like the page: a running gateway keeps its
/// sessions until someone restarts it, and this says how.
///
/// `--official` installs a release the configured registry has not caught up
/// with, from the official registry.
pub async fn command(
    check_only: bool,
    official: bool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let current = env!("CARGO_PKG_VERSION");
    let program = executable().ok_or("Cannot locate the Tendly executable")?;
    if let Ok(state_dir) = crate::installation::state_directory() {
        packages::remember_state_dir(&state_dir);
    }
    let Some(found) = Install::this() else {
        println!(
            "Tendly {current} at {}\nThis one was built from source, so it does not update itself.\nDownload the latest release from {}",
            program.display(),
            manual_command(None, false)
        );
        return Ok(());
    };
    let release = latest(true).await?;
    let (version, registry) = match (official, release.mirror_behind.as_deref()) {
        (true, Some(version)) => (version.to_owned(), Registry::official()?),
        (true, None) => {
            println!(
                "Tendly {current}: the official npm registry has nothing newer with a binary for this machine"
            );
            return Ok(());
        }
        (false, behind) => {
            if !newer(&release.version, current) {
                println!("Tendly {current} is up to date");
                if let Some(behind) = behind {
                    println!(
                        "Tendly {behind} is on the official npm registry, which your npm registry has not synced yet. Run `tendly update --official` to install it from there."
                    );
                }
                return Ok(());
            }
            (release.version, Registry::configured()?)
        }
    };
    if check_only {
        println!(
            "Tendly {version} is available (this is {current}). Run `tendly update{}` to install it.",
            if official { " --official" } else { "" }
        );
        return Ok(());
    }
    if !writable(&found) {
        return Err(format!(
            "This install is not writable by this user. Run:\n\n  {}",
            manual_command(Some(&found), false)
        )
        .into());
    }
    println!(
        "Installing Tendly {version} from {} (this is {current})…",
        registry.url
    );
    let progress = Progress::new("tendly", std::io::stderr().is_terminal());
    let installed = install(&found, program, &version, &registry, &progress).await?;
    println!(
        "Installed Tendly {installed}.\n\nA running gateway keeps the old version until it restarts, which stops its\nrunning sessions. When ready: tendly restart (or restart the service that\nruns it, or use Settings → Updates in the page)."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_and_a_prerelease_is_not_newer() {
        assert!(newer("0.1.30", "0.1.27"));
        assert!(newer("0.2.0", "0.1.99"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(!newer("0.1.27", "0.1.27"));
        assert!(!newer("0.1.26", "0.1.27"));
        assert!(!newer("0.1.27-beta.1", "0.1.27"));
        assert!(!newer("garbage", "0.1.27"));
    }

    #[test]
    fn an_npm_global_install_is_recognised_with_the_prefix_npm_needs() {
        let root = env::temp_dir().join(format!("tendly-update-{}", std::process::id()));
        let node_modules = root.join("lib").join("node_modules");
        let binary_dir =
            node_modules.join("@wnzzer/tendly/node_modules/@wnzzer/tendly-linux-x64/bin");
        std::fs::create_dir_all(&binary_dir).unwrap();
        let found = npm_install(&binary_dir.join("tendly-server")).unwrap();
        assert_eq!(found.node_modules, node_modules);
        if cfg!(windows) {
            assert_eq!(found.prefix, root.join("lib"));
        } else {
            assert_eq!(found.prefix, root);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_platform_package_is_read_from_where_the_binary_sits() {
        assert_eq!(
            platform_package(Path::new(
                "/home/u/.local/lib/node_modules/@wnzzer/tendly/node_modules/@wnzzer/tendly-linux-x64/bin/tendly-server"
            ))
            .as_deref(),
            Some("@wnzzer/tendly-linux-x64")
        );
        assert_eq!(
            platform_package(Path::new(
                "/usr/lib/node_modules/@wnzzer/tendly-darwin-arm64/bin/tendly-server"
            ))
            .as_deref(),
            Some("@wnzzer/tendly-darwin-arm64")
        );
        assert_eq!(
            platform_package(Path::new("/usr/local/bin/tendly-server")),
            packages::platform().map(|(system, cpu)| format!("@wnzzer/tendly-{system}-{cpu}"))
        );
    }

    #[test]
    fn a_binary_outside_node_modules_is_not_an_npm_install() {
        assert_eq!(npm_install(Path::new("/usr/local/bin/tendly-server")), None);
        // A node_modules that does not hold this package is someone else's.
        let root = env::temp_dir().join(format!("tendly-update-other-{}", std::process::id()));
        let elsewhere = root.join("node_modules/other/bin");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert_eq!(npm_install(&elsewhere.join("tendly-server")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_manual_command_asks_for_sudo_only_where_the_install_needs_it() {
        let install = npm_at("/usr/lib/node_modules");
        assert_eq!(
            manual_command(Some(&install), true),
            "npm install -g @wnzzer/tendly@latest"
        );
        if cfg!(unix) {
            assert!(manual_command(Some(&install), false).starts_with("sudo "));
        }
        assert!(manual_command(None, true).starts_with("https://"));
    }

    #[test]
    fn a_lagging_mirror_is_reported_only_for_a_release_with_this_machines_binary() {
        // The mirror shows 0.1.150; the official registry has 0.1.151 and its binary.
        assert_eq!(
            behind_official("0.1.150", Some("0.1.151"), true).as_deref(),
            Some("0.1.151")
        );
        // The binary is not there yet either: installing would leave none.
        assert_eq!(behind_official("0.1.150", Some("0.1.151"), false), None);
        // The mirror has caught up, or is ahead: nothing to say.
        assert_eq!(behind_official("0.1.151", Some("0.1.151"), true), None);
        assert_eq!(behind_official("0.1.152", Some("0.1.151"), true), None);
        // The official registry did not answer: the check stays as it was.
        assert_eq!(behind_official("0.1.150", None, true), None);
    }

    fn npm_at(node_modules: &str) -> Install {
        Install::Npm(NpmInstall {
            node_modules: PathBuf::from(node_modules),
            prefix: PathBuf::from("/usr"),
        })
    }

    #[test]
    fn the_official_command_names_the_registry_and_the_version() {
        let npm = npm_at("/usr/lib/node_modules");
        assert_eq!(
            official_command(&npm, "0.1.151", true),
            "npm install -g @wnzzer/tendly@0.1.151 --registry https://registry.npmjs.org/"
        );
        if cfg!(unix) {
            assert!(official_command(&npm, "0.1.151", false).starts_with("sudo npm install -g "));
        }
        let file = Install::File("/opt/tendly-server".into());
        assert_eq!(
            official_command(&file, "0.1.151", true),
            "\"/opt/tendly-server\" update --official"
        );
    }

    #[test]
    fn a_released_executable_updates_itself_and_a_build_does_not() {
        let at = |path: &str, debug| Install::at(Path::new(path), debug);
        assert!(matches!(
            at("/opt/tendly-server", false),
            Some(Install::File(_))
        ));
        assert_eq!(at("/opt/tendly-server", true), None);
        assert_eq!(at("/src/target/release/tendly-server", false), None);
    }

    /// An npm install of 1.0.0 as npm lays it out, and its executable.
    #[cfg(unix)]
    fn old_install(root: &Path) -> (Install, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let scope = root.join("lib/node_modules/@wnzzer");
        let platform = scope.join("tendly/node_modules/@wnzzer/tendly-test-x64");
        for (path, text) in [
            (scope.join("tendly/bin/tendly.js"), "old shim"),
            (scope.join("tendly/package.json"), "old"),
            (platform.join("package.json"), "old"),
            (platform.join("bin/tendly-server"), "old binary"),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        let shim = scope.join("tendly/bin/tendly.js");
        std::fs::set_permissions(shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = platform.join("bin/tendly-server");
        (Install::Npm(npm_install(&program).unwrap()), program)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_update_replaces_the_whole_install_or_none_of_it() {
        use crate::packages::tests::{integrity, registry, tarball};
        use std::os::unix::fs::PermissionsExt;
        let main = tarball(&[
            ("package/bin/tendly.js", b"new shim", 0o644),
            ("package/package.json", b"new", 0o644),
        ]);
        let binary = |version: &str| {
            let script = format!("#!/bin/sh\necho tendly {version}\n");
            tarball(&[
                ("package/bin/tendly-server", script.as_bytes(), 0o755),
                ("package/package.json", b"new", 0o644),
            ])
        };
        let (good, wrong) = (binary("2.0.0"), binary("1.9.9"));
        let platform = "@wnzzer/tendly-test-x64";
        let registry = registry(vec![
            (PACKAGE, "2.0.0", main.clone(), integrity(&main)),
            (platform, "2.0.0", good.clone(), integrity(&good)),
            // One whose binary is not what it says, one altered on the way,
            // and one whose binary has not been published yet.
            (PACKAGE, "3.0.0", main.clone(), integrity(&main)),
            (platform, "3.0.0", wrong.clone(), integrity(&wrong)),
            (PACKAGE, "4.0.0", main.clone(), integrity(&main)),
            (platform, "4.0.0", good.clone(), integrity(&wrong)),
            (PACKAGE, "5.0.0", main.clone(), integrity(&main)),
        ])
        .await;
        let root = env::temp_dir().join(format!("tendly-install-{}", uuid::Uuid::new_v4()));
        let (this, program) = old_install(&root);
        let scope = root.join("lib/node_modules/@wnzzer");
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();
        let progress = Progress::new("test-update", false);
        for (version, why) in [
            ("3.0.0", "nothing was changed"),
            ("4.0.0", "checksum"),
            ("5.0.0", "still being published"),
        ] {
            let error = install(&this, &program, version, &registry, &progress)
                .await
                .unwrap_err();
            assert!(error.contains(why), "{error}");
            assert_eq!(read(&program), "old binary");
            assert_eq!(read(&scope.join("tendly/package.json")), "old");
        }
        install(&this, &program, "2.0.0", &registry, &progress)
            .await
            .unwrap();
        assert!(read(&program).contains("2.0.0"));
        let shim = scope.join("tendly/bin/tendly.js");
        assert_eq!(read(&shim), "new shim");
        assert_eq!(shim.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        // Nothing of the update itself stays behind.
        assert_eq!(files(&scope, Path::new("")).len(), 4);
        assert_eq!(std::fs::read_dir(&scope).unwrap().count(), 1);

        // A single executable is replaced alone.
        let single = root.join("tendly");
        std::fs::write(&single, "old").unwrap();
        // The binary for this machine, under the name it is published by.
        let package = platform_package(&single).unwrap();
        let registry = crate::packages::tests::registry(vec![(
            &package,
            "2.0.0",
            good.clone(),
            integrity(&good),
        )])
        .await;
        let this = Install::File(single.clone());
        install(&this, &single, "2.0.0", &registry, &progress)
            .await
            .unwrap();
        assert!(read(&single).contains("2.0.0"));
        assert_ne!(single.metadata().unwrap().permissions().mode() & 0o111, 0);
        *INSTALLED.lock().unwrap() = None;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn files_already_replaced_are_put_back_when_a_later_one_cannot_be() {
        let root = env::temp_dir().join(format!("tendly-replace-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let at = |name: &str| root.join(name);
        std::fs::write(at("a"), "old").unwrap();
        std::fs::write(at("new-a"), "new").unwrap();
        std::fs::write(at("new-c"), "new").unwrap();
        let result = replace(&[
            (at("new-a"), at("a")),
            (at("new-c"), at("c")),
            (at("missing"), at("b")),
        ]);
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(at("a")).unwrap(), "old");
        assert!(!at("c").exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn release_version_normalizes_tags_and_rejects_prereleases() {
        assert_eq!(release_version("v0.1.153").as_deref(), Some("0.1.153"));
        assert_eq!(release_version(" 0.1.154 ").as_deref(), Some("0.1.154"));
        assert_eq!(release_version("V1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(release_version("v0.1.153-rc.1"), None);
        assert_eq!(release_version("v0.1.153+build.1"), None);
        assert_eq!(release_version("v0.1"), None);
        assert_eq!(release_version("v0.1.2.3"), None);
        assert_eq!(release_version("latest"), None);
    }

    #[test]
    fn github_releases_are_filtered_ordered_newest_first_and_capped_at_ten() {
        let mut releases = vec![
            GitHubRelease {
                tag_name: "v0.1.165".into(),
                body: Some("too new (beyond target)".into()),
                draft: false,
                prerelease: false,
            },
            GitHubRelease {
                tag_name: "v0.1.164-beta.1".into(),
                body: Some("prerelease".into()),
                draft: false,
                prerelease: true,
            },
            GitHubRelease {
                tag_name: "v0.1.163".into(),
                body: Some("draft".into()),
                draft: true,
                prerelease: false,
            },
        ];
        for patch in 150..=162 {
            releases.push(GitHubRelease {
                tag_name: format!("v0.1.{patch}"),
                body: if patch == 158 {
                    Some("   ".into())
                } else {
                    Some(format!("### Changes\r\n- Item {patch}\r\n"))
                },
                draft: false,
                prerelease: false,
            });
        }
        let (notes, saw_target) = extract_github_release_notes(releases, "0.1.150", "0.1.162");
        assert!(saw_target);
        // 151..=162 has 12 versions, 158 is empty -> 11 non-empty, capped at 10 (162 down to 152, excluding 158).
        let versions: Vec<&str> = notes.iter().map(|n| n.version.as_str()).collect();
        assert_eq!(
            versions,
            vec![
                "0.1.162", "0.1.161", "0.1.160", "0.1.159", "0.1.157", "0.1.156", "0.1.155",
                "0.1.154", "0.1.153", "0.1.152"
            ]
        );
        assert_eq!(notes[0].body, "### Changes\n- Item 162");
    }

    #[test]
    fn changelog_fallback_extracts_versions_between_current_and_target() {
        let changelog = "\
# Changelog

## [0.1.155] - 2026-12-09
- Too new

## [0.1.154] - 2026-12-08
### Fixes
- Fix A

## v0.1.153
- Feature B

## [0.1.152]
- Already installed
";
        let notes = parse_changelog(changelog, "0.1.152", "0.1.154");
        assert_eq!(
            notes,
            vec![
                ReleaseNote {
                    version: "0.1.154".into(),
                    body: "### Fixes\n- Fix A".into(),
                },
                ReleaseNote {
                    version: "0.1.153".into(),
                    body: "- Feature B".into(),
                },
            ]
        );
    }

    async fn serve_mock_github(
        replies: Vec<(&'static str, String)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0; 16 * 1024];
                let n = socket.read(&mut buf).await.unwrap();
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            requests
        });
        (format!("http://{addr}"), handle)
    }

    fn test_http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn github_fetch_reads_releases_list_and_falls_back_to_tag_changelog_or_empty() {
        let client = test_http_client();

        // 1. List endpoint returns intermediate releases with expected headers.
        let list_body = serde_json::json!([
            {"tag_name": "v0.1.154", "body": "- Fourth", "draft": false, "prerelease": false},
            {"tag_name": "v0.1.153", "body": "- Third", "draft": false, "prerelease": false},
            {"tag_name": "v0.1.152", "body": "- Current", "draft": false, "prerelease": false}
        ])
        .to_string();
        let (base, handle) = serve_mock_github(vec![("200 OK", list_body)]).await;
        let fetched = fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", None).await;
        assert!(fetched.reached);
        let notes = fetched.notes;
        let reqs = handle.await.unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].starts_with("GET /repos/wnzzer/tendly/releases?per_page=30 "));
        let lower = reqs[0].to_ascii_lowercase();
        assert!(lower.contains("user-agent: tendly/"));
        assert!(lower.contains("accept: application/vnd.github+json"));
        assert_eq!(
            notes,
            vec![
                ReleaseNote {
                    version: "0.1.154".into(),
                    body: "- Fourth".into(),
                },
                ReleaseNote {
                    version: "0.1.153".into(),
                    body: "- Third".into(),
                },
            ]
        );

        // 2. List fails with 403 rate limit -> falls back to tag endpoint.
        let tag_body =
            serde_json::json!({"tag_name": "v0.1.154", "body": "- Single tag note", "draft": false, "prerelease": false})
                .to_string();
        let (base, handle) = serve_mock_github(vec![
            ("403 Forbidden", r#"{"message":"rate limit"}"#.into()),
            ("200 OK", tag_body),
        ])
        .await;
        let fetched = fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", None).await;
        assert!(fetched.reached);
        let notes = fetched.notes;
        let reqs = handle.await.unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[1].starts_with("GET /repos/wnzzer/tendly/releases/tags/v0.1.154 "));
        assert_eq!(
            notes,
            vec![ReleaseNote {
                version: "0.1.154".into(),
                body: "- Single tag note".into(),
            }]
        );

        // 3. Both GitHub endpoints fail -> falls back to CHANGELOG if present, else empty.
        let (base, handle) = serve_mock_github(vec![
            ("500 Internal Server Error", "err".into()),
            ("404 Not Found", "{}".into()),
        ])
        .await;
        let changelog = "## [0.1.154]\n- From changelog\n";
        let fetched =
            fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", Some(changelog)).await;
        handle.await.unwrap();
        // GitHub never answered: the changelog's notes stand in, marked unreached.
        assert!(!fetched.reached);
        let notes = fetched.notes;
        assert_eq!(
            notes,
            vec![ReleaseNote {
                version: "0.1.154".into(),
                body: "- From changelog".into(),
            }]
        );

        let (base, handle) = serve_mock_github(vec![
            ("500 Internal Server Error", "err".into()),
            ("404 Not Found", "{}".into()),
        ])
        .await;
        let empty = fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", None).await;
        handle.await.unwrap();
        assert!(empty.notes.is_empty() && !empty.reached);

        // 4. The list answers without this version and its own release cannot
        // be read: not an answer, so it is retried soon.
        let (base, handle) = serve_mock_github(vec![
            ("200 OK", "[]".into()),
            ("404 Not Found", "{}".into()),
        ])
        .await;
        let answered = fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", None).await;
        handle.await.unwrap();
        assert!(answered.notes.is_empty() && !answered.reached);

        // 5. The release for this version is listed but has no notes: GitHub
        // did answer, with nothing.
        let listed = serde_json::json!([
            {"tag_name": "v0.1.154", "body": "", "draft": false, "prerelease": false}
        ])
        .to_string();
        let (base, handle) = serve_mock_github(vec![("200 OK", listed)]).await;
        let answered = fetch_release_notes_with(&client, &base, "0.1.152", "0.1.154", None).await;
        handle.await.unwrap();
        assert!(answered.notes.is_empty() && answered.reached);
    }

    #[tokio::test]
    async fn release_notes_cache_reuses_entries_until_ttl_or_refresh_or_target_change() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let cache = Mutex::new(ReleaseNotesCache::default());
        let calls = AtomicUsize::new(0);
        let ttl = Duration::from_secs(60);
        let reached = |notes| FetchedNotes {
            notes,
            reached: true,
        };

        // Up-to-date never invokes fetch.
        let none = release_notes_cached(&cache, "0.1.153", "0.1.153", false, ttl, || async {
            calls.fetch_add(1, AtomicOrdering::SeqCst);
            reached(vec![])
        })
        .await;
        assert!(none.is_empty());
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 0);

        // First miss populates cache.
        let first = release_notes_cached(&cache, "0.1.153", "0.1.154", false, ttl, || async {
            let n = calls.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            reached(vec![ReleaseNote {
                version: "0.1.154".into(),
                body: format!("note {n}"),
            }])
        })
        .await;
        assert_eq!(first[0].body, "note 1");
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);

        // Second non-forced read hits cache.
        let cached = release_notes_cached(&cache, "0.1.153", "0.1.154", false, ttl, || async {
            calls.fetch_add(1, AtomicOrdering::SeqCst);
            reached(vec![])
        })
        .await;
        assert_eq!(cached[0].body, "note 1");
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);

        // Forced refresh bypasses cache.
        let refreshed = release_notes_cached(&cache, "0.1.153", "0.1.154", true, ttl, || async {
            let n = calls.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            reached(vec![ReleaseNote {
                version: "0.1.154".into(),
                body: format!("note {n}"),
            }])
        })
        .await;
        assert_eq!(refreshed[0].body, "note 2");
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);

        // Target change misses cache.
        let next_target =
            release_notes_cached(&cache, "0.1.153", "0.1.155", false, ttl, || async {
                let n = calls.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                reached(vec![ReleaseNote {
                    version: "0.1.155".into(),
                    body: format!("note {n}"),
                }])
            })
            .await;
        assert_eq!(next_target[0].body, "note 3");
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 3);

        // TTL expiry misses cache.
        let base = Instant::now();
        let mut guard = cache.lock().unwrap();
        guard.set_at(
            "0.1.153",
            "0.1.155",
            vec![ReleaseNote {
                version: "0.1.155".into(),
                body: "old".into(),
            }],
            None,
            base,
        );
        assert!(
            guard
                .get_at("0.1.153", "0.1.155", ttl, base + Duration::from_secs(59))
                .is_some()
        );
        assert!(
            guard
                .get_at("0.1.153", "0.1.155", ttl, base + Duration::from_secs(60))
                .is_none()
        );
    }

    #[tokio::test]
    async fn notes_are_retried_soon_when_github_was_not_reached_but_kept_when_it_answered() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let cache = Mutex::new(ReleaseNotesCache::default());
        let calls = AtomicUsize::new(0);
        let ttl = Duration::from_secs(10 * 60);
        let note = |body: &str| ReleaseNote {
            version: "0.1.154".into(),
            body: body.into(),
        };

        // GitHub failed: the empty answer is cached, but only for the backoff.
        let first = release_notes_cached(&cache, "0.1.153", "0.1.154", false, ttl, || async {
            calls.fetch_add(1, AtomicOrdering::SeqCst);
            FetchedNotes::default()
        })
        .await;
        assert!(first.is_empty());
        let (current, target) = ("0.1.153", "0.1.154");
        let at = cache.lock().unwrap().entry.as_ref().unwrap().at;
        {
            let guard = cache.lock().unwrap();
            assert!(
                guard
                    .get_at(
                        current,
                        target,
                        ttl,
                        at + NOTES_BACKOFF - Duration::from_secs(1)
                    )
                    .is_some()
            );
            assert!(
                guard
                    .get_at(current, target, ttl, at + NOTES_BACKOFF)
                    .is_none(),
                "an unreached answer must not stand for the whole TTL"
            );
        }

        // Expired in effect: the next read fetches again and now gets notes.
        cache.lock().unwrap().entry.as_mut().unwrap().at -= NOTES_BACKOFF;
        let second = release_notes_cached(&cache, current, target, false, ttl, || async {
            calls.fetch_add(1, AtomicOrdering::SeqCst);
            FetchedNotes {
                notes: vec![note("- Back")],
                reached: true,
            }
        })
        .await;
        assert_eq!(second, vec![note("- Back")]);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);

        // An answer that was reached stands for the full TTL, even when empty.
        let at = cache.lock().unwrap().entry.as_ref().unwrap().at;
        assert!(
            cache
                .lock()
                .unwrap()
                .get_at(current, target, ttl, at + NOTES_BACKOFF)
                .is_some()
        );
        let empty = release_notes_cached(&cache, "0.1.153", "0.1.155", false, ttl, || async {
            FetchedNotes {
                notes: vec![],
                reached: true,
            }
        })
        .await;
        assert!(empty.is_empty());
        let at = cache.lock().unwrap().entry.as_ref().unwrap().at;
        assert!(
            cache
                .lock()
                .unwrap()
                .get_at("0.1.153", "0.1.155", ttl, at + NOTES_BACKOFF * 2)
                .is_some()
        );
    }
}
