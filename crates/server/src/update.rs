//! Updating an npm install in place: `tendly update`, and the same from the
//! settings page.
//!
//! Only an install npm made can be updated here, because only there is
//! "update" one well-understood command whose result lands where this binary
//! already is. A single-file release or a source build is told the command for
//! its kind of install instead of being guessed at.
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
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    env,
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

pub const PACKAGE: &str = "@wnzzer/tendly";
pub const RELEASES_REPO: &str = "wnzzer/tendly";
const GITHUB_API_BASE: &str = "https://api.github.com";
/// Where releases are published first. A mirror lags it by minutes to hours,
/// and caches a missing package as missing for as long.
pub const OFFICIAL_REGISTRY: &str = "https://registry.npmjs.org/";
/// How long a registry answer stands. Opening settings repeatedly should not
/// cost a registry round trip each time; a deliberate check skips this.
const CHECK_TTL: Duration = Duration::from_secs(10 * 60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The official registry is a second opinion, not the check itself: when it
/// cannot be reached the check goes on as if it had not been asked.
const OFFICIAL_TIMEOUT: Duration = Duration::from_secs(10);
const GITHUB_TIMEOUT: Duration = Duration::from_secs(10);
/// How long release notes stand after GitHub could not be reached: short, so
/// a passing failure does not hide the notes for a whole `CHECK_TTL`.
const NOTES_BACKOFF: Duration = Duration::from_secs(60);
const MAX_RELEASE_NOTES: usize = 10;
const MAX_CHANGELOG_BYTES: usize = 512 * 1024;
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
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
/// One install at a time: two npm runs over the same prefix corrupt it.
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

/// Whether this user can replace the package, decided before npm is asked.
///
/// A global install made with `sudo` is the common case where it cannot, and
/// npm's own EACCES report arrives after a long wait and reads as a crash.
fn writable(install: &NpmInstall) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let scope = install.node_modules.join("@wnzzer");
        [scope.as_path(), install.node_modules.as_path()]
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
fn manual_command(install: Option<&NpmInstall>, writable: bool) -> String {
    match install {
        Some(_) if !writable && cfg!(unix) => format!("sudo npm install -g {PACKAGE}@latest"),
        Some(_) => format!("npm install -g {PACKAGE}@latest"),
        None => "https://github.com/wnzzer/tendly/releases/latest".into(),
    }
}

/// The same install, by hand, from the official registry: for a release the
/// configured registry does not have yet.
fn official_command(version: &str, writable: bool) -> String {
    let sudo = if !writable && cfg!(unix) { "sudo " } else { "" };
    format!("{sudo}npm install -g {PACKAGE}@{version} --registry {OFFICIAL_REGISTRY}")
}

fn npm() -> Command {
    let mut command = Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" });
    command.stdin(Stdio::null()).kill_on_drop(true);
    command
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

/// The package holding this machine's binary, `@wnzzer/tendly-<platform>`,
/// read from where this executable sits.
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
    None
}

/// What the registry lookups found.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    /// The newest version this machine's npm can fully install: its main
    /// package and the binary for this machine are both visible.
    pub version: String,
    /// A newer release the official registry has, binary included, that the
    /// configured registry does not show yet.
    pub mirror_behind: Option<String>,
}

/// `--registry <url>` for a lookup or install that must not use the configured one.
fn on_registry(command: &mut Command, registry: Option<&str>) {
    if let Some(registry) = registry {
        command.args(["--registry", registry]);
    }
}

/// `npm view <spec> version`, `None` when npm cannot see it or did not answer.
async fn view_version(spec: &str, registry: Option<&str>, limit: Duration) -> Option<String> {
    let mut command = npm();
    command.args(["view", spec, "version"]);
    on_registry(&mut command, registry);
    match tokio::time::timeout(limit, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        }
        _ => None,
    }
}

