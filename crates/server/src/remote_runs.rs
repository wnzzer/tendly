//! Tickets this machine runs for another one.
//!
//! The machine that owns a ticket keeps it, checks the result and reviews it.
//! This one only does the work: it takes the code, runs a worker on it in a
//! worktree of its own, and keeps what comes of it until the other machine has
//! fetched it. It never calls the other one: everything here is asked for,
//! under `/api/peer/runs/`, with the key that machine was given and the
//! `spawn` grant (`peers.rs`).
//!
//! - A run belongs to the machine that made it. To any other it does not
//!   exist.
//! - Its id is made by the other machine and makes the start safe to repeat:
//!   the same request finds the same run, another one under that id is refused.
//! - Its worker commits and reports, and cannot push. A report that the work is
//!   ready is refused while something is not committed, as only commits travel.
//! - A turn cut off by a restart or a crash leaves the run `interrupted`. It
//!   goes on only when a message says so (`resume`), never by itself.
//! - Nothing of it is deleted until the other machine confirms, naming the last
//!   report and the commit it has, that it has everything.
//!
//! docs/api.md has each call, docs/architecture.md how they fit together.
use crate::{
    ApiError, AppState, agent_sessions, db,
    endpoint_usability::Reason,
    peers::{self, Grant, Peer},
    ticket_bundle::{self, BundleError, BundleFile, MAX_BUNDLE_BYTES, Returned},
    workspace_io::{self, GIT_TIMEOUT, git_text, run_git, valid_rev},
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use chrono::{DateTime, Utc};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path as FsPath, PathBuf},
    pin::Pin,
    sync::{Arc, LazyLock, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tendly_domain::{
    AgentRole, ProviderKind, Ref, RefKind, ReportState, Session, SessionId, SessionStatus,
    Workspace, WorkspaceId,
};
use tendly_persistence::{RemoteDelivery, RemoteMessage, RemoteRun, RemoteRunState, RemoteStart};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use uuid::Uuid;

/// What `/api/peer/hello` says as `ticket_runs`. A machine that says nothing
/// has none of this.
pub(crate) const VERSION: u64 = 1;
pub(crate) const WINDOWS_PROBLEM: &str = "Native Windows Tendly cannot run remote tickets. Use Tendly on Linux (including WSL) or macOS.";

/// Older senders and tickets planned while offline may not have checked hello.
fn supported(state: &AppState) -> Result<()> {
    if state.platform == "windows" {
        return Err(Refusal::conflict("unsupported_platform", WINDOWS_PROBLEM));
    }
    Ok(())
}

/// What one machine may have running here at once: its unfinished runs and the
/// sessions it started with `tendly_spawn`, together.
pub(crate) const RUNNING_PER_PEER: usize = 4;
/// The longest task: a first message, less what is put ahead of it here.
const MAX_TASK_BYTES: usize = 30 * 1024;
const MAX_MESSAGE_BYTES: usize = 32 * 1024;
const MAX_TITLE_CHARS: usize = 120;
const REPORTS_PAGE: usize = 20;
const MAX_REPORTS_PAGE: usize = 100;
const REPLY_CHARS: usize = 4_000;
/// How many files a refusal over uncommitted changes names.
const FILES_NAMED: usize = 20;
/// Uploads taken at once, and how long one may go without sending anything.
const UPLOADS: usize = 4;
const UPLOAD_IDLE: Duration = Duration::from_secs(60);
/// How long after a turn ended its worker may still be asked for the report it
/// did not make, before the run counts as done without one.
const SETTLING: i64 = 60;

// ---- Errors.

/// A refusal, with a code the other machine can act on.
#[derive(Debug)]
struct Refusal {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// More about it, beside `error` and `code`.
    more: Value,
}

type Result<T> = std::result::Result<T, Refusal>;

impl Refusal {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            more: json!({}),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid", message)
    }

    fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    fn with(mut self, more: Value) -> Self {
        self.more = more;
        self
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let mut body = self.more;
        body["error"] = json!(self.message);
        body["code"] = json!(self.code);
        (self.status, Json(body)).into_response()
    }
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        let code = match error.status {
            StatusCode::UNAUTHORIZED => "unknown_machine",
            StatusCode::FORBIDDEN => "not_allowed",
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::BAD_REQUEST => "invalid",
            StatusCode::PAYLOAD_TOO_LARGE => "too_large",
            StatusCode::CONFLICT => "conflict",
            _ => "failed",
        };
        Self::new(error.status, code, error.message)
    }
}

impl From<workspace_io::IoError> for Refusal {
    fn from(error: workspace_io::IoError) -> Self {
        ApiError::from(error).into()
    }
}

impl From<BundleError> for Refusal {
    fn from(error: BundleError) -> Self {
        let code = match &error {
            BundleError::TooLarge { .. } | BundleError::TooLargeUnpacked(_) => "too_large",
            BundleError::MissingCommits(_) => "missing_commits",
            BundleError::Unrelated => "no_repository",
            BundleError::NotDescendant { .. } => "not_descendant",
            BundleError::RefTaken(_) => "run_conflict",
            BundleError::Invalid(_)
            | BundleError::Corrupt(_)
            | BundleError::Integrity(_)
            | BundleError::CommitMismatch { .. } => "bad_bundle",
            BundleError::CaseCollision(_)
            | BundleError::Submodules(_)
            | BundleError::LfsPointers(_)
            | BundleError::UnreadableNames(_) => "unsupported_code",
            _ => "failed",
        };
        Self {
            code,
            ..ApiError::from(error).into()
        }
    }
}

// ---- Who asks, and for which run.

fn body<T>(input: std::result::Result<Json<T>, JsonRejection>) -> Result<T> {
    input
        .map(|Json(input)| input)
        .map_err(|error| Refusal::new(error.status(), "invalid", error.body_text()))
}

/// Commit ids that are none: the request is wrong, not a bundle.
fn not_ids(error: BundleError) -> Refusal {
    Refusal::invalid(error.to_string())
}

fn run_id(id: std::result::Result<Path<Uuid>, PathRejection>) -> Result<Uuid> {
    id.map(|Path(id)| id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| Refusal::invalid("The run id is not a UUID"))
}

fn asking(state: &AppState, headers: &HeaderMap) -> Result<Peer> {
    let peer = peers::calling(state, headers)?;
    peers::allowed(&peer, Grant::Spawn)?;
    Ok(peer)
}

fn no_run() -> Refusal {
    Refusal::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "This machine has no such run of yours",
    )
}

/// The machine's own run. Another's is as unknown as one that never was.
async fn own_run(state: &AppState, peer: &Peer, id: Uuid) -> Result<RemoteRun> {
    db(state, move |store| store.remote_run(id))
        .await?
        .filter(|run| run.peer_id == peer.id)
        .ok_or_else(no_run)
}

/// Held for as long as a run is started, messaged, cancelled or cleaned up, so
/// that those take turns. Never taken while holding `operations`.
async fn turn(id: Uuid) -> tokio::sync::OwnedMutexGuard<()> {
    static TURNS: LazyLock<Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let lock = {
        let mut turns = TURNS.lock().expect("run turns");
        turns.retain(|_, lock| Arc::strong_count(lock) > 1);
        turns.entry(id).or_default().clone()
    };
    lock.lock_owned().await
}

/// Runs whose start is still going on in this process.
static STARTING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

struct Starting(Uuid);

impl Starting {
    fn new(id: Uuid) -> Self {
        STARTING.lock().expect("starting runs").insert(id);
        Self(id)
    }

    fn has(id: Uuid) -> bool {
        STARTING.lock().expect("starting runs").contains(&id)
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        STARTING.lock().expect("starting runs").remove(&self.0);
    }
}

/// Runs that were given a place to go on and have not had their message yet.
static RESUMING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// A place kept for a run until its worker works, which then counts itself.
struct Place(Uuid);

impl Place {
    /// Taken with nobody else counting, by a run that has none. The caller has
    /// the run's turn.
    async fn take(state: &AppState, run: &RemoteRun) -> Result<Self> {
        let _admission = ADMISSION.lock().await;
        let _slots = state.slots.admission().await;
        if !standing(state, run).await?.active() {
            places(state, run.peer_id, run.endpoint_id).await?.admit()?;
        }
        RESUMING.lock().expect("resuming runs").insert(run.id);
        Ok(Self(run.id))
    }

    /// Whether a run has a place: it is not done, or about to go on.
    async fn held(state: &AppState, run: &RemoteRun) -> std::result::Result<bool, ApiError> {
        // Asked first: a run lets go of this only once it is at work.
        let resuming = RESUMING.lock().expect("resuming runs").contains(&run.id);
        Ok(resuming || standing(state, run).await?.active())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        RESUMING.lock().expect("resuming runs").remove(&self.0);
    }
}

/// See a change through even when the other machine hangs up halfway: its
/// request is dropped then, and what it began must not be.
async fn through<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    tokio::spawn(work)
        .await
        .map_err(|error| Refusal::from(ApiError::internal(error)))?
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/peer/runs/prepare", post(prepare))
        .route("/api/peer/runs/{run}", get(status))
        .route("/api/peer/runs/{run}/bundle", put(upload).get(download))
        .route("/api/peer/runs/{run}/start", post(start))
        .route("/api/peer/runs/{run}/reports", get(reports))
        .route("/api/peer/runs/{run}/messages", post(message))
        .route("/api/peer/runs/{run}/cancel", post(cancel))
        .route("/api/peer/runs/{run}/acknowledge", post(acknowledge))
}

// ---- What is free here.

