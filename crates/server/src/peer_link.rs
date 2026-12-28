//! A connection one machine keeps to another, for the other to use it by.
//!
//! Of two paired machines often only one gets to the other: a laptop listens
//! on itself only, or sits behind a router. That one, the lender, dials the
//! other as for any call, through a channel (`peer_route`), asks there for
//! [`LINK`], and keeps the connection. The borrower then opens streams on it,
//! and each stream is what a connection of its own would be: HTTP/1 and
//! WebSockets, answered by [`peer_route::inside`] with the same keys and
//! grants. HTTP/2 does nothing but tell the streams apart.
//!
//! What comes over a link is never taken for this machine's own: it carries
//! [`OverLink`], and no address it came from.
//!
//! A link is only for a machine that cannot be reached otherwise. The borrower
//! tries that before it takes one, and again every minute while it has one.
use crate::{
    AppState,
    peer_route::{self, Channel, Walk, Within},
    peers::{self, Peer, digest},
};
use axum::{
    Extension,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures_util::future::ready;
use hyper::{body::Incoming, client::conn::http2::SendRequest, upgrade::Upgraded};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use std::{
    collections::{HashMap, VecDeque},
    convert::Infallible,
    net::IpAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::watch,
    task::AbortHandle,
    time::Instant,
};
use uuid::Uuid;

/// Where a machine offers a link, inside a channel only.
pub(crate) const LINK: &str = "/api/peer/link";
/// Sent along with `confirm` by a machine whose person has yet to allow it:
/// no link comes of it, and the other can say what it waits for.
const ASKING: &str = "x-tendly-link";
const PROTOCOL: &str = "tendly-link";
/// What this version says in [`peer_route::CHANNEL_HEADER`]: it keeps links.
/// One that says 1 takes channels only.
pub(crate) const SPEAKS: u64 = 2;
/// The address of a machine reached over its link, where one is needed. It
/// leads nowhere, and is not shown.
pub(crate) const BORROWED: &str = "http://borrowed.invalid/";

/// What a stream holds unread. The link's own must be as much for all of them
/// together, or a few windows that are open and not read stop every other.
const STREAM_WINDOW: u32 = 512 << 10;
const LINK_WINDOW: u32 = STREAM_WINDOW * STREAMS;
const STREAMS: u32 = 128;
const PING: Duration = Duration::from_secs(15);
const PONG: Duration = Duration::from_secs(10);
/// How long a stream may take to open. Nothing was asked on it by then.
const OPEN: Duration = Duration::from_secs(4);
/// How long the other machine may take to say whether it wants a link: it
/// tries this one directly first.
const ANSWER: Duration = Duration::from_secs(15);
/// How often the clock and the network are looked at.
const LOOK: Duration = Duration::from_secs(5);
/// A look that comes this late, by the wall clock, comes after a sleep.
const SLEPT: i64 = 15_000;
/// Asked again after this long: one that reaches this machine by itself, and
/// one too old to know what is asked.
const NOT_NEEDED: Duration = Duration::from_secs(60);
const TOO_OLD: Duration = Duration::from_secs(10 * 60);
/// How often a borrower tries whether it does without.
const DIRECT: Duration = Duration::from_secs(60);
/// How many times one pairing may ask for a link within [`ASKS_WITHIN`].
const ASKS: usize = 3;
const ASKS_WITHIN: Duration = Duration::from_secs(10);
/// How long ago a machine may have called for it to count as running.
const HEARD: Duration = Duration::from_secs(5 * 60);

/// On every request that came over a link.
#[derive(Clone, Copy)]
pub(crate) struct OverLink;

// ---- What is known of each pairing's link, while running.

#[derive(Default)]
pub(crate) struct Standing {
    kept: Mutex<HashMap<Uuid, Kept>>,
    stirred: watch::Sender<()>,
}

#[derive(Default)]
struct Kept {
    /// This machine's connection there, which it lends.
    lent: Option<AbortHandle>,
    /// That machine's connection here.
    borrowed: Option<Arc<Borrowed>>,
    /// There was one since this server started.
    was_borrowed: bool,
    /// It said that its person has yet to allow this.
    waiting: bool,
    /// It answered as a version without links.
    lacks: bool,
    /// What it last said it speaks, and when.
    heard: Option<(u64, Instant)>,
    asked: VecDeque<Instant>,
    /// Being removed here: its link carries the word of that yet.
    parting: bool,
}

impl Standing {
    fn with<T>(&self, id: Uuid, act: impl FnOnce(&mut Kept) -> T) -> T {
        act(self.kept.lock().expect("links").entry(id).or_default())
    }
    fn of<T>(&self, id: Uuid, read: impl FnOnce(&Kept) -> T) -> Option<T> {
        self.kept.lock().expect("links").get(&id).map(read)
    }
    /// Have every link looked at again: what a pairing is has changed.
    pub(crate) fn stir(&self) {
        self.stirred.send_replace(());
    }
    pub(crate) fn borrowed(&self, id: Uuid) -> Option<Arc<Borrowed>> {
        self.of(id, |kept| kept.borrowed.clone()).flatten()
    }
    pub(crate) fn was_borrowed(&self, id: Uuid) -> bool {
        self.of(id, |kept| kept.was_borrowed).unwrap_or(false)
    }
    pub(crate) fn waiting(&self, id: Uuid) -> bool {
        self.of(id, |kept| kept.waiting).unwrap_or(false)
    }
    pub(crate) fn lacks(&self, id: Uuid) -> bool {
        self.of(id, |kept| kept.lacks).unwrap_or(false)
    }
    /// It says by now that it keeps links: one taken for too old is asked again
    /// at once, not when its time comes.
    pub(crate) fn updated(&self, id: Uuid) {
        if self.lacks(id) {
            self.with(id, |kept| kept.lacks = false);
            self.stir();
        }
    }
    /// Whether it called as a version without links; `lately`, just now.
    pub(crate) fn older(&self, id: Uuid, lately: bool) -> bool {
        self.of(id, |kept| {
            kept.heard
                .is_some_and(|(speaks, at)| speaks < SPEAKS && (!lately || at.elapsed() < HEARD))
        })
        .unwrap_or(false)
    }
    pub(crate) fn hear(&self, id: Uuid, headers: &HeaderMap) {
        let said = headers
            .get(peer_route::CHANNEL_HEADER)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .unwrap_or(0);
        self.with(id, |kept| kept.heard = Some((said, Instant::now())));
    }
    /// End what this machine lends, and all that is under way on it.
    pub(crate) fn cut_lent(&self, id: Uuid) {
        if let Some(cut) = self.of(id, |kept| kept.lent.clone()).flatten() {
            cut.abort();
        }
    }
    pub(crate) fn cut_borrowed(&self, id: Uuid) {
        let mut kept = self.kept.lock().expect("links");
        if let Some(link) = kept.get_mut(&id).and_then(|kept| kept.borrowed.take()) {
            link.cut.abort();
        }
    }
    /// The next removal of this machine leaves its link until [`Self::forget`].
    pub(crate) fn part(&self, id: Uuid) {
        self.with(id, |kept| kept.parting = true);
    }
    /// It is not paired any more.
    pub(crate) fn gone(&self, id: Uuid) {
        self.cut_lent(id);
        if self.of(id, |kept| kept.parting) != Some(true) {
            self.forget(id);
        }
    }
    pub(crate) fn forget(&self, id: Uuid) {
        self.cut_lent(id);
        self.cut_borrowed(id);
        self.kept.lock().expect("links").remove(&id);
    }
    fn may_ask(&self, id: Uuid) -> bool {
        self.with(id, |kept| {
            kept.asked.retain(|at| at.elapsed() < ASKS_WITHIN);
            let may = kept.asked.len() < ASKS;
            if may {
                kept.asked.push_back(Instant::now());
            }
            may
        })
    }
    /// Take a link into use, in place of the one there was.
    fn borrow(&self, id: Uuid, link: Arc<Borrowed>) {
        let last = self.with(id, |kept| {
            kept.was_borrowed = true;
            kept.waiting = false;
            kept.borrowed.replace(link)
        });
        if let Some(last) = last {
            last.cut.abort();
        }
    }
    fn give_up(&self, id: Uuid, link: &Arc<Borrowed>) {
        if let Some(kept) = self.kept.lock().expect("links").get_mut(&id)
            && kept
                .borrowed
                .as_ref()
                .is_some_and(|it| Arc::ptr_eq(it, link))
        {
            kept.borrowed = None;
        }
        link.cut.abort();
    }
}

// ---- The borrower: the machine that was dialled.

/// Another machine's connection, to call it by.
pub(crate) struct Borrowed {
    caller: SendRequest<Body>,
    /// Ends the task that moves its bytes. Nothing less ends what is under way.
    cut: AbortHandle,
    /// The machine is reached by itself now: what is open here goes on, and
    /// nothing new is, unless that fails.
    retired: AtomicBool,
    /// Held once more by each open stream.
    open: Arc<()>,
}

impl Borrowed {
    pub(crate) fn retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }
    fn retire(&self, retired: bool) {
        self.retired.store(retired, Ordering::SeqCst);
    }
    /// Use it again after all.
    pub(crate) fn recall(&self) {
        self.retire(false);
    }
    fn idle(&self) -> bool {
        Arc::strong_count(&self.open) == 1
    }
    /// Open a stream. That it did not open means nothing was asked there.
    pub(crate) async fn open(&self) -> std::result::Result<Stream, String> {
        let open = self.open.clone();
        let mut caller = self.caller.clone();
        let opening = async {
            let request = axum::http::Request::builder()
                .method(Method::CONNECT)
                .uri("tendly:1")
                .body(Body::empty())
                .map_err(|error| error.to_string())?;
            let answer = caller.send_request(request).await;
            let answer = answer.map_err(|error| error.to_string())?;
            if answer.status() != StatusCode::OK {
                return Err(format!("it answered {}", answer.status()));
            }
            let line = hyper::upgrade::on(answer).await;
            line.map_err(|error| error.to_string())
        };
        let opened = match tokio::time::timeout(OPEN, opening).await {
            Ok(opened) => opened,
            Err(_) => Err("it did not answer in time".into()),
        };
        match opened {
            Ok(line) => Ok(Stream {
                line: TokioIo::new(line),
                _open: open,
            }),
            Err(why) => Err(format!(
                "the connection it keeps to this machine does not answer: {why}"
            )),
        }
    }
}