/// Whether npm can see `package@version` yet.
///
/// The binary is an optional dependency, and npm skips one it cannot find
/// without failing the install. For a few minutes after a release the
/// registry can serve the new main package and not yet the new platform one;
/// an update then replaced a working install with one that had no binary.
async fn published(package: &str, version: &str, registry: Option<&str>) -> bool {
    let limit = if registry.is_some() {
        OFFICIAL_TIMEOUT
    } else {
        CHECK_TIMEOUT
    };
    view_version(&format!("{package}@{version}"), registry, limit)
        .await
        .as_deref()
        == Some(version)
}

/// Whether `registry`, as npm prints it, is the official one.
fn is_official(registry: &str) -> bool {
    registry
        .trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(OFFICIAL_REGISTRY.trim_end_matches('/'))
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
    let mut config = npm();
    config.args(["config", "get", "registry"]);
    let configured = tokio::time::timeout(CHECK_TIMEOUT, config.output())
        .await
        .ok()?
        .ok()?;
    // Already on the official registry: nothing could be ahead of it.
    if !configured.status.success() || is_official(&String::from_utf8_lossy(&configured.stdout)) {
        return None;
    }
    let official = view_version(
        &format!("{PACKAGE}@latest"),
        Some(OFFICIAL_REGISTRY),
        OFFICIAL_TIMEOUT,
    )
    .await
    .filter(|version| version_key(version).is_some());
    let has_binary = match (&official, platform) {
        (Some(version), Some(package)) if newer(version, effective) => {
            published(package, version, Some(OFFICIAL_REGISTRY)).await
        }
        (Some(_), None) => true,
        _ => false,
    };
    behind_official(effective, official.as_deref(), has_binary)
}

/// The newest published version, as this machine's npm sees it.
///
/// Asking npm rather than the registry directly keeps whatever registry,
/// mirror and proxy the user configured for npm, which is also what the
/// install itself will use. A version whose binary for this machine npm
/// cannot see yet is not offered: it is still arriving, and installing it
/// would leave no binary at all.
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
    let output = tokio::time::timeout(
        CHECK_TIMEOUT,
        npm()
            .args(["view", &format!("{PACKAGE}@latest"), "version"])
            .output(),
    )
    .await
    .map_err(|_| "npm did not answer within 30 seconds".to_owned())?
    .map_err(|error| format!("Could not run npm: {error}"))?;
    if !output.status.success() {
        return Err(tail(
            &output.stderr,
            "npm could not look up the latest version",
        ));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if version_key(&version).is_none() {
        return Err(format!("npm reported an unreadable version: {version:?}"));
    }
    let platform = executable().and_then(platform_package);
    let ready = match &platform {
        Some(package) => published(package, &version, None).await,
        None => true,
    };
    let effective = if ready {
        version
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    };
    let found = Latest {
        mirror_behind: official_ahead(&effective, platform.as_deref()).await,
        version: effective,
    };
    // A version still arriving is not cached, so it is offered as soon as it does.
    if ready {
        *LATEST.lock().expect("update cache") = Some((Instant::now(), found.clone()));
    }
    Ok(found)
}

/// The last lines of a tool's error output, or `fallback` when it said nothing.
fn tail(output: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return fallback.into();
    }
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// Install `version` over this npm install and return the version now on disk.
///
/// With `registry` set, every package of the install (the main one and the
/// binary's) comes from that registry; otherwise from the configured one.
pub async fn install(
    install: &NpmInstall,
    version: &str,
    registry: Option<&str>,
) -> std::result::Result<String, String> {
    let _only = INSTALLING
        .try_lock()
        .map_err(|_| "An update is already being installed".to_owned())?;
    let program = executable().ok_or("Cannot locate the Tendly executable")?;
    if let Some(package) = platform_package(program)
        && !published(&package, version, registry).await
    {
        return Err(format!(
            "{version} is still being published: npm cannot see {package}@{version} yet. Try again in a few minutes."
        ));
    }
    let installed = npm_install_version(install, program, version, registry).await;
    if let Ok(on_disk) = &installed {
        *INSTALLED.lock().expect("update state") = Some(on_disk.clone());
        return installed;
    }
    // The tree npm left may have no working binary. Putting back the running
    // version is what keeps the next start from failing.
    let running = env!("CARGO_PKG_VERSION");
    if running == version {
        return installed;
    }
    let reason = installed.unwrap_err();
    match npm_install_version(install, program, running, registry).await {
        Ok(_) => Err(format!(
            "{reason}. {running} was put back, so Tendly still starts."
        )),
        Err(again) => Err(format!(
            "{reason}. Putting {running} back failed too ({again}); run `npm install -g {PACKAGE}@{running}` before restarting."
        )),
    }
}