/// Held from counting what a machine has running to adding to it.
pub(crate) static ADMISSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How many places of [`RUNNING_PER_PEER`] a machine has taken: sessions it
/// started that have a client or are about to, and runs that are not finished.
/// A run that waits for an approval or an answer keeps its place; one that is
/// finished, interrupted or cancelled has none.
pub(crate) async fn running_for(
    state: &AppState,
    peer: Uuid,
) -> std::result::Result<usize, ApiError> {
    let runs = db(state, |store| store.uncleaned_remote_runs()).await?;
    let mut taken = 0;
    let mut sessions = HashSet::new();
    for run in runs.iter().filter(|run| run.peer_id == peer) {
        sessions.extend(run.session_id);
        taken += usize::from(Place::held(state, run).await?);
    }
    let children = state.peers.children_of(peer);
    Ok(taken
        + children
            .into_iter()
            .filter(|id| !sessions.contains(id))
            .filter(|id| crate::agent::live(state, *id) || agent_sessions::starting(*id))
            .count())
}

/// The endpoint of every run that has a place, whichever machine made it. The
/// scheduler and the settings view count these with the tickets here.
pub(crate) async fn working(state: &AppState) -> std::result::Result<Vec<Option<Uuid>>, ApiError> {
    let mut endpoints = Vec::new();
    for run in db(state, |store| store.uncleaned_remote_runs()).await? {
        if Place::held(state, &run).await? {
            endpoints.push(run.endpoint_id);
        }
    }
    Ok(endpoints)
}

struct Places {
    running: usize,
    /// Why there is no place now.
    full: Option<(&'static str, String)>,
}

impl Places {
    fn view(&self) -> Value {
        json!({
            "available": self.full.is_none(),
            "reason": self.full.as_ref().map(|(reason, _)| reason),
            "message": self.full.as_ref().map(|(_, message)| message),
            "running": self.running,
            "limit": RUNNING_PER_PEER,
        })
    }

    fn admit(&self) -> Result<()> {
        match &self.full {
            None => Ok(()),
            Some((reason, message)) => {
                Err(Refusal::conflict("busy", message).with(json!({ "reason": reason })))
            }
        }
    }
}

/// Whether one more run of `peer` may work now. Besides that machine's own
/// limit, the ones the person set here count: remote runs and local tickets
/// share the slots.
async fn places(state: &AppState, peer: Uuid, endpoint: Option<Uuid>) -> Result<Places> {
    let running = running_for(state, peer).await?;
    let settings = crate::scheduler::settings(state);
    let mut taken = working(state).await?;
    // A ticket of this machine that is worked on elsewhere takes nothing here;
    // its review does.
    let holders = crate::slots::holders(state).await?.into_iter();
    taken.extend(
        holders
            .filter(|holder| holder.machine.is_none())
            .map(|holder| holder.endpoint_id),
    );
    let working = taken.len();
    let on_endpoint = taken
        .iter()
        .filter(|on| endpoint.is_some() && **on == endpoint)
        .count();
    let endpoint_limit = endpoint.and_then(|id| settings.per_endpoint.get(&id).copied());
    let chats = crate::conversations::chat_load(state);
    let full = if settings.paused {
        Some((
            "paused",
            "Starting new work is paused on that machine".to_owned(),
        ))
    } else if running >= RUNNING_PER_PEER {
        Some((
            "machine_limit",
            format!(
                "{RUNNING_PER_PEER} runs or sessions your machine started there are not finished; wait for one"
            ),
        ))
    } else if working >= settings.slots {
        Some((
            "slots",
            format!("All {} slots of that machine are taken", settings.slots),
        ))
    } else if endpoint_limit.is_some_and(|limit| on_endpoint >= limit) {
        Some((
            "endpoint_limit",
            "That endpoint runs as many as it may at once".to_owned(),
        ))
    } else if chats.running >= chats.limit {
        Some((
            "chat_limit",
            "That machine runs as many native clients as it may at once".to_owned(),
        ))
    } else {
        None
    };
    Ok(Places { running, full })
}

/// The same for a run that is new: like a ticket started here, it leaves the
/// endpoint the quota the person keeps back (crate::quota_reserve). One that
/// goes on is not asked, as no repair here is. It may ask for the figures, so
/// call it without a lock.
async fn new_places(state: &AppState, peer: Uuid, endpoint: Option<Uuid>) -> Result<Places> {
    let mut places = places(state, peer, endpoint).await?;
    if places.full.is_none()
        && let Some(id) = endpoint
        && let Some(profile) = db(state, move |store| store.get_endpoint_profile(id)).await?
    {
        let settings = crate::scheduler::settings(state);
        let reserve = crate::quota_reserve::assess(state, &profile, &settings, true).await?;
        places.full = reserve
            .warning()
            .map(|warning| ("quota_reserve", warning.to_owned()));
    }
    Ok(places)
}

// ---- Before a run.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrepareInput {
    /// The commit the work is to start from.
    commit: String,
    /// Commits of the repository there, to find it here by.
    #[serde(default)]
    commits: Vec<String>,
    /// Only this workspace, by name or id.
    workspace: Option<String>,
    provider: String,
    endpoint_id: Option<Uuid>,
    model: Option<String>,
}

fn provider_of(name: &str) -> Result<ProviderKind> {
    ProviderKind::parse_agent(name).ok_or_else(|| {
        Refusal::invalid(format!("provider must be {}", ProviderKind::agent_names()))
    })
}

fn short_text(value: Option<String>, what: &str) -> Result<Option<String>> {
    match value.map(|text| text.trim().to_owned()) {
        Some(text) if text.len() > 200 || text.chars().any(char::is_control) => {
            Err(Refusal::invalid(format!("Invalid {what}")))
        }
        text => Ok(text.filter(|text| !text.is_empty())),
    }
}

/// Whether an endpoint can run it, without what the person wrote on it or
/// whose account it is.
fn usable(reason: Option<Reason>) -> Value {
    json!({ "usable": reason.is_none(), "reason": reason, "message": reason.map(Reason::text) })
}

async fn endpoints(
    state: &AppState,
    provider: ProviderKind,
    wanted: Option<Uuid>,
    model: Option<&str>,
) -> Result<(Value, Vec<Value>)> {
    let profiles: Vec<_> = db(state, |store| store.list_endpoint_profiles())
        .await?
        .into_iter()
        .filter(|profile| profile.provider == provider)
        .collect();
    let mut list = Vec::new();
    let mut chosen = json!({ "id": wanted, "usable": false, "reason": "not_found",
        "message": format!("That machine has no such endpoint for {}", provider.label()) });
    let mut only: Vec<Value> = Vec::new();
    for profile in &profiles {
        let judged = crate::endpoint_usability::for_model(state, profile, model).await?;
        let mut view = usable(judged.0);
        view["id"] = json!(profile.id);
        view["name"] = json!(profile.name);
        view["model"] = json!(profile.model);
        if judged.usable() {
            only.push(view.clone());
        }
        if wanted == Some(profile.id) {
            chosen = view.clone();
        }
        list.push(view);
    }
    if wanted.is_none() {
        // The rule `tendly_spawn` has: none is ever guessed among several.
        chosen = match only.as_slice() {
            [one] => one.clone(),
            [] => json!({ "id": null, "usable": false, "reason": "none_usable",
                "message": format!("That machine has no usable endpoint for {}", provider.label()) }),
            _ => json!({ "id": null, "usable": false, "reason": "choose_one",
                "message": "Several endpoints there could run this; name one with endpoint_id" }),
        };
    }
    Ok((chosen, list))
}

struct Match {
    workspace: Workspace,
    have: Vec<String>,
    has_commit: bool,
}

/// The workspaces here that share history with the other machine's repository,
/// the best first.
async fn matching(
    state: &AppState,
    commit: &str,
    commits: &[String],
    named: Option<&str>,
) -> Result<Vec<Match>> {
    let mut found = Vec::new();
    for workspace in db(state, |store| store.list_workspaces()).await? {
        if named.is_some_and(|named| {
            workspace.id.to_string() != named && !workspace.name.eq_ignore_ascii_case(named)
        }) {
            continue;
        }
        // One whose directory is gone or that is no repository is no match.
        let Ok(repo) = crate::root(state, workspace.id).await else {
            continue;
        };
        let Ok(have) = ticket_bundle::common_commits(&repo, commits).await else {
            continue;
        };
        let has_commit = ticket_bundle::common_commits(&repo, &[commit.to_owned()])
            .await
            .is_ok_and(|found| !found.is_empty());
        if has_commit || !have.is_empty() {
            found.push(Match {
                workspace,
                have,
                has_commit,
            });
        }
    }
    found.sort_by_key(|found| std::cmp::Reverse((found.has_commit, found.have.len())));
    Ok(found)
}

async fn prepare(
    State(state): State<AppState>,
    headers: HeaderMap,
    input: std::result::Result<Json<PrepareInput>, JsonRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    supported(&state)?;
    let input = body(input)?;
    let provider = provider_of(&input.provider)?;
    let named = short_text(input.workspace, "workspace")?;
    let model = short_text(input.model, "model")?;
    ticket_bundle::checked_commits(&input.commits).map_err(not_ids)?;
    let commit = ticket_bundle::checked_oid(&input.commit).map_err(not_ids)?;
    let mut found = matching(&state, commit, &input.commits, named.as_deref()).await?;
    if found.is_empty() {
        return Err(Refusal::conflict(
            "no_repository",
            match named {
                Some(named) => format!(
                    "That machine has no workspace {named:?} with this repository. Add the repository there as a workspace first; it is not cloned for you."
                ),
                None => "That machine has no workspace with this repository. Add the repository there as a workspace first; it is not cloned for you.".to_owned(),
            },
        ));
    }
    let best = found.remove(0);
    let (endpoint, list) = endpoints(&state, provider, input.endpoint_id, model.as_deref()).await?;
    let wanted = endpoint["id"].as_str().and_then(|id| id.parse().ok());
    let places = new_places(&state, peer.id, wanted).await?;
    Ok(Json(json!({
        "platform": state.platform,
        "workspace": {
            "id": best.workspace.id, "name": best.workspace.name, "path": best.workspace.root_path,
        },
        "other_workspaces": found.iter().map(|other| {
            json!({
                "id": other.workspace.id, "name": other.workspace.name,
                "path": other.workspace.root_path,
            })
        }).collect::<Vec<_>>(),
        "have": best.have,
        "has_commit": best.has_commit,
        "endpoint": endpoint,
        "endpoints": list,
        "slot": places.view(),
        "max_bundle_bytes": MAX_BUNDLE_BYTES,
        "max_unpacked_bytes": ticket_bundle::MAX_UNPACKED_BYTES,
        "max_task_bytes": MAX_TASK_BYTES,
    })))
}

