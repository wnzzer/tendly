//! Disk admission and reclamation for Tendly-owned build output.
use crate::{ApiError, AppState, Result, db, workspace_io};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tendly_domain::{Session, SessionId, Ticket, TicketId, TicketStage, WorkspaceId};
use uuid::Uuid;

const GIB: u64 = 1024 * 1024 * 1024;
pub const HOLD: &str = "Disk space low, waiting for space";
const UNKNOWN: &str = "Cannot read free disk space, waiting for space";
pub const SCRATCH_ENV: &str = "TENDLY_SCRATCH_DIR";
pub const SCRATCH_INSTRUCTION: &str = "Keep temporary exports, build output, and test artifacts inside the directory in TENDLY_SCRATCH_DIR. Tendly removes this disposable directory after your work.";

#[derive(Clone, Default)]
pub struct Disk {
    holds: Arc<Mutex<HashMap<TicketId, &'static str>>>,
    last_reclaim: Arc<Mutex<HashMap<Volume, Instant>>>,
}

pub fn hold(state: &AppState, ticket: TicketId) -> Option<&'static str> {
    state.disk.holds.lock().unwrap().get(&ticket).copied()
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Volume {
    #[cfg(unix)]
    Device(u64),
    #[cfg(not(unix))]
    Mount(PathBuf),
}

#[cfg(unix)]
fn volume(path: &Path) -> Option<(Volume, u64)> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let dev = fs::metadata(path).ok()?.dev();
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // statvfs writes the complete struct on success and never retains the path.
    if unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    Some((
        Volume::Device(dev),
        u64::try_from((stat.f_bavail as u128) * (stat.f_frsize as u128)).unwrap_or(u64::MAX),
    ))
}

#[cfg(not(unix))]
fn volume(path: &Path) -> Option<(Volume, u64)> {
    let path = dunce::canonicalize(path).ok()?;
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let disk = disks
        .iter()
        .filter(|disk| path.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().components().count())?;
    Some((
        Volume::Mount(disk.mount_point().to_owned()),
        disk.available_space(),
    ))
}

fn minimum(state: &AppState) -> u64 {
    crate::scheduler::settings(state)
        .disk_min_free_gib
        .saturating_mul(GIB)
}

fn pressure(free: Option<u64>, minimum: u64) -> Option<&'static str> {
    match free {
        _ if minimum == 0 => None,
        Some(bytes) if bytes >= minimum => None,
        Some(_) => Some(HOLD),
        None => Some(UNKNOWN),
    }
}

/// Reads the volume of `path`, or of its nearest existing ancestor when the
/// directory is not created yet (a checkout about to be added).
async fn read_volume(path: &Path) -> Option<(Volume, u64)> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || path.ancestors().find_map(volume))
        .await
        .ok()
        .flatten()
}

/// Check the workspace and any distinct checkout/scratch volumes before dispatch.
pub async fn admit(state: &AppState, ticket: &Ticket, paths: &[PathBuf]) -> bool {
    let minimum = minimum(state);
    let mut reason = None;
    if minimum > 0 {
        let workspace = db(state, {
            let id = ticket.workspace_id;
            move |store| store.get_workspace(id)
        })
        .await
        .ok()
        .flatten();
        let mut seen = HashSet::new();
        for path in workspace
            .iter()
            .map(|w| Path::new(&w.root_path))
            .chain(paths.iter().map(PathBuf::as_path))
        {
            let reading = read_volume(path).await;
            if let Some((device, _)) = &reading
                && !seen.insert(device.clone())
            {
                continue;
            }
            reason = pressure(reading.as_ref().map(|(_, free)| *free), minimum);
            if let (Some(_), Some((device, _))) = (reason, reading)
                && should_reclaim(state, &device)
            {
                if let Err(error) = reclaim(
                    state,
                    Selection::Pressure {
                        device,
                        probe: path,
                        minimum,
                    },
                )
                .await
                {
                    tracing::warn!(message = %error.message, "disk reclamation could not run");
                }
                reason = pressure(read_volume(path).await.map(|(_, free)| free), minimum);
            }
            if reason.is_some() {
                break;
            }
        }
    }
    let first = {
        let mut holds = state.disk.holds.lock().unwrap();
        match reason {
            Some(reason) => holds.insert(ticket.id, reason).is_none(),
            None => {
                holds.remove(&ticket.id);
                false
            }
        }
    };
    if let Some(reason) = reason {
        if first
            && let Ok(Some(requirement)) = db(state, {
                let id = ticket.requirement_id;
                move |store| store.requirement(id)
            })
            .await
        {
            crate::scheduler::notify_brain(
                state,
                requirement.brain_session_id,
                tendly_domain::Ref::uuid(tendly_domain::RefKind::Ticket, ticket.id),
                format!(
                    "\n- {} {}: {reason}. Tendly will retry automatically.",
                    ticket.key, ticket.title
                ),
            );
        }
        return false;
    }
    true
}