/// One stream of a link: a connection to the machine that lends it.
pub(crate) struct Stream {
    line: TokioIo<Upgraded>,
    _open: Arc<()>,
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.line).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.line).poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.line).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.line).poll_shutdown(cx)
    }
}

fn refused(status: StatusCode, why: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": why }))).into_response()
}

/// Where another machine offers its connection. 409 when there is no use for
/// one, or none yet.
pub(crate) async fn link(
    State(state): State<AppState>,
    within: Option<Extension<Within>>,
    mut request: Request,
) -> Response {
    let headers = request.headers();
    let is = |name: &str, value: &str| headers.get(name).is_some_and(|said| said == value);
    let peer = within
        .as_ref()
        .and_then(|Extension(within)| state.peers.get(within.peer));
    let (Some(Extension(within)), Some(peer), true) = (within, peer, is("upgrade", PROTOCOL))
    else {
        return refused(
            StatusCode::BAD_REQUEST,
            "A link is offered in a channel only",
        );
    };
    let standing = state.peers.standing();
    if !standing.may_ask(peer.id) {
        return refused(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many links in a short time",
        );
    }
    let waiting = is(ASKING, "confirm");
    peer_route::consider_header(&state, &peer, headers);
    // It would not ask had it one that works.
    standing.cut_borrowed(peer.id);
    let direct = Box::pin(peers::reaches(&state, &peer)).await;
    standing.with(peer.id, |kept| kept.waiting = waiting && !direct);
    if direct || waiting {
        return refused(StatusCode::CONFLICT, "No link is needed now");
    }
    let line = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        if let Ok(line) = line.await {
            borrow(state, peer, line, within.cut).await;
        }
    });
    (
        StatusCode::SWITCHING_PROTOCOLS,
        [(header::CONNECTION, "upgrade"), (header::UPGRADE, PROTOCOL)],
    )
        .into_response()
}