/// A body as it arrives: a request's, or an answer's (`remote_dispatch`). A
/// sender that stops sending is given up on.
pub(crate) struct Arriving {
    stream: Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
    rest: Bytes,
    idle: Pin<Box<tokio::time::Sleep>>,
}

impl Arriving {
    pub(crate) fn new(body: Body) -> Self {
        Self {
            stream: Box::pin(
                body.into_data_stream()
                    .map(|part| part.map_err(std::io::Error::other)),
            ),
            rest: Bytes::new(),
            idle: Box::pin(tokio::time::sleep(UPLOAD_IDLE)),
        }
    }
}

impl AsyncRead for Arriving {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        while this.rest.is_empty() {
            match this.stream.as_mut().poll_next(context) {
                Poll::Ready(Some(part)) => {
                    this.rest = part?;
                    let until = tokio::time::Instant::now() + UPLOAD_IDLE;
                    this.idle.as_mut().reset(until);
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => {
                    return this.idle.as_mut().poll(context).map(|()| {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "The code bundle stopped arriving",
                        ))
                    });
                }
            }
        }
        let count = this.rest.len().min(into.remaining());
        into.put_slice(&this.rest.split_to(count));
        Poll::Ready(Ok(()))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadQuery {
    workspace: WorkspaceId,
    commit: String,
}

/// Take the code a run starts from. The body is read here piece by piece into
/// a file, so the limit every other call has does not apply, and this one's
/// own does.
async fn upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
    query: std::result::Result<Query<UploadQuery>, QueryRejection>,
    arriving: Body,
) -> Result<Json<Value>> {
    static UPLOADING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(UPLOADS);
    let peer = asking(&state, &headers)?;
    supported(&state)?;
    let id = run_id(id)?;
    let Query(query) = query.map_err(|error| Refusal::invalid(error.body_text()))?;
    let commit = ticket_bundle::checked_oid(&query.commit)
        .map_err(not_ids)?
        .to_owned();
    // Said to be too large: not a byte of it is worth taking.
    if let Some(size) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<u64>().ok())
        .filter(|size| *size > MAX_BUNDLE_BYTES)
    {
        return Err(BundleError::TooLarge {
            size,
            limit: MAX_BUNDLE_BYTES,
            whole: true,
        }
        .into());
    }
    let repo = crate::root(&state, query.workspace).await?;
    let _uploading = UPLOADING.try_acquire().map_err(|_| {
        Refusal::conflict(
            "busy",
            "That machine is taking other uploads; try again shortly",
        )
        .with(json!({ "reason": "uploads" }))
    })?;
    let bundle = BundleFile::receive(Arriving::new(arriving), MAX_BUNDLE_BYTES).await?;
    let bytes = bundle.size();
    through(async move {
        let _turn = turn(id).await;
        let run = receive(&state, &peer, id, query.workspace, &commit).await?;
        not_over(&run)?;
        // Sent again after the answer was lost: it is here already.
        if run.state == RemoteRunState::Received {
            ticket_bundle::import_for_run(&repo, id, &commit, Some(&bundle)).await?;
        }
        Ok(Json(
            json!({ "run_id": id, "commit": commit, "bytes": bytes }),
        ))
    })
    .await
}

fn run_conflict() -> Refusal {
    Refusal::conflict(
        "run_conflict",
        "This run id was already used for something else",
    )
}

/// Refuse to go on with a run that was confirmed before it was started: what
/// it left was deleted, and nothing would be looked for under its id again.
fn not_over(run: &RemoteRun) -> Result<()> {
    if run.request_hash.is_none() && run.acknowledged_at.is_some() {
        return Err(Refusal::conflict(
            "acknowledged",
            "This run was confirmed before it was started, which ended it; use a new run id",
        ));
    }
    Ok(())
}

/// Record the run before anything of it is written, so that what is written
/// can always be found and cleaned up again.
async fn receive(
    state: &AppState,
    peer: &Peer,
    id: Uuid,
    workspace: WorkspaceId,
    commit: &str,
) -> Result<RemoteRun> {
    let (owner, named) = (peer.id, commit.to_owned());
    if !db(state, move |store| {
        store.receive_remote_run(id, owner, workspace, &named)
    })
    .await?
    {
        return Err(run_conflict());
    }
    own_run(state, peer, id).await
}

// ---- Starting.

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StartInput {
    workspace_id: WorkspaceId,
    /// The commit to start from, which is here or was uploaded.
    commit: String,
    title: String,
    /// The worker's whole task.
    task: String,
    provider: String,
    endpoint_id: Uuid,
    model: Option<String>,
    effort: Option<String>,
}

pub(crate) fn branch_of(run: Uuid) -> String {
    format!("tendly/run-{run}")
}

async fn start(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
    input: std::result::Result<Json<StartInput>, JsonRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let (id, mut input) = (run_id(id)?, body(input)?);
    ticket_bundle::checked_oid(&input.commit).map_err(not_ids)?;
    input.title = input.title.trim().to_owned();
    if input.title.is_empty()
        || input.title.chars().count() > MAX_TITLE_CHARS
        || input.title.chars().any(char::is_control)
    {
        return Err(Refusal::invalid(format!(
            "title must be one line of 1–{MAX_TITLE_CHARS} characters"
        )));
    }
    if input.task.trim().is_empty()
        || input.task.len() > MAX_TASK_BYTES
        || input.task.contains('\0')
    {
        return Err(Refusal::invalid(format!(
            "task must be 1–{MAX_TASK_BYTES} bytes of text without NUL"
        )));
    }
    let provider = provider_of(&input.provider)?;
    input.model = short_text(input.model, "model")?;
    input.effort = short_text(input.effort, "effort")?;
    through(async move {
        let _turn = turn(id).await;
        let created = begin(&state, &peer, id, provider, input).await?;
        let run = own_run(&state, &peer, id).await?;
        let mut view = view(&state, &run).await?;
        view["created"] = json!(created);
        Ok(Json(view))
    })
    .await
}

/// Start a run, unless this very request already did. False when it had.
/// What refuses it leaves at most the uploaded code behind, so the same request
/// may simply be made again later.
async fn begin(
    state: &AppState,
    peer: &Peer,
    id: Uuid,
    provider: ProviderKind,
    input: StartInput,
) -> Result<bool> {
    let hash = peers::digest(&serde_json::to_string(&input).map_err(ApiError::internal)?);
    if let Some(known) = db(state, move |store| store.remote_run(id)).await? {
        if known.peer_id != peer.id {
            return Err(run_conflict());
        }
        if let Some(before) = &known.request_hash {
            return if *before == hash {
                Ok(false)
            } else {
                Err(run_conflict())
            };
        }
        if known.state == RemoteRunState::Cancelled {
            return Err(cancelled());
        }
        not_over(&known)?;
    }
    supported(state)?;
    let repo = crate::root(state, input.workspace_id).await?;
    let here = ticket_bundle::common_commits(&repo, std::slice::from_ref(&input.commit)).await?;
    if here.is_empty() {
        return Err(BundleError::MissingCommits(vec![input.commit]).into());
    }
    let (endpoint, _) = endpoints(
        state,
        provider,
        Some(input.endpoint_id),
        input.model.as_deref(),
    )
    .await?;
    if endpoint["usable"] != true {
        let message = endpoint["message"].as_str().unwrap_or_default();
        return Err(Refusal::conflict(
            "endpoint_unavailable",
            format!("That machine's endpoint cannot be used: {message}"),
        )
        .with(json!({ "reason": endpoint["reason"] })));
    }
    new_places(state, peer.id, Some(input.endpoint_id))
        .await?
        .admit()?;
    receive(state, peer, id, input.workspace_id, &input.commit).await?;
    ticket_bundle::import_for_run(&repo, id, &input.commit, None).await?;
    let branch = branch_of(id);
    if valid_rev(&repo, &format!("refs/heads/{branch}"))
        .await
        .is_ok()
    {
        return Err(run_conflict());
    }
    let wanted = RemoteRun {
        id,
        peer_id: peer.id,
        workspace_id: input.workspace_id,
        base_commit: input.commit.clone(),
        request_hash: Some(hash),
        title: input.title.clone(),
        endpoint_id: Some(input.endpoint_id),
        session_id: None,
        branch: Some(branch),
        worktree: None,
        state: RemoteRunState::Starting,
        error: None,
        phase: None,
        notes: json!({}),
        notes_revision: 0,
        cut_off_at: None,
        report_cursor: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        acknowledged_at: None,
        cleaned_at: None,
    };
    let run = {
        // Counted once more with nobody else counting: from here it has its
        // place.
        let _admission = ADMISSION.lock().await;
        let _slots = state.slots.admission().await;
        places(state, peer.id, Some(input.endpoint_id))
            .await?
            .admit()?;
        match db(state, move |store| store.begin_remote_run(&wanted)).await? {
            RemoteStart::Begun(run) => run,
            RemoteStart::Known(_) => return Ok(false),
            RemoteStart::Conflict => return Err(run_conflict()),
        }
    };
    let starting = Starting::new(id);
    let (state, peer) = (state.clone(), peer.clone());
    tokio::spawn(async move {
        if let Err(error) = launch(&state, &peer, &run, provider, input).await {
            failed(&state, id, &error.message).await;
        }
        drop(starting);
        if state.peers.get(peer.id).is_none() {
            left_behind(&state);
        }
    });
    Ok(true)
}