fn should_reclaim(state: &AppState, device: &Volume) -> bool {
    let mut last = state.disk.last_reclaim.lock().unwrap();
    let now = Instant::now();
    if last
        .get(device)
        .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(30))
    {
        return false;
    }
    last.insert(device.clone(), now);
    true
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Target,
    Scratch,
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Identity {
    created: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    inode: u64,
}

impl Identity {
    fn of(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            created: metadata.created().ok(),
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Artifact {
    id: Uuid,
    ticket: TicketId,
    session: SessionId,
    path: PathBuf,
    kind: Kind,
    identity: Identity,
}

fn registry(state: &AppState) -> PathBuf {
    state.state_dir.join("disk-artifacts")
}

pub fn scratch_base(_state: &AppState) -> PathBuf {
    #[cfg(test)]
    if _state.chat_fixture.is_some()
        && let Some(parent) = _state.state_dir.parent()
    {
        return parent.to_owned();
    }
    std::env::temp_dir()
}

pub async fn worker_paths(state: &AppState, ticket: &Ticket) -> Result<Vec<PathBuf>> {
    let Some(id) = ticket.session_id else {
        return Ok(Vec::new());
    };
    let checkout = db(state, move |store| store.get_session(id))
        .await?
        .and_then(|session| session.checkout_path);
    Ok(checkout.into_iter().map(PathBuf::from).collect())
}

fn scratch_name(id: SessionId) -> String {
    format!("tendly-scratch-{id}")
}

fn register(
    state: &AppState,
    ticket: TicketId,
    session: SessionId,
    kind: Kind,
    path: &Path,
) -> Result<()> {
    use std::io::Write;
    let registry = registry(state);
    workspace_io::reject_symlink(&registry)?;
    let registry = crate::providers::private_dir(&registry)?;
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    builder.create(path).map_err(ApiError::internal)?;
    let result = (|| -> Result<()> {
        let id = Uuid::new_v4();
        let artifact = Artifact {
            id,
            ticket,
            session,
            path: path.into(),
            kind,
            identity: Identity::of(&fs::symlink_metadata(path).map_err(ApiError::internal)?),
        };
        let bytes = serde_json::to_vec(&artifact).map_err(ApiError::internal)?;
        let manifest = registry.join(format!("{id}.json"));
        let mut file = fs::File::create_new(manifest).map_err(ApiError::internal)?;
        file.write_all(&bytes).map_err(ApiError::internal)
    })();
    if result.is_err() {
        // Only the empty directory just allocated above is eligible for rollback.
        let _ = fs::remove_dir(path);
    }
    result
}

pub fn register_target(state: &AppState, session: &Session, path: &Path) {
    // A directory that predates this allocation has unknown provenance.
    if !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return;
    }
    let ticket = state
        .store
        .ticket_of_session(session.id)
        .ok()
        .flatten()
        .map(|t| t.id)
        .or_else(|| state.store.historical_ticket_id(session.id).ok().flatten());
    if let Some(ticket) = ticket
        && let Err(error) = register(state, ticket, session.id, Kind::Target, path)
    {
        tracing::warn!(message = %error.message, "could not register Cargo output for reclamation");
    }
}

pub fn scratch(state: &AppState, session: &Session) -> Result<Option<PathBuf>> {
    let worker = state
        .store
        .agent_parent(session.id)
        .map_err(ApiError::internal)?;
    let Some(worker) = worker else {
        return Ok(None);
    };
    let ticket = state
        .store
        .ticket_of_session(worker)
        .map_err(ApiError::internal)?
        .map(|t| t.id)
        .or(state
            .store
            .historical_ticket_id(worker)
            .map_err(ApiError::internal)?);
    let Some(ticket) = ticket else {
        return Ok(None);
    };
    let base = dunce::canonicalize(scratch_base(state)).map_err(ApiError::internal)?;
    let path = base.join(scratch_name(session.id));
    let listed = artifacts(state);
    if listed.iter().any(|(_, item)| {
        item.kind == Kind::Scratch
            && item.session == session.id
            && item.path == path
            && valid_identity(item)
    }) {
        return Ok(Some(path));
    }
    workspace_io::reject_symlink(&path)?;
    register(state, ticket, session.id, Kind::Scratch, &path)?;
    Ok(Some(path))
}

fn artifacts(state: &AppState) -> Vec<(PathBuf, Artifact)> {
    let registry = registry(state);
    if workspace_io::reject_symlink(&registry).is_err() {
        return Vec::new();
    }
    fs::read_dir(registry)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() || entry.metadata().ok()?.len() > 16_384 {
                return None;
            }
            let path = entry.path();
            let artifact: Artifact = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            (entry.file_name() == format!("{}.json", artifact.id).as_str())
                .then_some((path, artifact))
        })
        .collect()
}

