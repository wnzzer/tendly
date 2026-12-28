//! Native client discovery and optional installation.
//!
//! Tendly drives the user's installed Claude Code and Codex clients, so the
//! first question for a new host is simply whether they are there. When one is
//! missing Tendly can download its published executable into its own state
//! directory, which needs neither npm nor Node (packages.rs). That copy is a fallback, never an override: a client already on `PATH` keeps
//! winning, so installing here cannot silently change which binary a session
//! has been using.
use crate::{
    ApiError, AppState, Result,
    packages::{self, Progress, Registry, Staging},
};
use axum::{
    Json, Router,
    extract::{Path as RoutePath, State},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tendly_domain::ProviderKind;
use tendly_runtime::process::executable_in;

/// Where a resolved program came from. Surfaced so the page can say which copy
/// a session will actually run instead of only whether one exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramSource {
    /// An explicit `TENDLY_*_BIN` override on the server.
    Override,
    /// Found on the server's `PATH`.
    Path,
    /// Installed by Tendly into its state directory.
    Managed,
    /// Nothing found; the command name is kept so errors stay recognisable.
    Missing,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientView {
    pub provider: ProviderKind,
    pub command: String,
    pub npm_package: String,
    pub program: String,
    pub source: ProgramSource,
    pub installed: bool,
    pub version: Option<String>,
    pub managed_path: Option<String>,
    /// Whether an executable of it is published for this machine.
    pub install_available: bool,
    /// Where an install would download it from.
    pub install_source: Option<String>,
    /// A managed copy exists but `PATH` wins, so installing changed nothing for
    /// sessions. Saying so avoids an install that looks like a no-op.
    pub shadowed: bool,
    /// What it can do in supervised work, and what it falls back to.
    pub capabilities: Option<crate::adapters::Capabilities>,
}

/// How a client's executables are published.
#[derive(Debug, Clone, Copy)]
pub enum Distribution {
    /// A package for each platform: `<package>-<platform>`.
    PlatformPackages,
    /// A version of the package for each: `<package>@<version>-<platform>`.
    PlatformVersions,
    /// Assets of this repository's releases on GitHub.
    GitHub(&'static str),
}

fn distribution(provider: &ProviderKind) -> Option<Distribution> {
    crate::adapters::adapter(*provider)?.distribution()
}

pub fn npm_package(provider: &ProviderKind) -> Option<&'static str> {
    crate::adapters::adapter(*provider).map(|client| client.npm_package())
}
pub fn command(provider: &ProviderKind) -> Option<&'static str> {
    crate::adapters::adapter(*provider).map(|client| client.command())
}
fn override_key(provider: &ProviderKind) -> Option<&'static str> {
    crate::adapters::adapter(*provider).map(|client| client.bin_override())
}

pub fn managed_root(state_dir: &Path) -> PathBuf {
    state_dir.join("clients")
}
/// Each install's own directory, and `current`, the file that names the
/// program of the one in use.
fn installed_root(state_dir: &Path, command: &str) -> PathBuf {
    managed_root(state_dir).join("native").join(command)
}
fn managed_program(state_dir: &Path, command: &str) -> Option<PathBuf> {
    let root = installed_root(state_dir, command);
    if let Ok(current) = fs::read_to_string(root.join("current")) {
        let program = root.join(current.trim());
        if program.is_file() {
            return Some(program);
        }
    }
    // Installed through npm, by an earlier version.
    executable_in(&managed_root(state_dir).join("node_modules/.bin"), command)
}

/// Resolve a command the same way spawning it by bare name would.
fn on_search_path(command: &str, paths: std::ffi::OsString) -> Option<PathBuf> {
    env::split_paths(&paths).find_map(|directory| executable_in(&directory, command))
}

/// The program a session will actually launch, and where it came from.
pub fn resolve(state_dir: &Path, provider: &ProviderKind) -> (String, ProgramSource) {
    resolve_in(state_dir, provider, |key| env::var_os(key))
}