/// What the worker is told ahead of the task: how a run differs from a ticket
/// of this machine.
pub(crate) fn worker_policy(run: &RemoteRun) -> String {
    format!(
        "This ticket belongs to another machine, which follows your reports, fetches your commits and reviews them there. \
         You are on branch {} in a worktree of your own, started from commit {}. \
         Commit everything on that branch before you report ready: only commits are fetched, and ready is refused while something is uncommitted. \
         Do not push: every push from this worktree is refused. \
         Answers to your questions arrive as messages. `check` and `operation` of tendly_report are not available here.",
        run.branch.as_deref().unwrap_or_default(),
        run.base_commit,
    )
}

fn machine_name(peer: &Peer) -> String {
    let name: String = peer
        .name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(60)
        .collect();
    name.trim().to_owned()
}

/// Make the session and its worktree, and give it the task. The task's
/// message has the run's own id, so it can never be sent twice.
async fn launch(
    state: &AppState,
    peer: &Peer,
    run: &RemoteRun,
    provider: ProviderKind,
    input: StartInput,
) -> std::result::Result<(), ApiError> {
    let id = run.id;
    let title = crate::bounded_name(&format!("⇠ {} · {}", machine_name(peer), run.title))?;
    let mut wanted = json!({
        "interaction_mode": "structured",
        "provider": provider,
        "title": title,
        "endpoint_profile_id": input.endpoint_id,
        "model": input.model,
        "ephemeral": false,
    });
    if let Some(effort) = &input.effort {
        wanted["effort"] = json!(effort);
    }
    let wanted: crate::CreateSession =
        serde_json::from_value(wanted).map_err(|error| ApiError::bad(error.to_string()))?;
    let (_, Json(created)) =
        crate::create_session(State(state.clone()), Path(run.workspace_id), Json(wanted)).await?;
    let session = created.id;
    // Nothing the person says here goes ahead of the task.
    let _starting = agent_sessions::StartingGuard::acquire(session);
    state.peers.adopt(session, peer.id);
    let named = title.clone();
    db(state, move |store| {
        store.set_remote_run_session(id, session)?;
        store.set_session_role(session, Some(AgentRole::Worker))?;
        // Set, not derived: the first message would otherwise replace it, and
        // with it the one sign of where the session came from.
        store.update_session_title(session, &named)?;
        Ok(())
    })
    .await?;
    let checkout = crate::checkouts::TicketCheckout {
        ticket: None,
        base: Some((run.base_commit.clone(), run.base_commit.clone())),
        push_to: Vec::new(),
    };
    let moved =
        crate::checkouts::isolate_child(state, session, run.branch.clone(), None, Some(checkout))
            .await?;
    let Some(worktree) = moved.checkout_path else {
        return Err(ApiError::conflict("The run got no worktree of its own"));
    };
    mark(FsPath::new(&worktree), id).await?;
    let place = worktree.clone();
    db(state, move |store| {
        store.set_remote_run_worktree(id, &place)
    })
    .await?;
    crate::worktree_setup::ready(state, Some(&worktree)).await;

    let _turn = turn(id).await;
    // It may have been cancelled while that went on.
    let now = db(state, move |store| store.remote_run(id)).await?;
    if now.is_none_or(|now| now.state != RemoteRunState::Starting) {
        return Ok(());
    }
    let first = format!("{}\n\n---\n\n{}", worker_policy(run), input.task);
    crate::conversations::first_message(state, session, id, first).await?;
    db(state, move |store| {
        store.move_remote_run(id, RemoteRunState::Starting, RemoteRunState::Running, None)
    })
    .await?;
    state.activity.notify_with(
        state.peers.who(peer.id),
        "Started session “{title}”",
        json!({ "title": title }),
        None,
        Some(json!({ "session_id": session })),
    );
    Ok(())
}

/// The file in a worktree's own Git directory that says which run it was made
/// for. Another worktree has none, though it has the same path or branch.
const MARKER: &str = "tendly-run";

async fn marker_of(worktree: &FsPath) -> std::result::Result<PathBuf, ApiError> {
    git_text(worktree, &["rev-parse", "--absolute-git-dir"])
        .await?
        .map(|admin| FsPath::new(&admin).join(MARKER))
        .ok_or_else(|| ApiError::conflict("Git does not know the worktree"))
}

async fn mark(worktree: &FsPath, id: Uuid) -> std::result::Result<(), ApiError> {
    tokio::fs::write(marker_of(worktree).await?, id.to_string())
        .await
        .map_err(ApiError::internal)
}

async fn is_marked(worktree: &FsPath, id: Uuid) -> bool {
    let Ok(marker) = marker_of(worktree).await else {
        return false;
    };
    tokio::fs::read_to_string(marker)
        .await
        .is_ok_and(|text| text == id.to_string())
}

/// Keep why a run did not start, for the other machine and in its session.
async fn failed(state: &AppState, id: Uuid, why: &str) {
    tracing::warn!(run = %id, "a run of another machine did not start: {why}");
    let _turn = turn(id).await;
    let message = why.to_owned();
    let moved = db(state, move |store| {
        store.move_remote_run(
            id,
            RemoteRunState::Starting,
            RemoteRunState::StartFailed,
            Some(&message),
        )
    })
    .await;
    if !matches!(moved, Ok(true)) {
        return;
    }
    let run = db(state, move |store| store.remote_run(id)).await;
    if let Ok(Some(session)) = run.map(|run| run.and_then(|run| run.session_id)) {
        let _ = crate::conversations::persist(
            state,
            session,
            json!({ "type": "error", "message": why }),
        )
        .await;
        let _ = stop(state, session).await;
    }
}

/// End a session's client, which also withdraws what it asks approval for.
async fn stop(state: &AppState, session: SessionId) -> std::result::Result<(), ApiError> {
    let _guard = state.operations.lock().await;
    if state.chats.get(session).is_none() {
        return Ok(());
    }
    state.chats.stop(session).await?;
    db(state, move |store| {
        store.set_session_status(session, SessionStatus::Stopped)
    })
    .await?;
    crate::activity::session_changed(state, session).await;
    Ok(())
}

