//! Fetching published packages without npm: Tendly's own updates and the
//! native clients it installs.
//!
//! An npm registry is used as what it is over HTTPS, a store of tarballs each
//! with a digest. No package code runs here: the packages fetched hold a
//! finished executable, which is only ever unpacked.

use crate::{ApiError, Result as ApiResult};
use axum::{Json, Router, routing::get};
use base64::Engine as _;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;

/// Where releases are published first. A mirror lags it by minutes to hours,
/// and caches a missing package as missing for as long.
pub const OFFICIAL: &str = "https://registry.npmjs.org/";
/// The registry chosen in the page, kept in the state directory.
const CHOICE: &str = "registry";
/// Overrides every other choice of registry.
const VARIABLE: &str = "TENDLY_NPM_REGISTRY";
const MAX_PACKAGE: u64 = 1024 * 1024 * 1024;
const MAX_DOCUMENT: usize = 4 * 1024 * 1024;
/// How long a download may go without receiving anything.
const STALLED: Duration = Duration::from_secs(60);

// ---- Which registry ----

static STATE_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Where the page's choice of registry is kept.
pub fn remember_state_dir(state_dir: &Path) {
    let _ = STATE_DIR.set(state_dir.to_path_buf());
}

/// A registry address in the one form used here, ending in `/`. One that
/// carries a password is refused: this one is shown in the page.
pub fn registry_url(text: &str) -> Option<String> {
    let url = url::Url::parse(text.trim()).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| format!("{}/", url.as_str().trim_end_matches('/')))
}

fn choice_file() -> Option<PathBuf> {
    STATE_DIR.get().map(|directory| directory.join(CHOICE))
}
/// The registry chosen in the page, if one was.
pub fn chosen() -> Option<String> {
    registry_url(&fs::read_to_string(choice_file()?).ok()?)
}
/// Whether the server's environment decides, so the page cannot.
pub fn fixed() -> bool {
    env::var(VARIABLE).is_ok_and(|value| registry_url(&value).is_some())
}
/// Keep `registry` as the page's choice, or go back to the configured one.
pub fn choose(registry: Option<&str>) -> Result<()> {
    let path = choice_file().ok_or("Tendly's state directory is not known")?;
    match registry {
        Some(registry) => {
            let url = registry_url(registry)
                .ok_or("A registry is an http(s) address without credentials")?;
            fs::write(path, url).map_err(|error| error.to_string())
        }
        None => match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        },
    }
}

/// The settings of the user's npm that say where packages come from. npm need
/// not be installed; a mirror set up for it is the one meant here too.
fn npmrc() -> BTreeMap<String, String> {
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let prefix = crate::update::executable()
        .and_then(crate::update::npm_install)
        .map(|install| install.prefix.join("etc/npmrc"));
    // The user's own file is read last, so it wins.
    let files = [prefix, home.map(|home| home.join(".npmrc"))];
    parse_npmrc(
        &files
            .into_iter()
            .flatten()
            .filter_map(|path| fs::read_to_string(path).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        |name| env::var(name).ok(),
    )
}
fn parse_npmrc(text: &str, var: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with(['#', ';']))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| {
            let value = value.trim().trim_matches(['"', '\'']);
            // A credential is usually written as `${NAME}`.
            let value = match value.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
                Some(name) => var(name).unwrap_or_default(),
                None => value.to_owned(),
            };
            (key.trim().to_owned(), value)
        })
        .collect()
}