/// The prefix in the ordinary form npm needs, not the extended-length one.
///
/// `current_exe().canonicalize()` returns a Windows verbatim path (`\\?\C:\…`),
/// and the prefix is derived from it. npm's own path resolver (arborist's
/// `realpathCached`) recurses without a base case on a `\\?\` root and dies with
/// "Maximum call stack size exceeded", failing every update the same way. Giving
/// npm the plain `C:\…` form is what it can resolve. A no-op off Windows and on
/// a path that is already ordinary.
fn npm_prefix(prefix: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(text) = prefix.to_str() {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    prefix.to_path_buf()
}

/// One `npm install` of `version`, confirmed by asking the binary it left.
async fn npm_install_version(
    install: &NpmInstall,
    program: &Path,
    version: &str,
    registry: Option<&str>,
) -> std::result::Result<String, String> {
    let mut command = npm();
    command
        .arg("install")
        .arg("--global")
        .arg("--prefix")
        .arg(npm_prefix(&install.prefix))
        .args(["--no-fund", "--no-audit"]);
    on_registry(&mut command, registry);
    command.arg(format!("{PACKAGE}@{version}"));
    let output = tokio::time::timeout(INSTALL_TIMEOUT, command.output())
        .await
        .map_err(|_| "npm install did not finish within 10 minutes".to_owned())?
        .map_err(|error| format!("Could not run npm: {error}"))?;
    if !output.status.success() {
        return Err(tail(&output.stderr, "npm install failed"));
    }
    // Trust the binary, not npm's exit status: the version that a restart
    // would run is whatever now answers at this path.
    let answer = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| format!("The updated binary does not run: {error}"))?;
    let installed = String::from_utf8_lossy(&answer.stdout)
        .trim()
        .trim_start_matches("tendly ")
        .to_owned();
    if installed != version {
        return Err(format!(
            "npm finished, but {} still reports {installed:?} rather than {version}",
            program.display()
        ));
    }
    Ok(installed)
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
    /// `npm` when this server can update itself; `manual` otherwise.
    method: &'static str,
    /// For `npm`: whether this user may replace the install.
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
    /// Release notes from `current` (exclusive) up to the target release,
    /// newest first. Empty when unavailable or up to date.
    release_notes: Vec<ReleaseNote>,
}