/// Tendly is about to end its clients and itself. A worker in the middle of a
/// turn is cut off by that, which nothing else records.
pub(crate) async fn shutting_down(state: &AppState) {
    let outcome: std::result::Result<(), ApiError> = async {
        for run in db(state, |store| store.uncleaned_remote_runs()).await? {
            if standing(state, &run).await?.active() {
                db(state, move |store| store.cut_off_remote_run(run.id)).await?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = outcome {
        tracing::warn!("could not note which runs are cut off: {}", error.message);
    }
}

/// After a restart: a start this process never finished either got as far as
/// giving the worker its task, and was then interrupted, or failed. One whose
/// task the client turned away failed too: nothing was worked on.
pub(crate) async fn reconcile_after_restart(state: &AppState) -> std::result::Result<(), ApiError> {
    db(state, |store| {
        for run in store.uncleaned_remote_runs()? {
            if run.state == RemoteRunState::Starting
                && let Some(session) = run.session_id
                && store.chat_submitted(session, &run.id.to_string())?
                && !matches!(
                    tried(store, session, run.id)?,
                    Some((RemoteDelivery::Failed, _))
                )
            {
                store.move_remote_run(
                    run.id,
                    RemoteRunState::Starting,
                    RemoteRunState::Running,
                    None,
                )?;
            }
        }
        store.fail_unfinished_remote_starts("That machine restarted before the run had started")?;
        for id in store.runs_with_queued_messages()? {
            if let Some(session) = store.remote_run(id)?.and_then(|run| run.session_id) {
                settle_tried(store, id, session)?;
            }
        }
        Ok(())
    })
    .await?;
    left_behind(state);
    Ok(())
}

// ---- How a run stands.

/// How a run stands, from what was recorded and what its session does.
#[derive(Debug)]
struct Standing {
    status: &'static str,
    /// Why it was interrupted.
    reason: Option<&'static str>,
    /// How its last turn ended.
    last_turn: Option<String>,
}

impl Standing {
    fn is(status: &'static str) -> Self {
        Self {
            status,
            reason: None,
            last_turn: None,
        }
    }

    /// It is not done: it holds a place, and cannot be cleaned up.
    fn active(&self) -> bool {
        matches!(
            self.status,
            "starting" | "running" | "waiting_for_approval" | "waiting_for_answer"
        )
    }
}

/// What a conversation ended on.
enum Last {
    /// A turn that ended, and how.
    Ended(String),
    /// A message without a turn, or a turn without an end.
    Open,
}

fn last_of(
    store: &tendly_persistence::Store,
    session: SessionId,
) -> std::result::Result<Last, tendly_persistence::DbError> {
    let mut before = None;
    loop {
        let page = store.conversation_page(session, before, 200)?;
        for event in page.events.iter().rev() {
            match event["type"].as_str() {
                Some("turn") => {
                    return Ok(match event["status"].as_str() {
                        Some(status @ ("completed" | "failed" | "interrupted")) => {
                            Last::Ended(status.to_owned())
                        }
                        _ => Last::Open,
                    });
                }
                Some("message") if event["role"] == "user" => return Ok(Last::Open),
                _ => {}
            }
        }
        match page.older {
            Some(older) => before = Some(older),
            None => return Ok(Last::Open),
        }
    }
}

/// How a run stands, for the other machine. What the client does and what its
/// conversation ended on are read one after the other, and a message may go out
/// in between (the reminder to report does, right after a turn): then the client
/// was idle and the conversation is open, as after an interruption. A message is
/// handed over under `operations`, so with that held the two agree. Never call
/// it with `operations` held.
async fn settled_standing(
    state: &AppState,
    run: &RemoteRun,
) -> std::result::Result<Standing, ApiError> {
    let seen = standing(state, run).await?;
    if seen.status != "interrupted" {
        return Ok(seen);
    }
    let _guard = state.operations.lock().await;
    standing(state, run).await
}

async fn standing(state: &AppState, run: &RemoteRun) -> std::result::Result<Standing, ApiError> {
    match run.state {
        RemoteRunState::Running => {}
        other => return Ok(Standing::is(other.as_str())),
    }
    let interrupted = |reason, last_turn| Standing {
        status: "interrupted",
        reason: Some(reason),
        last_turn,
    };
    let Some(id) = run.session_id else {
        return Ok(interrupted("session_deleted", None));
    };
    let Some(session) = db(state, move |store| store.get_session(id)).await? else {
        return Ok(interrupted("session_deleted", None));
    };
    let activity = agent_sessions::activity(state, id);
    match activity {
        "waiting_for_approval" => return Ok(Standing::is("waiting_for_approval")),
        "working" | "starting" => return Ok(Standing::is("running")),
        _ => {}
    }
    let run_id = run.id;
    let (last, turn, report, messages) = db(state, move |store| {
        Ok((
            last_of(store, id)?,
            store.last_worker_turn(id)?,
            store.latest_worker_report(id)?,
            store.remote_messages(run_id)?,
        ))
    })
    .await?;
    let ended = match last {
        Last::Ended(status) if status != "interrupted" => status,
        Last::Ended(_) if activity == "idle" => {
            return Ok(interrupted("turn_interrupted", Some("interrupted".into())));
        }
        last => {
            let turn = matches!(last, Last::Ended(_)).then(|| "interrupted".to_owned());
            return Ok(interrupted(stopped_by(run, &session), turn));
        }
    };
    let queued = messages
        .iter()
        .any(|message| message.delivery == RemoteDelivery::Queued);
    if queued || (activity == "idle" && settling(state, id, turn.as_ref())) {
        return Ok(Standing::is("running"));
    }
    // What it says of itself is from before a message it never got.
    let missed = [
        (RemoteDelivery::Failed, "delivery_failed"),
        (RemoteDelivery::Uncertain, "delivery_uncertain"),
    ];
    for (delivery, status) in missed {
        if !undelivered(&messages, delivery).is_empty() {
            return Ok(Standing {
                status,
                reason: None,
                last_turn: Some(ended),
            });
        }
    }
    // A question is open until something was said after it, from there or by
    // the person here.
    let asks = report.is_some_and(|report| {
        report.state == ReportState::Waiting
            && !messages.iter().any(|message| {
                message.delivery == RemoteDelivery::Delivered
                    && message.created_at > report.created_at
            })
            && !turn
                .as_ref()
                .is_some_and(|turn| turn.started_at > report.created_at)
    });
    Ok(Standing {
        status: if asks {
            "waiting_for_answer"
        } else {
            "finished"
        },
        reason: None,
        last_turn: Some(ended),
    })
}

/// The messages with this unhappy `delivery` that nobody has dealt with since:
/// one sent after that, and delivered, is taken to stand in for it.
fn undelivered(messages: &[RemoteMessage], delivery: RemoteDelivery) -> Vec<&RemoteMessage> {
    let since = |failed: &RemoteMessage| {
        messages.iter().any(|message| {
            message.delivery == RemoteDelivery::Delivered && message.created_at > failed.updated_at
        })
    };
    messages
        .iter()
        .filter(|message| message.delivery == delivery && !since(message))
        .collect()
}

/// Why a session with an unfinished turn has no client: Tendly ended here, in
/// good order or not, or only the client did.
fn stopped_by(run: &RemoteRun, session: &Session) -> &'static str {
    let killed = session
        .error
        .as_deref()
        .is_some_and(|error| error.starts_with("Server restarted"));
    if killed || run.cut_off_at.is_some() {
        "restarted"
    } else {
        "client_exited"
    }
}

/// Whether a turn that just ended is still being gone through, or its worker
/// about to be asked for the report it did not make.
fn settling(
    state: &AppState,
    session: SessionId,
    turn: Option<&tendly_domain::WorkerTurn>,
) -> bool {
    let recent = |at: DateTime<Utc>| (Utc::now() - at).num_seconds() < SETTLING;
    let noted = turn.map(|turn| turn.ended_at);
    let ended = state
        .chats
        .get(session)
        .and_then(|runtime| runtime.last_turn_ended());
    ended.is_some_and(|ended| recent(ended) && noted.is_none_or(|noted| noted < ended))
        || turn.is_some_and(|turn| turn.reminded && recent(turn.ended_at))
}

/// Whether something in a worktree is not committed, and what.
async fn uncommitted(worktree: &FsPath) -> std::result::Result<Vec<String>, ApiError> {
    let args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
    ];
    let (out, _, ok) = run_git(worktree, args.map(str::to_owned).into(), GIT_TIMEOUT).await?;
    if !ok {
        return Err(ApiError::conflict(
            "Git could not say what is uncommitted in the worktree",
        ));
    }
    Ok(String::from_utf8_lossy(&out)
        .split('\0')
        .filter_map(|entry| entry.get(3..))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

fn named(files: &[String]) -> String {
    let mut text = files
        .iter()
        .take(FILES_NAMED)
        .map(|file| format!("{file:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > FILES_NAMED {
        text.push_str(&format!(" and {} more", files.len() - FILES_NAMED));
    }
    text
}

/// Refuse a run's `ready` while the other machine could not fetch all of it.
pub(crate) async fn may_be_ready(run: &RemoteRun) -> std::result::Result<(), ApiError> {
    let Some(worktree) = run.worktree.as_deref().map(FsPath::new) else {
        return Err(ApiError::conflict("This run has no worktree"));
    };
    let files = uncommitted(worktree).await?;
    if !files.is_empty() {
        return Err(ApiError::conflict(format!(
            "Not recorded: the machine this ticket belongs to only gets what is committed. Commit your work, or remove what does not belong to it, then report ready again. Uncommitted: {}",
            named(&files)
        )));
    }
    let on_base = ["merge-base", "--is-ancestor", &run.base_commit, "HEAD"];
    if git_text(worktree, &on_base).await?.is_none() {
        return Err(ApiError::conflict(format!(
            "Not recorded: HEAD no longer builds on {}, the commit this ticket starts from. Put your commits on top of it, then report ready again.",
            run.base_commit
        )));
    }
    Ok(())
}

fn clipped(text: &str) -> String {
    let mut short: String = text.chars().take(REPLY_CHARS).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

/// Everything the other machine is told about a run.
async fn view(state: &AppState, run: &RemoteRun) -> Result<Value> {
    let standing = settled_standing(state, run).await?;
    let id = run.id;
    let session = run.session_id;
    let planned = run.endpoint_id;
    let (record, reports, messages, turn, endpoint) = db(state, move |store| {
        let messages = store.remote_messages(id)?;
        let record = session
            .map(|session| store.get_session(session))
            .transpose()?
            .flatten();
        // The person here may have moved the session to another one.
        let endpoint = record
            .as_ref()
            .and_then(|session| session.endpoint_profile_id)
            .or(planned)
            .map(|endpoint| store.get_endpoint_profile(endpoint))
            .transpose()?
            .flatten();
        let Some(session) = session else {
            return Ok((record, Vec::new(), messages, None, endpoint));
        };
        Ok((
            record,
            store.reports(session, 1)?,
            messages,
            store.last_worker_turn(session)?,
            endpoint,
        ))
    })
    .await?;
    let runtime = session.and_then(|session| state.chats.get(session));
    let last_report = reports.last();
    let active_at = [
        Some(run.updated_at),
        record.as_ref().map(|session| session.updated_at),
        last_report.map(|report| report.created_at),
        runtime.as_ref().and_then(|runtime| runtime.heard_at()),
    ]
    .into_iter()
    .flatten()
    .max();
    let queued = messages
        .iter()
        .filter(|message| message.delivery == RemoteDelivery::Queued)
        .count();
    let missed = |delivery| -> Vec<Value> {
        undelivered(&messages, delivery)
            .into_iter()
            .map(|message| json!({ "message_id": message.message_id, "error": message.error }))
            .collect()
    };
    let mut notes = run.notes.clone();
    notes["revision"] = json!(run.notes_revision);
    let mut view = json!({
        "run_id": run.id,
        "status": standing.status,
        "reason": standing.reason,
        "error": run.error,
        "title": run.title,
        "workspace_id": run.workspace_id,
        "session_id": run.session_id,
        "endpoint": endpoint.map(|endpoint| json!({
            "id": endpoint.id, "name": endpoint.name, "provider": endpoint.provider,
        })),
        "branch": run.branch,
        "base": run.base_commit,
        "created_at": run.created_at,
        "last_activity_at": active_at,
        "last_turn": standing.last_turn,
        "last_report_id": last_report.map_or(0, |report| report.id),
        "last_report_state": last_report.map(|report| report.state),
        "report_cursor": run.report_cursor,
        "phase": run.phase,
        "notes": notes,
        "queued_messages": queued,
        "failed_messages": missed(RemoteDelivery::Failed),
        "uncertain_messages": missed(RemoteDelivery::Uncertain),
        "acknowledged": run.acknowledged_at.is_some(),
        "cleaned": run.cleaned_at.is_some(),
    });
    if standing.status == "waiting_for_approval"
        && let Some(session) = session
    {
        // What it is about stays here: it is decided on this machine.
        let permissions = crate::conversations::pending_permissions(state, session).len();
        view["approval"] = json!({
            "kind": if permissions > 0 { "permission" } else { "question" },
            "count": permissions.max(1),
        });
    }
    if let (Some(session), Some(ended)) = (session, &standing.last_turn) {
        let (errors, reply) = crate::stall::last_turn(state, session).await?;
        let failure = crate::stall::diagnose(ended, &errors, reply.as_deref());
        view["failure"] = json!(failure.map(|failure| json!({
            "kind": failure.kind, "message": failure.said,
            "resets_in_seconds": failure.resets_in.map(|wait| wait.num_seconds()),
        })));
        // A worker that ended without a word on how it stands: this is all
        // there is to go by.
        let reported = turn.as_ref().is_some_and(|turn| {
            turn.reported || last_report.is_some_and(|report| report.created_at > turn.ended_at)
        });
        view["reported"] = json!(reported);
        if !reported {
            // It was to be asked for one, and nothing came of that: Tendly or
            // the client ended here in between.
            view["reminder_lost"] = json!(turn.is_some_and(|turn| turn.reminded));
            view["last_reply"] = json!(reply.as_deref().map(clipped));
        }
    }
    if !matches!(standing.status, "received" | "starting" | "running")
        && let Some(worktree) = existing_worktree(run)
    {
        view["head"] = json!(valid_rev(&worktree, "HEAD").await.ok());
        let changed = uncommitted(&worktree).await.ok().map(|files| files.len());
        let unseen = crate::worktree_cleanup::unseen(&worktree).await.ok();
        let hidden = unseen.as_ref().map(|unseen| unseen.hidden.len());
        let ignored = unseen.as_ref().map(|unseen| unseen.ignored.len());
        view["hidden_changes"] = json!(hidden);
        view["ignored_files"] = json!(ignored);
        // Everything that is only in the worktree.
        view["uncommitted"] = json!(
            changed
                .zip(hidden)
                .zip(ignored)
                .map(|((changed, hidden), ignored)| changed + hidden + ignored)
        );
    }
    Ok(view)
}

fn existing_worktree(run: &RemoteRun) -> Option<PathBuf> {
    run.worktree
        .as_ref()
        .filter(|_| run.cleaned_at.is_none())
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let run = own_run(&state, &peer, run_id(id)?).await?;
    Ok(Json(view(&state, &run).await?))
}

// ---- Reports.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportsQuery {
    /// The last report the other machine has; it gets those after it.
    #[serde(default)]
    after: i64,
    limit: Option<usize>,
}

async fn reports(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
    query: std::result::Result<Query<ReportsQuery>, QueryRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let run = own_run(&state, &peer, run_id(id)?).await?;
    let Query(query) = query.map_err(|error| Refusal::invalid(error.body_text()))?;
    let after = query.after.max(0);
    let limit = query
        .limit
        .unwrap_or(REPORTS_PAGE)
        .clamp(1, MAX_REPORTS_PAGE);
    let Some(session) = run.session_id else {
        return Ok(Json(
            json!({ "reports": [], "cursor": after, "more": false }),
        ));
    };
    // One more than asked for says whether there are more.
    let (mut found, asks) = db(&state, move |store| {
        let last = store.reports(session, 1)?.last().map_or(0, |last| last.id);
        store.read_remote_reports_to(run.id, after.min(last))?;
        let found = store.remote_reports(session, after, limit + 1)?;
        let mut asks = HashMap::new();
        for report in &found {
            if report.report.question.is_some()
                && let Some(ask) = store.report_ask(report.report.id)?
            {
                asks.insert(report.report.id, ask);
            }
        }
        Ok((found, asks))
    })
    .await?;
    let more = found.len() > limit;
    found.truncate(limit);
    let cursor = found.last().map_or(after, |last| last.report.id);
    let list: Vec<Value> = found
        .into_iter()
        .map(|found| {
            let ask = asks.get(&found.report.id);
            json!({
                "id": found.report.id,
                "state": found.report.state,
                "summary": found.report.summary,
                "detail": found.report.detail,
                "question": found.report.question,
                "options": ask.map(|ask| &ask.options),
                "command": ask.and_then(|ask| ask.command.as_ref()),
                "phase": found.phase,
                "endpoint_failure": found.endpoint_failure,
                "created_at": found.report.created_at,
            })
        })
        .collect();
    Ok(Json(
        json!({ "reports": list, "cursor": cursor, "more": more }),
    ))
}

// ---- The code that came of it.

/// The new commits as a bundle, or that there are none.
async fn download(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
) -> Result<Response> {
    let peer = asking(&state, &headers)?;
    let run = own_run(&state, &peer, run_id(id)?).await?;
    if run.cleaned_at.is_some() {
        return Err(Refusal::conflict(
            "cleaned",
            "This run was confirmed and cleaned up; its code is no longer on that machine",
        ));
    }
    let Some(worktree) = existing_worktree(&run) else {
        return Err(Refusal::conflict(
            "no_worktree",
            "This run has no worktree on that machine",
        ));
    };
    let base = run.base_commit;
    match ticket_bundle::pack_result(&worktree, &base, MAX_BUNDLE_BYTES).await? {
        Returned::NoChanges => Ok(Json(json!({
            "changes": false,
            "base": base,
            "head": valid_rev(&worktree, "HEAD").await?,
            "message": "No code changes: the run has no new commit",
        }))
        .into_response()),
        Returned::Bundle { head, bundle } => {
            let file = tokio::fs::File::open(bundle.path())
                .await
                .map_err(ApiError::internal)?;
            let size = bundle.size();
            // The file is deleted with `bundle`, so that goes along until it
            // was sent.
            let parts =
                futures_util::stream::try_unfold((file, bundle), |(mut file, bundle)| async move {
                    let mut part = vec![0; 64 * 1024];
                    let read = file.read(&mut part).await?;
                    part.truncate(read);
                    Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(part), (file, bundle))))
                });
            Ok((
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                    (header::CONTENT_LENGTH, size.to_string()),
                    (header::HeaderName::from_static("x-tendly-head"), head),
                    (header::HeaderName::from_static("x-tendly-base"), base),
                ],
                Body::from_stream(parts),
            )
                .into_response())
        }
    }
}