/// Use a link until it ends or there is no more need for it.
async fn borrow(state: AppState, peer: Peer, line: Upgraded, cut: AbortHandle) {
    let shaken = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .keep_alive_interval(PING)
        .keep_alive_timeout(PONG)
        .keep_alive_while_idle(true)
        .initial_stream_window_size(STREAM_WINDOW)
        .initial_connection_window_size(LINK_WINDOW)
        .handshake(line)
        .await;
    let Ok((caller, connection)) = shaken else {
        return cut.abort();
    };
    let mut connection = tokio::spawn(connection);
    let link = Arc::new(Borrowed {
        caller,
        cut,
        retired: false.into(),
        open: Arc::default(),
    });
    let standing = state.peers.standing();
    standing.borrow(peer.id, link.clone());
    let paired = || {
        let now = state.peers.get(peer.id);
        now.is_some_and(|now| now.same_keys(&peer))
    };
    // From here on, a change of the pairing ends it by itself.
    if paired() {
        tracing::info!(peer = %peer.name, "reached by the connection it keeps to this machine");
        // The first look comes soon: an address it only just told of may have
        // proved itself by then.
        let mut wait = LOOK;
        loop {
            tokio::select! {
                _ = &mut connection => break,
                () = tokio::time::sleep(wait) => {}
            }
            if link.retired() {
                if link.idle() {
                    break;
                }
            } else if Box::pin(peers::reaches(&state, &peer)).await {
                tracing::info!(peer = %peer.name, "reached directly again");
                link.retire(true);
            }
            wait = if link.retired() { LOOK } else { DIRECT };
        }
    }
    standing.give_up(peer.id, &link);
    connection.abort();
    tracing::info!(peer = %peer.name, "the connection it kept to this machine ended");
}