/// `resolve`, reading the environment through `var` so tests can describe one
/// without changing the process's own -- which every other test running in
/// parallel shares, and which spawning `git` reads.
fn resolve_in(
    state_dir: &Path,
    provider: &ProviderKind,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> (String, ProgramSource) {
    let Some(command) = command(provider) else {
        return (String::new(), ProgramSource::Missing);
    };
    #[cfg(test)]
    if let Some(program) = crate::test_clients::find(state_dir, command) {
        return (program, ProgramSource::Override);
    }
    if let Some(value) = override_key(provider)
        .and_then(&var)
        .filter(|value| !value.is_empty())
    {
        return (
            value.to_string_lossy().into_owned(),
            ProgramSource::Override,
        );
    }
    // PATH before the managed copy: installing from this page must never
    // repoint sessions away from the client the host already had.
    if let Some(path) = var("PATH").and_then(|paths| on_search_path(command, paths)) {
        return (path.to_string_lossy().into_owned(), ProgramSource::Path);
    }
    if let Some(path) = managed_program(state_dir, command) {
        return (path.to_string_lossy().into_owned(), ProgramSource::Managed);
    }
    (command.into(), ProgramSource::Missing)
}

/// Program name for spawning. Callers that only need something to exec keep
/// using this; the bare command name stays the fallback so a missing client
/// still fails with its own recognisable error.
pub fn program(state_dir: &Path, provider: &ProviderKind) -> String {
    resolve(state_dir, provider).0
}

/// The version number alone of the client a session would start, if it says.
pub(crate) async fn installed_version(state: &AppState, provider: ProviderKind) -> Option<String> {
    let said = version(&program(&state.state_dir, &provider)).await?;
    said.split_whitespace()
        .find(|word| word.starts_with(|first: char| first.is_ascii_digit()))
        .map(str::to_owned)
}

async fn version(program: &str) -> Option<String> {
    let (program, args) = crate::bridge::client_program(program, &["--version".to_owned()]).ok()?;
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(program)
            .args(&args)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.chars().take(120).collect())
}

pub async fn view(state: &AppState, provider: ProviderKind) -> Option<ClientView> {
    let command = command(&provider)?;
    let package = npm_package(&provider)?;
    let (program, source) = resolve(&state.state_dir, &provider);
    let managed = managed_program(&state.state_dir, command);
    let version = if source == ProgramSource::Missing {
        None
    } else {
        version(&program).await
    };
    Some(ClientView {
        provider,
        command: command.into(),
        npm_package: package.into(),
        source,
        installed: source != ProgramSource::Missing && version.is_some(),
        version,
        shadowed: managed.is_some() && source != ProgramSource::Managed,
        managed_path: managed.map(|path| path.to_string_lossy().into_owned()),
        // Gemini's agy installs its own way.
        install_available: distribution(&provider).is_some() && packages::platform().is_some(),
        install_source: distribution(&provider).and_then(|distribution| match distribution {
            Distribution::GitHub(repository) => Some(format!("https://github.com/{repository}")),
            _ => Registry::configured().ok().map(|registry| registry.url),
        }),
        program,
        capabilities: crate::adapters::capabilities(provider),
    })
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/clients", get(list))
        .route("/api/clients/{provider}/install", post(install))
}

async fn list(State(state): State<AppState>) -> Result<Json<Vec<ClientView>>> {
    let mut views = Vec::new();
    for client in crate::adapters::all() {
        if let Some(view) = view(&state, client.kind()).await {
            views.push(view);
        }
    }
    Ok(Json(views))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    confirmed: bool,
}

async fn install(
    State(state): State<AppState>,
    RoutePath(provider): RoutePath<String>,
    Json(input): Json<Install>,
) -> Result<Json<ClientView>> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Installing a native client downloads a program to run on this host; explicit confirmation is required",
        ));
    }
    let provider = ProviderKind::parse_agent(&provider)
        .ok_or_else(|| ApiError::bad("Only an agent client can be installed"))?;
    let distribution = distribution(&provider)
        .ok_or_else(|| ApiError::bad("This client is not one Tendly can install"))?;
    // One install at a time: each decides which copy is the current one.
    let _guard = state.operations.lock().await;
    let command = command(&provider).unwrap_or_default();
    let package = npm_package(&provider).unwrap_or_default();
    download(&state.state_dir, command, package, distribution)
        .await
        .map_err(|error| ApiError::bad(format!("The client install failed: {error}")))?;
    view(&state, provider)
        .await
        .map(Json)
        .ok_or_else(|| ApiError::internal("Installed client could not be inspected"))
}