// ---- Messages.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageBody {
    message_id: Uuid,
    text: String,
    /// Go on with a run that was interrupted. The person decides that.
    #[serde(default)]
    resume: bool,
}

/// The worker may have a message already, so it is not sent again.
fn uncertain() -> Refusal {
    Refusal::conflict(
        "delivery_uncertain",
        "Tendly ended there while this message was handed over, and it is not known whether the worker got it. It is not sent again. Look at what the run did, and to go on send a message with a new message_id",
    )
}

fn cancelled() -> Refusal {
    Refusal::conflict("cancelled", "This run was cancelled")
}

async fn message(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
    input: std::result::Result<Json<MessageBody>, JsonRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let (id, input) = (run_id(id)?, body(input)?);
    if input.text.trim().is_empty()
        || input.text.len() > MAX_MESSAGE_BYTES
        || input.text.contains('\0')
    {
        return Err(Refusal::invalid(format!(
            "text must be 1–{MAX_MESSAGE_BYTES} bytes without NUL"
        )));
    }
    // The task itself went out under the run's id.
    if input.message_id == id || input.message_id.is_nil() {
        return Err(Refusal::invalid("message_id must be a UUID of its own"));
    }
    through(async move {
        let _turn = turn(id).await;
        let run = own_run(&state, &peer, id).await?;
        let sent = send(&state, &run, input).await?;
        let standing = settled_standing(&state, &run).await?;
        Ok(Json(json!({
            "run_id": id,
            "message_id": sent.message_id,
            "delivery": sent.delivery,
            "status": standing.status,
        })))
    })
    .await
}

/// Take a message and deliver it if the worker can take it now. The caller
/// has the run's turn.
async fn send(state: &AppState, run: &RemoteRun, input: MessageBody) -> Result<RemoteMessage> {
    let (id, message) = (run.id, input.message_id);
    let known = db(state, move |store| store.remote_message(id, message)).await?;
    if let Some(known) = &known {
        if known.text != input.text {
            return Err(Refusal::conflict(
                "message_conflict",
                "This message id was already used for different text",
            ));
        }
        if known.delivery == RemoteDelivery::Delivered {
            return Ok(known.clone());
        }
        if known.delivery == RemoteDelivery::Uncertain {
            return Err(uncertain());
        }
    }
    match run.state {
        RemoteRunState::Starting | RemoteRunState::Running => {}
        RemoteRunState::Cancelled => return Err(cancelled()),
        RemoteRunState::Received | RemoteRunState::StartFailed => {
            return Err(Refusal::conflict("not_started", "This run did not start"));
        }
    }
    if run.acknowledged_at.is_some() {
        return Err(Refusal::conflict(
            "acknowledged",
            "The result of this run was confirmed; it takes no more messages",
        ));
    }
    let now = settled_standing(state, run).await?;
    if now.status == "interrupted" {
        if now.reason == Some("session_deleted") {
            return Err(Refusal::conflict(
                "session_deleted",
                "The session of this run was deleted on that machine",
            ));
        }
        if !input.resume {
            return Err(Refusal::conflict(
                "interrupted",
                "This run was interrupted. Send the message with resume: true to go on with it.",
            )
            .with(json!({ "reason": now.reason })));
        }
    }
    if run.state == RemoteRunState::Running && !in_its_worktree(state, run).await? {
        return Err(Refusal::conflict(
            "no_worktree",
            "The worktree of this run was removed on that machine",
        ));
    }
    // Only a message sent to a run that is interrupted goes on with it. One
    // sent before must not undo a stop that came after it.
    let resume = input.resume && now.status == "interrupted";
    // It takes a place again if it has none, and keeps it until it works.
    let _place = Place::take(state, run).await?;
    db(state, move |store| {
        store.queue_remote_message(id, message, &input.text)
    })
    .await?;
    deliver_next(state, run, resume).await?;
    let sent = db(state, move |store| store.remote_message(id, message))
        .await?
        .ok_or_else(no_run)?;
    if sent.delivery == RemoteDelivery::Uncertain {
        return Err(uncertain());
    }
    if sent.delivery == RemoteDelivery::Failed {
        return Err(Refusal::conflict(
            "delivery_failed",
            format!(
                "The worker could not take the message; send it again to retry. {}",
                sent.error.unwrap_or_default()
            ),
        ));
    }
    Ok(sent)
}

/// Whether a run's session still is where its work is. Once a person here
/// threw that away the session is back in the workspace's own directory, where
/// another machine's ticket has no business.
async fn in_its_worktree(state: &AppState, run: &RemoteRun) -> std::result::Result<bool, ApiError> {
    let (Some(session), Some(worktree)) = (run.session_id, existing_worktree(run)) else {
        return Ok(false);
    };
    let session = db(state, move |store| store.get_session(session)).await?;
    Ok(session.is_some_and(|session| session.checkout_path.as_deref() == worktree.to_str()))
}