// ---- The lender: the machine that dials.

/// Keep a link to every paired machine that needs one.
pub(crate) fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut stirred = state.peers.standing().stirred.subscribe();
        let mut running: HashMap<Uuid, tokio::task::JoinHandle<()>> = HashMap::new();
        loop {
            running.retain(|_, keeping| !keeping.is_finished());
            for peer in state.peers.list() {
                running
                    .entry(peer.id)
                    .or_insert_with(|| tokio::spawn(keep(state.clone(), peer.id)));
            }
            if stirred.changed().await.is_err() {
                return;
            }
        }
    });
}

/// 1, 2, 4 … 60 seconds between tries, each shortened by up to half at random,
/// so that machines that lost one another together do not all call at once.
#[derive(Default)]
struct Backoff(u32);

impl Backoff {
    fn next(&mut self, random: f64) -> Duration {
        let whole = 2u64.pow(self.0.min(6)).min(60);
        self.0 += 1;
        Duration::from_secs_f64(whole as f64 * (1.0 - random.clamp(0.0, 1.0) / 2.0))
    }
    /// One that held for a minute was a good one.
    fn held(&mut self, held: Duration) {
        if held >= Duration::from_secs(60) {
            self.0 = 0;
        }
    }
}

fn random() -> f64 {
    f64::from(Uuid::new_v4().as_bytes()[0]) / 255.0
}

/// Notices that this machine slept, or is on another network than before.
struct Lookout {
    bases: Vec<String>,
    from: Vec<Option<IpAddr>>,
    at: i64,
}

fn wall() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// This machine's own address toward each of `bases`; for a name, the one it
/// goes out from at all.
fn footing(bases: &[String]) -> Vec<Option<IpAddr>> {
    let out = || peer_route::local_ip(IpAddr::from([192, 0, 2, 1]));
    bases
        .iter()
        .map(|base| peer_route::network_toward(base).or_else(out))
        .collect()
}

impl Lookout {
    fn new(bases: Vec<String>, now: i64) -> Self {
        Self {
            from: footing(&bases),
            bases,
            at: now,
        }
    }
    fn moved(&mut self, now: i64) -> bool {
        let slept = now - self.at > SLEPT;
        self.at = now;
        slept || footing(&self.bases) != self.from
    }
}

pub(crate) enum Asked {
    /// It took the connection, which the handle ends.
    Lent {
        line: Upgraded,
        cut: AbortHandle,
        base: String,
    },
    /// It has no use for one, or this machine may not lend yet.
    NotNeeded,
    TooOld,
    /// It was not reached, or did not say.
    Failed,
}

/// Keep one machine's link for as long as it is paired.
async fn keep(state: AppState, id: Uuid) {
    let mut tries = Backoff::default();
    loop {
        // Before the pairing is read, so that no change is missed.
        let mut stirred = state.peers.standing().stirred.subscribe();
        let Some(peer) = state.peers.get(id) else {
            return;
        };
        let wait = match Box::pin(ask(&state, &peer)).await {
            Asked::Lent { line, cut, base } => {
                let since = Instant::now();
                if hold(&state, &peer, line, cut, base).await {
                    tries = Backoff::default();
                    continue;
                }
                tries.held(since.elapsed());
                tries.next(random())
            }
            Asked::NotNeeded => NOT_NEEDED,
            Asked::TooOld => TOO_OLD,
            Asked::Failed => tries.next(random()),
        };
        if rest(&state, &peer, wait, &mut stirred).await {
            tries = Backoff::default();
        }
    }
}