/// Whether this Linux has musl rather than glibc, which some clients need a
/// build of their own for.
fn musl() -> bool {
    cfg!(target_os = "linux")
        && fs::read_dir("/lib").is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("ld-musl-"))
        })
}

async fn download(
    state_dir: &Path,
    command: &str,
    package: &str,
    distribution: Distribution,
) -> std::result::Result<(), String> {
    let (system, machine) =
        packages::platform().ok_or("No executable of it is published for this machine")?;
    let missing = || format!("No {system}-{machine} executable of it is published");
    let progress = Progress::new(command, false);
    let root = installed_root(state_dir, command);
    let staging = Staging::beside(&root)?;
    let (archive, tree) = (staging.0.join("package"), staging.0.join("tree"));
    let mut version = String::new();
    match distribution {
        Distribution::PlatformPackages | Distribution::PlatformVersions => {
            let registry = Registry::configured()?;
            let found = if matches!(distribution, Distribution::PlatformPackages) {
                let libc = if musl() { "-musl" } else { "" };
                let package = format!("{package}-{system}-{machine}{libc}");
                registry.find(&package, "latest").await?
            } else {
                let latest = registry.find(package, "latest").await?;
                let latest = latest.ok_or_else(missing)?.version;
                let build = format!("{latest}-{system}-{machine}");
                registry.find(package, &build).await?
            };
            let found = found.ok_or_else(missing)?;
            registry.fetch(&found.download, &archive, &progress).await?;
            packages::unpack(&archive, &tree).await?;
            version.push_str(&found.version);
        }
        Distribution::GitHub(repository) => {
            let client = packages::client(None)?;
            let release = client
                .get(format!(
                    "https://api.github.com/repos/{repository}/releases/latest"
                ))
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|_| "GitHub did not answer with its latest release".to_owned())?;
            let release = packages::read_document(release).await?;
            let system = if system == "win32" { "windows" } else { system };
            let suffix = if cfg!(windows) { "zip" } else { "tar.gz" };
            let name = format!("{command}-{system}-{machine}.{suffix}");
            let asset = release["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|asset| asset["name"] == name)
                .ok_or_else(missing)?;
            let download = packages::Download {
                url: asset["browser_download_url"]
                    .as_str()
                    .ok_or_else(missing)?
                    .to_owned(),
                digest: asset["digest"]
                    .as_str()
                    .and_then(packages::Hash::sha256)
                    .ok_or("Its release has no checksum to check it by")?,
                token: None,
            };
            packages::fetch(&client, &download, &archive, &progress).await?;
            if cfg!(windows) {
                unzip(&archive, &tree).await?;
            } else {
                packages::unpack(&archive, &tree).await?;
            }
            version.push_str(release["tag_name"].as_str().unwrap_or("latest"));
        }
    }
    progress.installing();
    let program = find_program(&tree, command).ok_or("The package holds no executable")?;
    if self::version(&program.to_string_lossy()).await.is_none() {
        return Err("The downloaded executable does not run on this machine".into());
    }
    let program = program.strip_prefix(&tree).map_err(|e| e.to_string())?;
    adopt(&root, &tree, &version, program).map_err(|error| error.to_string())
}

/// Windows has its own `tar`, which reads zip archives as well.
async fn unzip(archive: &Path, to: &Path) -> std::result::Result<(), String> {
    fs::create_dir_all(to).map_err(|error| error.to_string())?;
    let system = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let done = tokio::process::Command::new(Path::new(&system).join(r"System32\tar.exe"))
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(to)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| error.to_string())?;
    if done.status.success() {
        Ok(())
    } else {
        Err("The package could not be unpacked".into())
    }
}

/// The client's executable: at the top of its package, in the one directory a
/// zip may wrap it in, or where Codex keeps it, `vendor/<target>/bin`.
fn find_program(tree: &Path, command: &str) -> Option<PathBuf> {
    let below = |directory: &Path| -> Vec<PathBuf> {
        fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect()
    };
    let mut places = vec![tree.to_path_buf()];
    places.extend(below(tree));
    places.extend(below(&tree.join("vendor")).iter().map(|d| d.join("bin")));
    places
        .iter()
        .find_map(|directory| executable_in(directory, command))
}