fn valid_identity(item: &Artifact) -> bool {
    workspace_io::reject_symlink(&item.path).is_ok()
        && dunce::canonicalize(&item.path).is_ok_and(|path| path == item.path)
        && fs::symlink_metadata(&item.path)
            .is_ok_and(|md| md.is_dir() && Identity::of(&md) == item.identity)
}

fn artifact_bytes(path: &Path, root: &Identity) -> std::io::Result<u64> {
    let mut dirs = vec![path.to_owned()];
    let mut bytes = 0u64;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let md = fs::symlink_metadata(entry.path())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if md.dev() != root.dev {
                    return Err(std::io::Error::other("artifact crosses a mount point"));
                }
            }
            if md.is_dir() {
                dirs.push(entry.path());
            } else if md.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    // A link elsewhere may keep its blocks allocated.
                    if md.nlink() == 1 {
                        bytes = bytes.saturating_add(md.blocks().saturating_mul(512));
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = root;
                    bytes = bytes.saturating_add(md.len());
                }
            } else {
                return Err(std::io::Error::other(
                    "artifact contains a link or special file",
                ));
            }
        }
    }
    Ok(bytes)
}

/// lsof's exit status 1 means no matching open files only when it has no
/// diagnostics. A missing tool, timeout or incomplete scan preserves the data.
async fn idle_path(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use tokio::process::Command;
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            Command::new("lsof")
                .args(["-nP", "-F", "p", "+D"])
                .arg(path)
                .kill_on_drop(true)
                .output(),
        )
        .await;
        matches!(output, Ok(Ok(output)) if output.status.code() == Some(1) && output.stderr.is_empty() && output.stdout.is_empty())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn live(state: &AppState, id: SessionId) -> bool {
    crate::agent::live(state, id) || state.chats.get(id).is_some_and(|chat| chat.has_client())
}

async fn safe_target(
    state: &AppState,
    item: &Artifact,
    ticket: &Ticket,
    sessions: &[Session],
) -> Option<SystemTime> {
    if !matches!(
        ticket.stage,
        TicketStage::Delivered | TicketStage::Cancelled
    ) || crate::orchestrator::ticket_check_running(ticket.id)
    {
        return None;
    }
    let checkout = item.path.parent()?;
    if item.path != checkout.join("target") || checkout.starts_with(&state.state_dir) {
        return None;
    }
    if !crate::ticket_run::worker_sessions(ticket).contains(&item.session) {
        return None;
    }
    let owner = sessions.iter().find(|s| {
        s.id == item.session
            && s.checkout_base.is_some()
            && s.checkout_path.as_deref().map(Path::new) == Some(checkout)
    })?;
    if sessions
        .iter()
        .any(|s| s.checkout_path.as_deref().map(Path::new) == Some(checkout) && live(state, s.id))
    {
        return None;
    }
    if !workspace_io::check_worktree_for_removal(checkout)
        .await
        .ok()?
        || crate::checkouts::session_cwd(state, owner).await.ok()? != checkout
        || crate::root(state, owner.workspace_id).await.ok()? == checkout
    {
        return None;
    }
    let git = |args: &[&str]| {
        workspace_io::run_git(
            checkout,
            args.iter().map(|s| (*s).into()).collect(),
            Duration::from_secs(5),
        )
    };
    // `check-ignore` refuses the literal pathspecs every Tendly Git call uses;
    // an ignored directory is listed whole by `ls-files --directory`.
    let (listed, _, listed_ok) = git(&[
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "--",
        "target",
    ])
    .await
    .ok()?;
    let ignored = listed_ok && listed == b"target/\0";
    let (tracked, _, ok) = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
        "target",
    ])
    .await
    .ok()?;
    if !ignored || !ok || !tracked.is_empty() {
        return None;
    }
    sessions
        .iter()
        .filter(|s| s.checkout_path.as_deref().map(Path::new) == Some(checkout))
        .map(|s| SystemTime::from(s.updated_at))
        .max()
        .or(Some(ticket.updated_at.into()))
}