async fn status(state: &AppState, force: bool) -> Result<UpdateStatus> {
    let current = env!("CARGO_PKG_VERSION");
    let install = executable().and_then(npm_install);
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
        method: if install.is_some() { "npm" } else { "manual" },
        writable,
        command: manual_command(install.as_ref(), writable),
        restart: restart_mode(&state.state_dir),
        running_sessions,
        running_workers,
        check_error,
        official_command: mirror_behind
            .as_deref()
            .map(|version| official_command(version, writable)),
        mirror_behind,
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
    let install = executable().and_then(npm_install).ok_or_else(|| {
        ApiError::conflict("This install was not made by npm; update it the way it was installed")
    })?;
    if !writable(&install) {
        return Err(ApiError::conflict(format!(
            "{} is not writable by this user. Run `{}` on the server instead",
            install.node_modules.display(),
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
        (version, Some(OFFICIAL_REGISTRY))
    } else {
        (found.version, None)
    };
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
    tracing::info!(%version, prefix = %install.prefix.display(), "installing update");
    install_or_report(&install, &version, registry).await?;
    Ok(Json(status(&state, false).await?))
}

async fn install_or_report(
    npm_install: &NpmInstall,
    version: &str,
    registry: Option<&str>,
) -> Result<String> {
    install(npm_install, version, registry)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "update failed");
            ApiError {
                status: axum::http::StatusCode::BAD_GATEWAY,
                message: error,
            }
        })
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
    let Some(found) = npm_install(program) else {
        println!(
            "Tendly {current} at {}\nThis install was not made by npm, so it cannot update itself.\nDownload the latest release from {}",
            program.display(),
            manual_command(None, false)
        );
        return Ok(());
    };
    let release = latest(true).await?;
    let (version, registry) = match (official, release.mirror_behind.as_deref()) {
        (true, Some(version)) => (version.to_owned(), Some(OFFICIAL_REGISTRY)),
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
            (release.version, None)
        }
    };
    if check_only {
        println!(
            "Tendly {version} is available (this is {current}). Run `tendly update{}` to install it.",
            if registry.is_some() {
                " --official"
            } else {
                ""
            }
        );
        return Ok(());
    }
    if !writable(&found) {
        return Err(format!(
            "{} is not writable by this user. Run:\n\n  {}",
            found.node_modules.display(),
            manual_command(Some(&found), false)
        )
        .into());
    }
    println!("Installing Tendly {version} (this is {current})…");
    let installed = install(&found, &version, registry).await?;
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
    fn the_prefix_given_to_npm_is_never_a_windows_verbatim_path() {
        // The extended-length form canonicalize() returns on Windows is what
        // crashes npm's path resolver; npm must get the ordinary one.
        if cfg!(windows) {
            assert_eq!(
                npm_prefix(Path::new(r"\\?\C:\Users\x\AppData\Roaming\npm")),
                PathBuf::from(r"C:\Users\x\AppData\Roaming\npm")
            );
            assert_eq!(
                npm_prefix(Path::new(r"\\?\UNC\server\share\npm")),
                PathBuf::from(r"\\server\share\npm")
            );
            // An already-ordinary path is handed through unchanged.
            assert_eq!(
                npm_prefix(Path::new(r"C:\Users\x\npm")),
                PathBuf::from(r"C:\Users\x\npm")
            );
        } else {
            let plain = Path::new("/usr/local");
            assert_eq!(npm_prefix(plain), plain.to_path_buf());
        }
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
            None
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
        let install = NpmInstall {
            node_modules: PathBuf::from("/usr/lib/node_modules"),
            prefix: PathBuf::from("/usr"),
        };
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
    fn the_official_registry_is_recognised_however_npm_prints_it() {
        assert!(is_official("https://registry.npmjs.org/\n"));
        assert!(is_official("https://registry.npmjs.org"));
        assert!(is_official("HTTPS://Registry.NPMJS.org/"));
        assert!(!is_official("https://registry.npmmirror.com/"));
        assert!(!is_official("https://registry.npmjs.org.evil.example/"));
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

    #[test]
    fn the_official_command_names_the_registry_and_the_version() {
        let command = official_command("0.1.151", true);
        assert_eq!(
            command,
            "npm install -g @wnzzer/tendly@0.1.151 --registry https://registry.npmjs.org/"
        );
        if cfg!(unix) {
            assert!(official_command("0.1.151", false).starts_with("sudo npm install -g "));
        }
    }

    #[test]
    fn a_lookup_or_install_goes_to_the_registry_it_is_given() {
        let args = |registry| {
            let mut command = npm();
            on_registry(&mut command, registry);
            command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(Some(OFFICIAL_REGISTRY)),
            ["--registry", "https://registry.npmjs.org/"]
        );
        assert!(args(None).is_empty());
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