/// What became of a message that is still queued although the conversation has
/// it: this process, or the one before, tried to hand it over and did not get to
/// record what came of that: delivered when the client went to work on it. None
/// when it was not tried yet.
fn tried(
    store: &tendly_persistence::Store,
    session: SessionId,
    sent_as: Uuid,
) -> std::result::Result<Option<(RemoteDelivery, &'static str)>, tendly_persistence::DbError> {
    let sent_as = sent_as.to_string();
    if !store.chat_submitted(session, &sent_as)? {
        return Ok(None);
    }
    // Of the turns after the message last looked at, going back.
    let (mut worked, mut failed) = (false, false);
    let mut before = None;
    loop {
        let page = store.conversation_page(session, before, 200)?;
        for event in page.events.iter().rev() {
            match event["type"].as_str() {
                // A client says that a turn runs before it ends it.
                Some("turn") if event["status"] == "failed" => failed = true,
                Some("turn") => worked = true,
                Some("message") if event["role"] == "user" => {
                    if event["id"] == sent_as.as_str() {
                        return Ok(match (worked, failed) {
                            (true, _) => Some((RemoteDelivery::Delivered, "")),
                            // Only one that was turned away fails without
                            // having run.
                            (false, true) => {
                                Some((RemoteDelivery::Failed, "The client could not take it"))
                            }
                            // The same is left by one the client never got and
                            // by one whose first event was not kept in time.
                            (false, false) => Some((
                                RemoteDelivery::Uncertain,
                                "Tendly ended there before it was known whether the client got it",
                            )),
                        });
                    }
                    (worked, failed) = (false, false);
                }
                _ => {}
            }
        }
        match page.older {
            Some(older) => before = Some(older),
            None => return Ok(None),
        }
    }
}

/// Record what became of a run's queued messages that were tried. One that
/// failed gets another id to be sent again under, as the conversation would take
/// it for sent with the one it has. One that may have arrived keeps its id.
fn settle_tried(
    store: &tendly_persistence::Store,
    run: Uuid,
    session: SessionId,
) -> std::result::Result<(), tendly_persistence::DbError> {
    for message in store.remote_messages(run)? {
        if message.delivery == RemoteDelivery::Queued
            && let Some((delivery, why)) = tried(store, session, message.sent_as)?
        {
            // Whoever goes on with the run then has the next message delivered,
            // not this one a second time.
            if delivery == RemoteDelivery::Delivered {
                store.remote_message_was_delivered(run, message.message_id)?;
            } else {
                store.set_remote_delivery(run, message.message_id, delivery, Some(why))?;
            }
        }
    }
    Ok(())
}

/// Give the worker the oldest message it has not had, if it can take one now.
/// `resume` goes on with a run that was interrupted. It is good for this call
/// alone and kept nowhere, so nothing goes on again by it after the next
/// interruption. The caller has the run's turn.
async fn deliver_next(
    state: &AppState,
    run: &RemoteRun,
    resume: bool,
) -> std::result::Result<(), ApiError> {
    let (id, Some(session)) = (run.id, run.session_id) else {
        return Ok(());
    };
    let takes = || matches!(agent_sessions::activity(state, session), "idle" | "stopped");
    if run.state != RemoteRunState::Running || !takes() {
        return Ok(());
    }
    let messages = db(state, move |store| {
        settle_tried(store, id, session)?;
        store.remote_messages(id)
    })
    .await?;
    let Some(next) = messages
        .into_iter()
        .find(|message| message.delivery == RemoteDelivery::Queued)
    else {
        return Ok(());
    };
    // Cut off since they were sent: they wait until told to go on.
    if !resume && standing(state, run).await?.status == "interrupted" {
        return Ok(());
    }
    if !in_its_worktree(state, run).await? {
        return Ok(());
    }
    let (message, text) = (next.message_id, next.text);
    let said = crate::conversations::say_once(state, session, next.sent_as, text.clone()).await;
    let (delivery, error) = match said {
        Ok(()) => (RemoteDelivery::Delivered, None),
        // Something else was first; it is delivered after that.
        Err(_) if !takes() => return Ok(()),
        // An error always means that the client did not get it.
        Err(error) => (RemoteDelivery::Failed, Some(error.message)),
    };
    db(state, move |store| {
        store.set_remote_delivery(id, message, delivery, error.as_deref())
    })
    .await?;
    if delivery == RemoteDelivery::Delivered {
        let from = Ref::uuid(RefKind::Session, session);
        crate::report_asks::answered(state, session, &from, &text).await;
    }
    Ok(())
}

/// Deliver what waited for a turn to end. Called by the scheduler.
pub(crate) async fn deliver_queued(state: &AppState) {
    let waiting = match db(state, |store| store.runs_with_queued_messages()).await {
        Ok(waiting) => waiting,
        Err(error) => {
            tracing::warn!("could not read queued messages of runs: {}", error.message);
            return;
        }
    };
    for id in waiting {
        let _turn = turn(id).await;
        let delivered = async {
            match db(state, move |store| store.remote_run(id)).await? {
                Some(run) => deliver_next(state, &run, false).await,
                None => Ok(()),
            }
        };
        if let Err(error) = delivered.await {
            tracing::warn!(run = %id, "could not deliver a run's message: {}", error.message);
        }
    }
}

// ---- The end of a run.

async fn cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let id = run_id(id)?;
    through(async move {
        let _turn = turn(id).await;
        let run = own_run(&state, &peer, id).await?;
        // Recorded first: whatever happens next, nothing goes on with it.
        db(&state, move |store| store.cancel_remote_run(id)).await?;
        if let Some(session) = run.session_id {
            stop(&state, session).await?;
        }
        crate::scheduler::wake();
        let run = own_run(&state, &peer, id).await?;
        Ok(Json(view(&state, &run).await?))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcknowledgeInput {
    /// The last report the other machine has; 0 when there was none.
    #[serde(default)]
    report_cursor: i64,
    /// The commit it has as the result.
    head: Option<String>,
}

/// Whether the machine a run belongs to can still confirm it, or it is not
/// known that it cannot.
fn awaited(state: &AppState, run: &RemoteRun) -> bool {
    run.cleaned_at.is_none() && (state.peers.unread() || state.peers.get(run.peer_id).is_some())
}

/// Whether a run's worktree is to be left alone: the other machine has not
/// confirmed the result, and still can.
pub(crate) async fn keeps(state: &AppState, path: &str) -> std::result::Result<bool, ApiError> {
    let runs = db(state, |store| store.uncleaned_remote_runs()).await?;
    Ok(runs
        .iter()
        .any(|run| run.worktree.as_deref() == Some(path) && awaited(state, run)))
}

/// Refuse to take away by hand the worktree of a run whose result was not
/// confirmed. Call it with `operations` held.
pub(crate) async fn refuse_kept_worktree(
    state: &AppState,
    path: &str,
) -> std::result::Result<(), ApiError> {
    let runs = db(state, |store| store.uncleaned_remote_runs()).await?;
    match runs
        .iter()
        .find(|run| run.worktree.as_deref() == Some(path) && awaited(state, run))
    {
        Some(run) => Err(not_fetched(state, run, "worktree")),
        None => Ok(()),
    }
}

/// The same for the branch a run works on, which goes with its worktree.
pub(crate) async fn refuse_kept_branch(
    state: &AppState,
    repo: &FsPath,
    branch: &str,
) -> std::result::Result<(), ApiError> {
    let runs = db(state, |store| store.uncleaned_remote_runs()).await?;
    for run in runs {
        if branch_of(run.id) == branch
            && awaited(state, &run)
            && crate::remote_dispatch::same_repository(state, run.workspace_id, repo).await?
        {
            return Err(not_fetched(state, &run, "branch"));
        }
    }
    Ok(())
}

fn not_fetched(state: &AppState, run: &RemoteRun, what: &str) -> ApiError {
    let name = state.peers.name_of(run.peer_id);
    let name = name.unwrap_or_else(|| "another machine".to_owned());
    ApiError::conflict(format!(
        "This {what} belongs to a ticket from {name}, which has not taken the result yet. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up."
    ))
}

/// Whether a session's run still waits to be confirmed by a machine that can.
pub(crate) async fn keeps_session(
    state: &AppState,
    session: SessionId,
) -> std::result::Result<bool, ApiError> {
    let run = db(state, move |store| store.remote_run_of_session(session)).await?;
    Ok(run.is_some_and(|run| awaited(state, &run)))
}

/// The other machine has everything: delete what the run left here. What
/// cannot be deleted safely stays, and the answer says why; the same call may
/// be made again.
async fn acknowledge(
    State(state): State<AppState>,
    headers: HeaderMap,
    id: std::result::Result<Path<Uuid>, PathRejection>,
    input: std::result::Result<Json<AcknowledgeInput>, JsonRejection>,
) -> Result<Json<Value>> {
    let peer = asking(&state, &headers)?;
    let (id, input) = (run_id(id)?, body(input)?);
    if let Some(head) = &input.head {
        ticket_bundle::checked_oid(head).map_err(not_ids)?;
    }
    through(async move {
        let _turn = turn(id).await;
        let run = own_run(&state, &peer, id).await?;
        if run.cleaned_at.is_some() {
            return Ok(Json(cleaned(id, None)));
        }
        let now = standing(&state, &run).await?;
        if Starting::has(id) || now.active() || now.status == "interrupted" {
            return Err(Refusal::conflict(
                "not_finished",
                "This run is not finished; cancel it first",
            )
            .with(json!({ "status": now.status })));
        }
        if let Some(session) = run.session_id {
            let last = db(&state, move |store| store.reports(session, 1)).await?;
            if let Some(last) = last.last().filter(|last| last.id > input.report_cursor) {
                return Err(Refusal::conflict(
                    "not_final",
                    "There are reports of this run your machine has not fetched",
                )
                .with(json!({ "last_report_id": last.id })));
            }
        }
        let remains = Remains::of(&state, &run).await?;
        let head = remains.head().await?;
        if head.is_some() && head != input.head && head.as_deref() != Some(&run.base_commit) {
            return Err(Refusal::conflict(
                "not_final",
                "The run ends at another commit than the one your machine says it has",
            )
            .with(json!({ "head": head })));
        }
        let cursor = input.report_cursor;
        db(&state, move |store| {
            store.acknowledge_remote_run(id, cursor)
        })
        .await?;
        if let Some(session) = run.session_id {
            stop(&state, session).await?;
        }
        if let Some(kept) = remains.clean(&state, &run, head.as_deref()).await? {
            return Ok(Json(cleaned(id, Some(kept))));
        }
        db(&state, move |store| store.remote_run_cleaned(id)).await?;
        Ok(Json(cleaned(id, None)))
    })
    .await
}

/// Stop, on a task of its own, what machines no longer paired with this one left
/// running here: nobody can follow, confirm or cancel those runs any more. Their
/// clients end, which withdraws what they ask and frees their places. Nothing is
/// deleted, confirmed or not: that is the person's here to do, and nothing
/// refuses it any more. Done when a pairing ends or is replaced, and after a
/// restart.
pub(crate) fn left_behind(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move { put_away_left_behind(&state).await });
}

async fn put_away_left_behind(state: &AppState) {
    if state.peers.unread() {
        tracing::warn!(
            "the paired machines could not be read, so the runs of other machines stay as they are"
        );
        return;
    }
    let runs = match db(state, |store| store.uncleaned_remote_runs()).await {
        Ok(runs) => runs,
        Err(error) => {
            tracing::warn!("could not read what runs are left: {}", error.message);
            return;
        }
    };
    for run in runs {
        if state.peers.get(run.peer_id).is_none()
            && let Err(error) = put_away(state, run.id).await
        {
            tracing::warn!(run = %run.id, "a run of an unpaired machine was not stopped: {}", error.message);
        }
    }
}

async fn put_away(state: &AppState, id: Uuid) -> std::result::Result<(), ApiError> {
    let _turn = turn(id).await;
    let run = db(state, move |store| store.remote_run(id)).await?;
    // Once only: the person may go on with its session afterwards.
    let Some(run) = run.filter(|run| {
        matches!(
            run.state,
            RemoteRunState::Received | RemoteRunState::Starting | RemoteRunState::Running
        )
    }) else {
        return Ok(());
    };
    db(state, move |store| store.cancel_remote_run(id)).await?;
    if let Some(session) = run.session_id {
        stop(state, session).await?;
    }
    tracing::info!(run = %id, "stopped a run of a machine that is not paired any more; its worktree and branch stay");
    crate::scheduler::wake();
    Ok(())
}

fn cleaned(id: Uuid, kept: Option<Kept>) -> Value {
    json!({
        "run_id": id,
        "acknowledged": true,
        "cleaned": kept.is_none(),
        "kept": kept.map(|kept| json!({
            "reason": kept.reason, "message": kept.message, "files": kept.files,
        })),
    })
}

/// Why what a run left is still there.
struct Kept {
    reason: &'static str,
    message: String,
    files: Vec<String>,
}

impl Kept {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            files: Vec::new(),
        }
    }

    fn unknown_worktree() -> Self {
        Self::new(
            "unknown_worktree",
            "A worktree is in the place or on the branch of this run and is not known to be the run's own, so nothing was deleted. The person at that machine can remove it",
        )
    }
}