pub struct Registry {
    pub url: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl Registry {
    /// The registry in use: the server's environment, then the page's choice,
    /// then the user's npm settings, then the official one.
    pub fn configured() -> Result<Self> {
        let npm = npmrc();
        let url = env::var(VARIABLE)
            .ok()
            .and_then(|value| registry_url(&value))
            .or_else(chosen)
            .or_else(|| {
                ["npm_config_registry", "NPM_CONFIG_REGISTRY"]
                    .iter()
                    .find_map(|name| registry_url(&env::var(name).ok()?))
            })
            .or_else(|| registry_url(npm.get("registry")?))
            .unwrap_or_else(|| OFFICIAL.to_owned());
        Self::new(url, &npm)
    }
    pub fn official() -> Result<Self> {
        Self::new(OFFICIAL.to_owned(), &npmrc())
    }
    fn new(url: String, npm: &BTreeMap<String, String>) -> Result<Self> {
        // npm names a credential by the address it is for, without the scheme.
        let place = url.split_once(':').map_or("", |(_, place)| place);
        let token = npm
            .get(&format!("{place}:_authToken"))
            .filter(|token| !token.is_empty())
            .cloned();
        let proxy = npm.get("https-proxy").or_else(|| npm.get("proxy"));
        Ok(Self {
            url,
            token,
            client: client(proxy.map(String::as_str))?,
        })
    }
    pub fn is_official(&self) -> bool {
        self.url.eq_ignore_ascii_case(OFFICIAL)
    }

    /// What the registry says of `package` at `version`, a version or a tag.
    /// `None` when it does not have it.
    pub async fn find(&self, package: &str, version: &str) -> Result<Option<Package>> {
        let url = format!("{}{}/{version}", self.url, package.replace('/', "%2f"));
        let mut request = self.client.get(&url).timeout(Duration::from_secs(20));
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("{} could not be reached: {}", self.url, reason(&error)))?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(format!("{} answered {}", self.url, response.status()));
        }
        let document = read_document(response).await?;
        let found = (|| {
            Some(Package {
                version: document["version"].as_str()?.to_owned(),
                download: Download {
                    url: document["dist"]["tarball"].as_str()?.to_owned(),
                    digest: Hash::sha512(document["dist"]["integrity"].as_str()?)?,
                    token: self
                        .token
                        .clone()
                        .filter(|_| same_host(&self.url, document["dist"]["tarball"].as_str())),
                },
            })
        })();
        found
            .map(Some)
            .ok_or_else(|| format!("{} gave no usable answer for {package}", self.url))
    }
    pub async fn fetch(&self, download: &Download, to: &Path, progress: &Progress) -> Result<()> {
        fetch(&self.client, download, to, progress).await
    }
}

/// A credential goes only to the host it is for.
fn same_host(registry: &str, tarball: Option<&str>) -> bool {
    let origin = |text: &str| url::Url::parse(text).ok().map(|url| url.origin());
    tarball.is_some_and(|tarball| origin(registry) == origin(tarball))
}

/// Honours the environment's proxy, or the one npm is set up with.
pub fn client(proxy: Option<&str>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("tendly/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(STALLED);
    if let Some(proxy) = proxy.and_then(|proxy| reqwest::Proxy::all(proxy).ok()) {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|error| error.to_string())
}

/// Why a request failed, without the address, which could carry a credential.
fn reason(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "it did not answer in time"
    } else if error.is_connect() {
        "no connection"
    } else {
        "the connection was interrupted"
    }
}

pub async fn read_document(mut response: reqwest::Response) -> Result<Value> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| reason(&error).to_owned())?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_DOCUMENT {
            return Err("The answer was too large".into());
        }
    }
    serde_json::from_slice(&body).map_err(|_| "The answer was not readable".into())
}

// ---- Downloading ----

pub struct Package {
    pub version: String,
    pub download: Download,
}
pub struct Download {
    pub url: String,
    pub digest: Hash,
    pub token: Option<String>,
}
/// The digest a download must have.
#[derive(Debug, PartialEq, Eq)]
pub enum Hash {
    Sha512(Vec<u8>),
    Sha256(Vec<u8>),
}
impl Hash {
    /// As a registry writes it: `sha512-<base64>`, maybe among others.
    fn sha512(integrity: &str) -> Option<Self> {
        let encoded = integrity
            .split_whitespace()
            .find_map(|one| one.strip_prefix("sha512-"))?;
        let digest = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        (digest.len() == 64).then_some(Self::Sha512(digest))
    }
    /// As GitHub writes it: `sha256:<hex>`.
    pub fn sha256(digest: &str) -> Option<Self> {
        let hex = digest
            .strip_prefix("sha256:")
            .filter(|hex| hex.is_ascii())?;
        let digest: Option<Vec<u8>> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
            .collect();
        digest.filter(|digest| digest.len() == 32).map(Self::Sha256)
    }
}

/// Download into the new file `to`, which holds what was promised or is an
/// error.
pub async fn fetch(
    client: &reqwest::Client,
    download: &Download,
    to: &Path,
    progress: &Progress,
) -> Result<()> {
    let mut request = client.get(&download.url);
    if let Some(token) = &download.token {
        request = request.bearer_auth(token);
    }
    let failed = |error: reqwest::Error| format!("The download failed: {}", reason(&error));
    let mut response = request.send().await.map_err(failed)?;
    if !response.status().is_success() {
        return Err(format!("The download was answered {}", response.status()));
    }
    progress.expect(response.content_length());
    let mut file = fs::File::create_new(to).map_err(|error| error.to_string())?;
    let (mut sha512, mut sha256) = (Sha512::new(), Sha256::new());
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        received += chunk.len() as u64;
        if received > MAX_PACKAGE {
            return Err("The download was larger than any package should be".into());
        }
        match download.digest {
            Hash::Sha512(_) => sha512.update(&chunk),
            Hash::Sha256(_) => sha256.update(&chunk),
        }
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        progress.received(received);
    }
    let matches = match &download.digest {
        Hash::Sha512(digest) => sha512.finalize().as_slice() == digest,
        Hash::Sha256(digest) => sha256.finalize().as_slice() == digest,
    };
    if !matches {
        return Err("The download does not match its published checksum".into());
    }
    file.sync_all().map_err(|error| error.to_string())
}