#[derive(Serialize)]
pub struct Item {
    id: Uuid,
    path: PathBuf,
    kind: Kind,
    bytes: u64,
}

struct Candidate {
    item: Item,
    artifact: Artifact,
    manifest: PathBuf,
    last_used: SystemTime,
}

enum Selection<'a> {
    Preview,
    Manual(&'a HashSet<Uuid>),
    Scratch,
    Pressure {
        device: Volume,
        probe: &'a Path,
        minimum: u64,
    },
}

async fn candidates(state: &AppState, selection: &Selection<'_>) -> Result<Vec<Candidate>> {
    let worker = state.clone();
    let mut records = tokio::task::spawn_blocking(move || artifacts(&worker))
        .await
        .map_err(ApiError::internal)?;
    records.retain(|(_, item)| match selection {
        Selection::Scratch => item.kind == Kind::Scratch,
        Selection::Manual(ids) => ids.contains(&item.id),
        _ => true,
    });
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let sessions = db(state, |store| store.list_sessions(None)).await?;
    let mut found = Vec::new();
    for (manifest, artifact) in records {
        if live(state, artifact.session) || !valid_identity(&artifact) {
            continue;
        }
        if let Selection::Pressure { device, .. } = selection
            && !read_volume(&artifact.path)
                .await
                .is_some_and(|(candidate, _)| &candidate == device)
        {
            continue;
        }
        let ticket = db(state, {
            let id = artifact.ticket;
            move |store| store.ticket(id)
        })
        .await?;
        let last_used = match artifact.kind {
            Kind::Target => {
                let Some(ticket) = ticket else { continue };
                let Some(used) = safe_target(state, &artifact, &ticket, &sessions).await else {
                    continue;
                };
                used
            }
            Kind::Scratch => {
                if dunce::canonicalize(scratch_base(state))
                    .ok()
                    .map(|base| base.join(scratch_name(artifact.session)))
                    != Some(artifact.path.clone())
                    || ticket
                        .as_ref()
                        .is_some_and(|ticket| crate::orchestrator::ticket_check_running(ticket.id))
                {
                    continue;
                }
                sessions
                    .iter()
                    .find(|s| s.id == artifact.session)
                    .map_or(SystemTime::UNIX_EPOCH, |s| s.updated_at.into())
            }
        };
        let (artifact, bytes) = tokio::task::spawn_blocking(move || {
            let bytes = artifact_bytes(&artifact.path, &artifact.identity).ok();
            (artifact, bytes)
        })
        .await
        .map_err(ApiError::internal)?;
        let Some(bytes) = bytes else { continue };
        if !idle_path(&artifact.path).await {
            continue;
        }
        let last_used = fs::metadata(&artifact.path)
            .and_then(|md| md.modified())
            .map_or(last_used, |modified| modified.max(last_used));
        found.push(Candidate {
            item: Item {
                id: artifact.id,
                path: artifact.path.clone(),
                kind: artifact.kind,
                bytes,
            },
            artifact,
            manifest,
            last_used,
        });
    }
    found.sort_by_key(|item| (item.last_used, item.item.id));
    Ok(found)
}

async fn remove(candidate: Candidate) -> Option<Item> {
    if !valid_identity(&candidate.artifact) || !idle_path(&candidate.item.path).await {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        if !valid_identity(&candidate.artifact)
            || artifact_bytes(&candidate.item.path, &candidate.artifact.identity).is_err()
        {
            return None;
        }
        match fs::remove_dir_all(&candidate.item.path) {
            Ok(()) => {
                let _ = fs::remove_file(candidate.manifest);
                tracing::info!(path = %candidate.item.path.display(), bytes = candidate.item.bytes, kind = ?candidate.item.kind, "reclaimed Tendly disk artifacts");
                Some(candidate.item)
            }
            Err(error) => {
                tracing::warn!(path = %candidate.item.path.display(), %error, "could not reclaim Tendly disk artifacts");
                None
            }
        }
    }).await.ok().flatten()
}