/// Wait to ask again. `true` when something changed before the time was over.
async fn rest(
    state: &AppState,
    peer: &Peer,
    wait: Duration,
    stirred: &mut watch::Receiver<()>,
) -> bool {
    let until = Instant::now() + wait;
    let lacked = state.peers.standing().lacks(peer.id);
    let mut lookout = Lookout::new(peer.addresses(), wall());
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return false,
            () = tokio::time::sleep(LOOK) => {
                if lookout.moved(wall()) {
                    return true;
                }
            }
            _ = stirred.changed() => {
                let now = state.peers.get(peer.id);
                let updated = lacked && !state.peers.standing().lacks(peer.id);
                if updated || now.is_none_or(|now| now.stance() != peer.stance()) {
                    return true;
                }
            }
        }
    }
}

/// Offer `peer` a link, at the first of its addresses that takes the question.
pub(crate) async fn ask(state: &AppState, peer: &Peer) -> Asked {
    let confirm = state.peers.must_confirm(peer);
    let lacks = |lacks| {
        let standing = state.peers.standing();
        standing.with(peer.id, |kept| kept.lacks = lacks);
    };
    let mut walk = Walk::direct(state, peer);
    while let Some(mut route) = walk.next().await {
        let channel = match route.channel.take() {
            Some(channel) => channel,
            // A certificate says who answers there, and a proxy still reads
            // along: a link goes through a channel all the same.
            None if route.base.starts_with("https://") => {
                match Channel::over_tls(&route.base, &digest(&route.secret)).await {
                    Some(channel) => channel,
                    None => continue,
                }
            }
            None => {
                lacks(true);
                return Asked::TooOld;
            }
        };
        let asking = offer(channel, &route.base, &route.secret, confirm);
        let answer = match tokio::time::timeout(ANSWER, asking).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(why)) => {
                tracing::debug!(peer = %peer.name, %why, "a link was not taken");
                continue;
            }
            Err(_) => continue,
        };
        lacks(matches!(answer, Asked::TooOld));
        return answer;
    }
    Asked::Failed
}

async fn offer(
    channel: Channel,
    base: &str,
    secret: &str,
    confirm: bool,
) -> std::result::Result<Asked, String> {
    fn told(error: impl std::fmt::Display) -> String {
        error.to_string()
    }
    let (line, cut) = channel.line().ok_or("it is on a link already")?;
    let (mut caller, connection) = hyper::client::conn::http1::handshake(TokioIo::new(line))
        .await
        .map_err(told)?;
    tokio::spawn(connection.with_upgrades());
    let host = base.parse::<Uri>().map_err(told)?;
    let host = host.authority().ok_or("its address has no host")?;
    let mut request = axum::http::Request::builder()
        .uri(LINK)
        .header(header::HOST, host.as_str())
        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
        .header("x-tendly-client", "peer")
        .header(peer_route::CHANNEL_HEADER, SPEAKS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, PROTOCOL);
    if confirm {
        request = request.header(ASKING, "confirm");
    }
    let request = request.body(Body::empty()).map_err(told)?;
    let answer = caller.send_request(request).await.map_err(told)?;
    match answer.status() {
        StatusCode::SWITCHING_PROTOCOLS => Ok(Asked::Lent {
            line: hyper::upgrade::on(answer).await.map_err(told)?,
            cut,
            base: base.to_owned(),
        }),
        StatusCode::NOT_FOUND => Ok(Asked::TooOld),
        StatusCode::CONFLICT => Ok(Asked::NotNeeded),
        status => Err(format!("it answered {status}")),
    }
}