/// What a run left in the repository: only what was recorded for it, which is
/// its worktree, its branch and its ref.
struct Remains {
    /// Absent when its workspace is gone.
    repo: Option<PathBuf>,
    worktree: Option<String>,
    /// Another worktree is where the run's was, or on its branch, or it cannot
    /// be told that it is the run's: the person's, then.
    unclear: bool,
    /// Its branch and where that is.
    branch: Option<(String, String)>,
}

impl Remains {
    async fn of(state: &AppState, run: &RemoteRun) -> Result<Self> {
        let mut remains = Self {
            repo: crate::root(state, run.workspace_id).await.ok(),
            worktree: run.worktree.clone(),
            unclear: false,
            branch: None,
        };
        let (Some(repo), Some(branch)) = (&remains.repo, &run.branch) else {
            return Ok(remains);
        };
        // By its branch too, as a restart may have come before the path was kept.
        // Neither makes it the run's own.
        remains.worktree = None;
        for tree in workspace_io::git_branches(repo).await?.worktrees {
            let (here, on_it) = (
                Some(&tree.path) == run.worktree.as_ref(),
                tree.branch.as_ref() == Some(branch),
            );
            if !on_it && (tree.main || !here) {
                continue;
            }
            let own = !tree.main
                && if FsPath::new(&tree.path).exists() {
                    is_marked(FsPath::new(&tree.path), run.id).await
                } else {
                    // Only Git's record of it is left.
                    here && on_it
                };
            if own {
                remains.worktree = Some(tree.path);
            } else {
                remains.unclear = true;
            }
        }
        remains.branch = valid_rev(repo, &format!("refs/heads/{branch}"))
            .await
            .ok()
            .map(|tip| (branch.clone(), tip));
        Ok(remains)
    }

    fn directory(&self) -> Option<&FsPath> {
        self.worktree
            .as_deref()
            .map(FsPath::new)
            .filter(|path| path.is_dir())
    }

    /// The commit the work ends at.
    async fn head(&self) -> Result<Option<String>> {
        match self.directory() {
            Some(directory) => Ok(Some(valid_rev(directory, "HEAD").await?)),
            None => Ok(self.branch.as_ref().map(|(_, tip)| tip.clone())),
        }
    }

    /// Delete all of it, or say what keeps it. Nothing is forced.
    async fn clean(
        &self,
        state: &AppState,
        run: &RemoteRun,
        head: Option<&str>,
    ) -> Result<Option<Kept>> {
        let Some(repo) = &self.repo else {
            return Ok(Some(Kept::new(
                "workspace_gone",
                "The workspace this ran in was removed there or its directory cannot be read, so nothing was deleted",
            )));
        };
        if self.unclear {
            return Ok(Some(Kept::unknown_worktree()));
        }
        if let (Some((branch, tip)), Some(head)) = (&self.branch, head) {
            let within = ["merge-base", "--is-ancestor", tip, head];
            if tip != head && git_text(repo, &within).await?.is_none() {
                return Ok(Some(Kept::new(
                    "other_commits",
                    format!("Branch {branch} has commits that are not in the result"),
                )));
            }
        }
        if let Some(path) = &self.worktree {
            // So that nothing starts to work in it meanwhile: sessions start,
            // and move to a worktree, with this lock held.
            let guard = state.operations.lock().await;
            let Ok(_claim) = crate::worktree_cleanup::Claim::take(path) else {
                return Ok(Some(Kept::new(
                    "busy",
                    "The worktree is being cleaned up already; try again in a moment",
                )));
            };
            let others = db(state, |store| store.list_sessions(None))
                .await?
                .iter()
                .filter(|session| {
                    Some(session.id) != run.session_id
                        && session.checkout_path.as_deref() == Some(path)
                })
                .count();
            drop(guard);
            if others > 0 {
                return Ok(Some(Kept::new(
                    "in_use",
                    format!(
                        "{others} other session(s) on that machine use the worktree, so it was not deleted. The person there can move them to another branch or delete them"
                    ),
                )));
            }
            crate::worktree_cleanup::reached("sealing", path);
            let seal = match crate::worktree_cleanup::confirmation(path).await {
                Ok(seal) => seal,
                Err(error) => return Ok(Some(Kept::new("failed", error.message))),
            };
            // Another may have been put there since it was looked for. One put
            // there from here on is not what the seal is of.
            if seal != "missing" && !is_marked(FsPath::new(path), run.id).await {
                return Ok(Some(Kept::unknown_worktree()));
            }
            if let Some(directory) = self.directory() {
                let files = uncommitted(directory).await?;
                if !files.is_empty() {
                    return Ok(Some(Kept {
                        reason: "uncommitted_changes",
                        message: format!(
                            "The worktree has uncommitted changes, so it was not deleted: {}",
                            named(&files)
                        ),
                        files: files.into_iter().take(FILES_NAMED).collect(),
                    }));
                }
                let unseen = crate::worktree_cleanup::unseen(directory).await?;
                for (reason, what, files) in [
                    (
                        "hidden_changes",
                        "files whose changes Git was told not to show",
                        unseen.hidden,
                    ),
                    (
                        "ignored_files",
                        "files Git ignores, which are nowhere else",
                        unseen.ignored,
                    ),
                ] {
                    if !files.is_empty() {
                        return Ok(Some(Kept {
                            reason,
                            message: format!(
                                "The worktree has {what}, so it was not deleted: {}",
                                named(&files)
                            ),
                            files: files.into_iter().take(FILES_NAMED).collect(),
                        }));
                    }
                }
                if let Err(error) = crate::worktree_cleanup::nothing_inside(state, repo, path).await
                {
                    return Ok(Some(Kept::new("in_use", error.message)));
                }
                if valid_rev(directory, "HEAD").await.ok().as_deref() != head {
                    return Ok(Some(Kept::new(
                        "changed",
                        "The worktree moved to another commit meanwhile",
                    )));
                }
            }
            // Only as it was looked at above.
            let removed =
                crate::worktree_cleanup::remove(state, repo, path, false, Some(&seal)).await;
            if let Err(error) = removed {
                return Ok(Some(Kept::new("failed", error.message)));
            }
        }
        if let Some((branch, tip)) = &self.branch
            && let Err(error) = workspace_io::git_branch_delete_at(repo, branch, tip).await
        {
            return Ok(Some(Kept::new("failed", error.message)));
        }
        let reference = ticket_bundle::run_ref(run.id);
        if valid_rev(repo, &reference).await.is_ok()
            && git_text(
                repo,
                &[
                    "update-ref",
                    "--no-deref",
                    "-d",
                    &reference,
                    &run.base_commit,
                ],
            )
            .await?
            .is_none()
        {
            return Ok(Some(Kept::new(
                "failed",
                format!("{reference} could not be deleted"),
            )));
        }
        Ok(None)
    }
}