async fn reclaim(state: &AppState, selection: Selection<'_>) -> Result<Vec<Item>> {
    // Serialize with opening a Tendly process or moving its checkout.
    let _operations = state.operations.lock().await;
    let candidates = candidates(state, &selection).await?;
    let mut removed = Vec::new();
    for candidate in candidates {
        if let Selection::Pressure { probe, minimum, .. } = selection
            && pressure(read_volume(probe).await.map(|(_, free)| free), minimum).is_none()
        {
            break;
        }
        if let Some(item) = remove(candidate).await {
            removed.push(item);
        }
    }
    Ok(removed)
}

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            sweep(&state).await;
        }
    });
}

#[cfg(all(test, unix))]
pub async fn sweep_for_test(state: &AppState) {
    sweep(state).await;
}

async fn sweep(state: &AppState) {
    let scan = state.clone();
    if let Ok(records) = tokio::task::spawn_blocking(move || artifacts(&scan)).await {
        for (_, item) in records
            .into_iter()
            .filter(|(_, item)| item.kind == Kind::Scratch)
        {
            if live(state, item.session) {
                crate::verifier::retire_scratch(state, item.ticket, item.session).await;
            }
        }
    }
    if let Err(error) = reclaim(state, Selection::Scratch).await {
        tracing::warn!(message = %error.message, "could not sweep verifier scratch directories");
    }
}

#[derive(Serialize)]
pub struct Reading {
    workspace: WorkspaceId,
    path: String,
    available_bytes: Option<u64>,
    low: bool,
}

pub async fn readings(state: &AppState) -> Result<Vec<Reading>> {
    let workspaces = db(state, |store| store.list_workspaces()).await?;
    let minimum = minimum(state);
    let holds = state
        .disk
        .holds
        .lock()
        .unwrap()
        .values()
        .any(|reason| *reason == HOLD);
    let mut result = Vec::new();
    for workspace in workspaces {
        let available_bytes = read_volume(Path::new(&workspace.root_path))
            .await
            .map(|(_, free)| free);
        result.push(Reading {
            workspace: workspace.id,
            path: workspace.root_path,
            available_bytes,
            low: pressure(available_bytes, minimum) == Some(HOLD),
        });
    }
    if holds {
        let path = scratch_base(state);
        let available_bytes = read_volume(&path).await.map(|(_, free)| free);
        if pressure(available_bytes, minimum) == Some(HOLD) {
            result.push(Reading {
                workspace: Uuid::nil(),
                path: path.to_string_lossy().into_owned(),
                available_bytes,
                low: true,
            });
        }
    }
    Ok(result)
}

pub async fn preview(State(state): State<AppState>) -> Result<Json<Vec<Item>>> {
    let items = candidates(&state, &Selection::Preview)
        .await?
        .into_iter()
        .map(|candidate| candidate.item)
        .collect();
    Ok(Json(items))
}

/// Large directories Tendly did not make and never removes: shown so the
/// person can clean them up themselves.
pub async fn unmanaged(State(state): State<AppState>) -> Result<Json<Vec<String>>> {
    let registered: HashSet<PathBuf> = artifacts(&state)
        .into_iter()
        .map(|(_, item)| item.path)
        .collect();
    let temp = dunce::canonicalize(std::env::temp_dir()).ok();
    let found = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|home| !home.is_empty());
        if let Some(home) = home.map(PathBuf::from) {
            let shared = home.join(".cargo").join("shared-target");
            if shared.is_dir() {
                found.push(shared);
            }
        }
        if let Some(temp) = temp {
            for entry in fs::read_dir(&temp).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let path = entry.path();
                if (name.starts_with("tendly-") || name.starts_with("agentdock-"))
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && !registered.contains(&path)
                {
                    found.push(path);
                }
            }
        }
        found.sort();
        found.truncate(50);
        found
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(
        found
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
    ))
}

pub async fn reclaim_confirmed(
    State(state): State<AppState>,
    Json(ids): Json<HashSet<Uuid>>,
) -> Result<Json<Vec<Item>>> {
    let removed = reclaim(&state, Selection::Manual(&ids)).await?;
    crate::scheduler::wake();
    Ok(Json(removed))
}