/// Lend a connection until it ends. `true` when this machine ended it, having
/// slept or changed networks: the next is dialled at once.
async fn hold(
    state: &AppState,
    peer: &Peer,
    line: Upgraded,
    cut: AbortHandle,
    base: String,
) -> bool {
    let standing = state.peers.standing();
    standing.with(peer.id, |kept| kept.lent = Some(cut.clone()));
    // What changed while it was made; what changes from here on ends it.
    let may = state
        .peers
        .get(peer.id)
        .is_some_and(|now| now.same_keys(peer) && !state.peers.must_confirm(&now));
    let mut moved = false;
    if may {
        tracing::info!(peer = %peer.name, "keeping a connection there for it to reach this machine by");
        let mut lending = std::pin::pin!(lend(state.clone(), peer.id, line));
        let mut lookout = Lookout::new(vec![base], wall());
        loop {
            tokio::select! {
                () = &mut lending => break,
                () = tokio::time::sleep(LOOK) => {
                    if lookout.moved(wall()) {
                        moved = true;
                        break;
                    }
                }
            }
        }
        tracing::info!(peer = %peer.name, "the connection kept there ended");
    }
    cut.abort();
    // Not `with`: a machine that is gone is not to be kept again.
    if let Some(kept) = standing.kept.lock().expect("links").get_mut(&peer.id) {
        kept.lent = None;
    }
    moved
}

/// Answer what `peer` asks on the streams it opens.
async fn lend(state: AppState, peer: Uuid, line: Upgraded) {
    let streams = hyper::service::service_fn(move |request: axum::http::Request<Incoming>| {
        let mut answer = Response::new(Body::empty());
        if request.method() == Method::CONNECT {
            let state = state.clone();
            tokio::spawn(async move {
                if let Ok(stream) = hyper::upgrade::on(request).await {
                    answer_on(state, peer, stream).await;
                }
            });
        } else {
            *answer.status_mut() = StatusCode::NOT_FOUND;
        }
        ready(Ok::<_, Infallible>(answer))
    });
    let served = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .keep_alive_interval(PING)
        .keep_alive_timeout(PONG)
        .initial_stream_window_size(STREAM_WINDOW)
        .initial_connection_window_size(LINK_WINDOW)
        .max_concurrent_streams(STREAMS)
        .serve_connection(line, streams)
        .await;
    if let Err(error) = served {
        tracing::debug!(%error, "a link broke");
    }
}

/// One stream, as a channel is served, and marked as what it is.
async fn answer_on(state: AppState, peer: Uuid, stream: Upgraded) {
    let app = state.peers.app(&state);
    // The other machine has no address for this one to name. It says nothing
    // of who asks: the guard's check of it is about pages.
    let host = state.security.local_url();
    let host = HeaderValue::from_str(host.trim_start_matches("http://"));
    let inside = hyper::service::service_fn(move |request: axum::http::Request<Incoming>| {
        let (state, app) = (state.clone(), app.clone());
        let mut request: Request = request.map(Body::new);
        if let Ok(host) = &host {
            request.headers_mut().insert(header::HOST, host.clone());
        }
        request.extensions_mut().insert(OverLink);
        async move { peer_route::inside(&state, peer, app, request).await }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(stream, inside)
        .with_upgrades()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_tried_again_less_and_less_often_until_one_held() {
        let mut tries = Backoff::default();
        let mut longest = || tries.next(0.0).as_secs();
        let waits: Vec<u64> = (0..9).map(|_| longest()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(tries.next(1.0), Duration::from_secs(30), "at random");
        tries.held(Duration::from_secs(59));
        assert_eq!(tries.next(0.0).as_secs(), 60);
        tries.held(Duration::from_secs(60));
        assert_eq!(tries.next(0.0).as_secs(), 1);
        assert!((0..50).all(|_| (0.0..=1.0).contains(&random())));
    }

    #[test]
    fn a_sleep_or_another_network_is_noticed_at_the_next_look() {
        let mut lookout = Lookout::new(vec!["http://127.0.0.1:1/".into()], 1_000);
        assert!(!lookout.moved(6_000));
        assert!(!lookout.moved(11_500), "a late look is no sleep");
        assert!(lookout.moved(3_600_000));
        assert!(!lookout.moved(3_605_000), "told once");
        assert!(!lookout.moved(3_600_000), "a clock set back is none");
        lookout.from = vec![Some(IpAddr::from([192, 168, 7, 7]))];
        assert!(lookout.moved(3_605_000));
    }

    #[test]
    fn the_window_of_a_link_holds_those_of_all_its_streams() {
        assert_eq!((STREAM_WINDOW, LINK_WINDOW), (512 * 1024, 64 * 1024 * 1024));
        const { assert!(LINK_WINDOW / STREAM_WINDOW >= STREAMS) };
    }
}