/// Make the unpacked `tree` the current install. The one before it stays, as
/// sessions may be running from it; those before that go.
fn adopt(root: &Path, tree: &Path, version: &str, program: &Path) -> std::io::Result<()> {
    let version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .collect();
    let name = format!(
        "{version}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    fs::rename(tree, root.join(&name))?;
    let current = root.join("current");
    let before = fs::read_to_string(&current).unwrap_or_default();
    let staged = root.join("current.new");
    fs::write(
        &staged,
        Path::new(&name).join(program).to_string_lossy().as_bytes(),
    )?;
    fs::rename(&staged, &current)?;
    for entry in fs::read_dir(root)?.flatten() {
        let other = entry.file_name();
        let kept = Path::new(before.trim()).components().next();
        if entry.path().is_dir()
            && !other.to_string_lossy().starts_with('.')
            && *other != *name
            && kept.is_none_or(|kept| kept.as_os_str() != other)
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_copies_never_override_a_client_the_host_already_has() {
        let root = env::temp_dir().join(format!("tendly-clients-{}", uuid::Uuid::new_v4()));
        let bin = managed_root(&root).join("node_modules/.bin");
        fs::create_dir_all(&bin).unwrap();
        // npm installs a `.cmd` shim on Windows, where a bare name is not runnable.
        let executable = if cfg!(windows) { "codex.cmd" } else { "codex" };
        let managed = bin.join(executable);
        fs::write(&managed, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&managed, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Each case describes its own environment instead of changing the
        // process's: tests run in parallel, and clearing PATH here once made
        // other tests fail to find git.
        let env = |pairs: &'static [(&'static str, &'static str)], path: Option<PathBuf>| {
            move |key: &str| {
                if key == "PATH" {
                    return path.clone().map(|p| p.into_os_string());
                }
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).into())
            }
        };
        // Nothing on PATH: the managed copy is the fallback that gets used.
        assert_eq!(
            resolve_in(&root, &ProviderKind::Codex, env(&[], None)),
            (
                managed.to_string_lossy().into_owned(),
                ProgramSource::Managed
            )
        );
        // A host copy on PATH wins, so an install here cannot repoint sessions.
        let host = root.join("host-bin");
        fs::create_dir_all(&host).unwrap();
        let host_codex = host.join(executable);
        fs::write(&host_codex, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&host_codex, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            resolve_in(&root, &ProviderKind::Codex, env(&[], Some(host.clone()))),
            (
                host_codex.to_string_lossy().into_owned(),
                ProgramSource::Path
            )
        );
        // An explicit server override still beats both.
        assert_eq!(
            resolve_in(
                &root,
                &ProviderKind::Codex,
                env(
                    &[("TENDLY_CODEX_BIN", "/explicit/codex")],
                    Some(host.clone())
                )
            ),
            ("/explicit/codex".to_owned(), ProgramSource::Override)
        );
        // A missing client keeps its bare command name so its own error shows.
        assert_eq!(
            resolve_in(&root, &ProviderKind::ClaudeCode, env(&[], None)),
            ("claude".to_owned(), ProgramSource::Missing)
        );
        assert!(npm_package(&ProviderKind::Terminal).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_newest_install_is_used_and_the_one_before_it_kept() {
        let root = env::temp_dir().join(format!("tendly-adopt-{}", uuid::Uuid::new_v4()));
        let own = installed_root(&root, "codex");
        let name = if cfg!(windows) { "codex.exe" } else { "codex" };
        for version in ["1.0.0", "2.0.0", "3.0.0"] {
            let tree = own.join(".staged");
            let bin = tree.join("vendor/some-target/bin");
            fs::create_dir_all(&bin).unwrap();
            fs::write(bin.join(name), version).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
            }
            let program = find_program(&tree, "codex").unwrap();
            let program = program.strip_prefix(&tree).unwrap();
            adopt(&own, &tree, version, program).unwrap();
            let current = managed_program(&root, "codex").unwrap();
            assert_eq!(fs::read_to_string(current).unwrap(), version);
        }
        // Two installs and `current`.
        assert_eq!(fs::read_dir(&own).unwrap().count(), 3);
        fs::remove_dir_all(&root).unwrap();
    }
}