/// Unpack the `.tgz` at `archive` into the directory `to`, without the one
/// directory every package is wrapped in.
pub async fn unpack(archive: &Path, to: &Path) -> Result<()> {
    let (archive, to) = (archive.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || unpack_now(&archive, &to))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("The package could not be unpacked: {error}"))
}
fn unpack_now(archive: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    let file = std::io::BufReader::new(fs::File::open(archive)?);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let inside: PathBuf = path
            .components()
            .filter(|part| *part != Component::CurDir)
            .skip(1)
            .collect();
        // Only plain files, and only below `to`: no package needs more.
        if !entry.header().entry_type().is_file()
            || inside.as_os_str().is_empty()
            || !inside
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            continue;
        }
        let target = to.join(inside);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(target)?;
    }
    Ok(())
}

/// A directory for the pieces of one install, gone when it is over.
pub struct Staging(pub PathBuf);
impl Staging {
    /// Beside what will be replaced, so moving into place is only a rename.
    pub fn beside(directory: &Path) -> Result<Self> {
        let path = directory.join(format!(".tendly-install-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).map_err(|error| error.to_string())?;
        Ok(Self(path))
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---- Progress ----

/// The installs under way, by what is being installed.
static RUNNING: Mutex<BTreeMap<String, Step>> = Mutex::new(BTreeMap::new());

#[derive(Debug, Clone, Default, Serialize)]
pub struct Step {
    /// `false` once everything has arrived and is being put in place.
    downloading: bool,
    received: u64,
    /// Unknown when the server did not say.
    total: Option<u64>,
}
/// One install's progress, reported until it is dropped.
pub struct Progress {
    name: String,
    /// Draw it in the terminal as well.
    terminal: bool,
}
impl Progress {
    pub fn new(name: &str, terminal: bool) -> Self {
        let progress = Self {
            name: name.to_owned(),
            terminal,
        };
        progress.change(|_| {});
        progress
    }
    fn change(&self, change: impl FnOnce(&mut Step)) {
        let mut running = RUNNING.lock().expect("install progress");
        change(running.entry(self.name.clone()).or_default());
    }
    fn expect(&self, total: Option<u64>) {
        self.change(|step| {
            *step = Step {
                downloading: true,
                received: 0,
                total,
            }
        });
    }
    fn received(&self, received: u64) {
        let mut shown = None;
        self.change(|step| {
            let percent = |bytes: u64| step.total.map(|total| bytes * 100 / total.max(1));
            if percent(step.received) != percent(received) {
                shown = percent(received);
            }
            step.received = received;
        });
        if let Some(percent) = shown.filter(|_| self.terminal) {
            let megabytes = received as f64 / 1e6;
            eprint!("\r  {percent:>3}%  {megabytes:.1} MB");
            if percent >= 100 {
                eprintln!();
            }
        }
    }
    pub fn installing(&self) {
        self.change(|step| step.downloading = false);
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        RUNNING.lock().expect("install progress").remove(&self.name);
    }
}

pub fn routes() -> Router<crate::AppState> {
    Router::new().route("/api/installs", get(running))
}
async fn running() -> ApiResult<Json<BTreeMap<String, Step>>> {
    Ok(Json(RUNNING.lock().map_err(ApiError::internal)?.clone()))
}

/// Node's names for this machine, which the published packages use.
pub fn platform() -> Option<(&'static str, &'static str)> {
    let system = match env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        _ => return None,
    };
    let machine = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => return None,
    };
    Some((system, machine))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use axum::{
        extract::Path as RoutePath,
        http::StatusCode,
        response::{IntoResponse, Response},
    };
    use std::sync::Arc;

    /// A `.tgz` holding `files` as `(path, contents, mode)`.
    pub fn tarball(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, contents, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(*mode);
            // Written as given, `..` included, which `append_data` refuses.
            header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();
            builder.append(&header, *contents).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }
    pub fn integrity(bytes: &[u8]) -> String {
        let digest = Sha512::digest(bytes);
        format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(digest)
        )
    }
    /// A registry serving `packages` as `(name, version, tarball, integrity)`.
    pub async fn registry(packages: Vec<(&str, &str, Vec<u8>, String)>) -> Registry {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let packages: Arc<Vec<_>> = Arc::new(
            packages
                .into_iter()
                .map(|(name, version, body, integrity)| {
                    (name.to_owned(), version.to_owned(), body, integrity)
                })
                .collect(),
        );
        let (files, at) = (packages.clone(), base.clone());
        let app = Router::new()
            .route(
                "/tarballs/{index}",
                get(move |RoutePath(index): RoutePath<usize>| async move { files[index].2.clone() }),
            )
            .route(
                "/{package}/{version}",
                get(
                    move |RoutePath((name, version)): RoutePath<(String, String)>| async move {
                        let found = packages
                            .iter()
                            .position(|p| p.0 == name && (p.1 == version || version == "latest"));
                        let answer: Response = match found {
                            Some(index) => Json(serde_json::json!({"version": packages[index].1, "dist": {
                                "tarball": format!("{at}tarballs/{index}"), "integrity": packages[index].3}}))
                            .into_response(),
                            None => StatusCode::NOT_FOUND.into_response(),
                        };
                        answer
                    },
                ),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Registry {
            url: base,
            token: None,
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
        }
    }

    #[tokio::test]
    async fn a_package_is_checked_and_unpacked_only_into_its_own_directory() {
        let body = tarball(&[
            ("package/bin/tool", b"#!/bin/sh\n", 0o755),
            ("package/../../escaped", b"no", 0o644),
            ("package/package.json", b"{}", 0o644),
        ]);
        let good = integrity(&body);
        let registry = registry(vec![
            ("@a/tool", "1.2.3", body.clone(), good),
            ("tampered", "1.0.0", body, integrity(b"something else")),
        ])
        .await;
        let staging = Staging::beside(&env::temp_dir()).unwrap();
        let progress = Progress::new("test-tool", false);
        assert!(registry.find("@a/tool", "9.9.9").await.unwrap().is_none());
        let found = registry.find("@a/tool", "latest").await.unwrap().unwrap();
        assert_eq!(found.version, "1.2.3");
        let (archive, tree) = (staging.0.join("a.tgz"), staging.0.join("deep/tree"));
        registry
            .fetch(&found.download, &archive, &progress)
            .await
            .unwrap();
        let step = RUNNING.lock().unwrap()["test-tool"].clone();
        assert!(step.downloading && step.total == Some(step.received) && step.received > 0);
        unpack(&archive, &tree).await.unwrap();
        assert!(tree.join("bin/tool").is_file() && tree.join("package.json").is_file());
        assert!(!staging.0.join("escaped").exists() && !staging.0.join("deep/escaped").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = tree.join("bin/tool").metadata().unwrap().permissions();
            assert_eq!(mode.mode() & 0o111, 0o111);
        }
        let tampered = registry.find("tampered", "1.0.0").await.unwrap().unwrap();
        let refused = registry
            .fetch(&tampered.download, &staging.0.join("b.tgz"), &progress)
            .await;
        assert!(refused.unwrap_err().contains("checksum"));
        let path = staging.0.clone();
        drop((staging, progress));
        assert!(!path.exists() && !RUNNING.lock().unwrap().contains_key("test-tool"));
    }

    #[test]
    fn registry_settings_are_read_as_npm_writes_them() {
        assert_eq!(
            registry_url(" https://registry.npmmirror.com ").as_deref(),
            Some("https://registry.npmmirror.com/")
        );
        assert_eq!(registry_url(OFFICIAL).as_deref(), Some(OFFICIAL));
        for refused in [
            "",
            "npmmirror.com",
            "file:///etc",
            "https://user:pass@example.com/",
            "https://example.com/?a=b",
        ] {
            assert_eq!(registry_url(refused), None, "{refused}");
        }
        let npm = parse_npmrc(
            "; note\nregistry = \"https://npm.example/repo/\"\n//npm.example/repo/:_authToken=${TOKEN}\n",
            |name| (name == "TOKEN").then(|| "secret".into()),
        );
        let private = Registry::new(registry_url(&npm["registry"]).unwrap(), &npm).unwrap();
        assert_eq!(private.token.as_deref(), Some("secret"));
        assert!(!private.is_official());
        assert!(same_host(&private.url, Some("https://npm.example/x.tgz")));
        assert!(!same_host(&private.url, Some("https://cdn.example/x.tgz")));
        let other = Registry::new(OFFICIAL.into(), &npm).unwrap();
        assert!(other.is_official() && other.token.is_none());
    }

    #[test]
    fn only_a_whole_digest_is_one() {
        assert!(Hash::sha512(&integrity(b"x")).is_some());
        assert!(Hash::sha512("sha1-abc sha512-AAAA").is_none());
        assert!(Hash::sha256(&format!("sha256:{}", "0f".repeat(32))).is_some());
        assert!(Hash::sha256("sha256:0f").is_none() && Hash::sha256("").is_none());
    }
}
