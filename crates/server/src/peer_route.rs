//! How a paired machine is reached: its address on this network when that is
//! really it, its Tailscale or public address otherwise.
//!
//! A LAN address is plain HTTP and says nothing about who answers there: on
//! another network the same address is a stranger's. So every call to one goes
//! through a connection of its own ([`Channel`]) on which both machines have
//! first shown that they hold the pairing, and which is encrypted from there
//! on. There is no proof that holds for the next connection, and nothing on
//! the network that could be used again.
//!
//! Both sides of a pairing know the SHA-256 of the key one presents to the
//! other: the caller holds the key, the called keeps its hash. That is the
//! pre-shared key of a Noise handshake (`NNpsk0`), carried as the messages of
//! a WebSocket at [`CHANNEL`]; HTTP is then spoken inside. Whoever passes it
//! on, a forwarded port or someone in between, passes on what they can
//! neither read nor change.
//!
//! An older version cannot do this. That it is one is never concluded from a
//! handshake that failed, which anyone can bring about: only from the machine
//! itself, when it pairs or calls here with its key ([`Peer::old`]).
use crate::{
    AppState,
    peers::{Peer, digest, not_connected},
};
use axum::{
    Extension, Router,
    body::{Body, Bytes},
    extract::{
        ConnectInfo, Request, State,
        connect_info::IntoMakeServiceWithConnectInfo,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures_util::{Sink, SinkExt, Stream, StreamExt, future::ready};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use snow::{HandshakeState, StatelessTransportState};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    net::TcpStream,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{self, client::IntoClientRequest},
};
use tower::ServiceExt;
use uuid::Uuid;

/// How long an address that failed is left alone while there is another.
const RETRY: Duration = Duration::from_secs(30);
/// How long a handshake may take where there is another address to use instead.
const PROOF: Duration = Duration::from_millis(1200);
/// And where there is none.
const PROOF_ONLY: Duration = Duration::from_secs(4);
/// Where a paired machine opens a channel.
pub(crate) const CHANNEL: &str = "/api/peer/channel";
/// Sent with every call to another machine, as its answer to `pair` has
/// `channel`: this version takes channels. An older one says neither.
pub(crate) const CHANNEL_HEADER: &str = "X-Tendly-Channel";
const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"tendly-peer-1";
/// The longest message of a channel, which is Noise's own limit.
const MESSAGE: usize = 65535;
/// How much is put in one.
const CHUNK: usize = 32 * 1024;
/// The header a caller names its own LAN address in; empty when it has none.
/// Only a hint: the address is kept once the machine there has proved itself.
pub(crate) const LAN_HEADER: &str = "X-Tendly-Lan";

/// The app as it is served, for what comes through a channel.
#[derive(Clone)]
pub(crate) struct Served(Router);

/// The app, told who is at the other end, and itself where a channel opens.
pub(crate) fn listening(app: Router) -> IntoMakeServiceWithConnectInfo<Router, SocketAddr> {
    let served = Served(app.clone());
    app.layer(axum::middleware::map_request(
        move |mut request: Request| {
            if request.uri().path() == CHANNEL {
                request.extensions_mut().insert(served.clone());
            }
            ready(request)
        },
    ))
    .into_make_service_with_connect_info::<SocketAddr>()
}

/// Whether an address is one of a private network, other than Tailscale's.
pub(crate) fn is_lan(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => (ip.segments()[0] & 0xfe00) == 0xfc00 && !is_tailscale(ip.into()),
    }
}

fn is_tailscale(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64,
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

fn literal(url: &url::Url) -> Option<IpAddr> {
    match url.host()? {
        url::Host::Ipv4(ip) => Some(ip.into()),
        url::Host::Ipv6(ip) => Some(ip.into()),
        url::Host::Domain(_) => None,
    }
}

/// The LAN address a URL names, if it names one.
pub(crate) fn lan_ip(raw: &str) -> Option<IpAddr> {
    literal(&url::Url::parse(raw).ok()?).filter(|ip| is_lan(*ip))
}

/// The LAN address a URL leads to, looking a name up.
pub(crate) async fn near(url: &url::Url) -> Option<IpAddr> {
    if let Some(ip) = literal(url) {
        return is_lan(ip).then_some(ip);
    }
    let host = (url.host_str()?, url.port_or_known_default()?);
    tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host(host))
        .await
        .ok()?
        .ok()?
        .map(|address| address.ip())
        .find(|ip| is_lan(*ip))
}

/// This machine's own address on the way to another: what the system would
/// send from. Nothing is sent.
pub(crate) fn local_ip(to: IpAddr) -> Option<IpAddr> {
    let any: SocketAddr = if to.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        ([0u16; 8], 0).into()
    };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect((to, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Interfaces of tunnels, containers and virtual machines on this one: another
/// machine on the network reaches none of their addresses.
const VIRTUAL: [&str; 23] = [
    "docker",
    "podman",
    "lxc",
    "lxd",
    "bridge",
    "veth",
    "virbr",
    "vmnet",
    "vboxnet",
    "vmware",
    "virtualbox",
    "cni",
    "flannel",
    "utun",
    "tun",
    "tap",
    "wg",
    "tailscale",
    "ppp",
    "ipsec",
    "nordlynx",
    "zt",
    "zerotier",
];

/// Whether an interface of this name is one of those.
fn is_virtual(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // Windows: an external Hyper-V switch is where this machine's LAN address
    // is; the switches Hyper-V, WSL and Docker make for themselves are not.
    if let Some(switch) = name.strip_prefix("vethernet (") {
        return ["default switch", "wsl", "dockernat", "nat)"]
            .iter()
            .any(|own| switch.starts_with(own));
    }
    // Docker names a network's bridge `br-` and 12 hex digits; `br-lan` and the
    // like are real ones.
    let docker = name
        .strip_prefix("br-")
        .is_some_and(|id| id.len() == 12 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    docker || VIRTUAL.iter().any(|prefix| name.starts_with(prefix))
}

/// This server's address on the LAN when no other machine there is known yet,
/// as for an invite; `None` when it does not listen on one.
pub(crate) fn listening_lan(security: &crate::security::Security) -> Option<String> {
    if !security.listens_beyond_loopback() {
        return None;
    }
    if !security.bound().is_unspecified() {
        return security.lan_url(security.bound());
    }
    let networks = sysinfo::Networks::new_with_refreshed_list();
    let own = networks.iter().flat_map(|(name, network)| {
        let own = network.ip_networks().iter();
        own.map(move |own| (name.as_str(), own.addr))
    });
    // The way out of this network: documentation addresses, which nobody has.
    let out = local_ip(IpAddr::from([192, 0, 2, 1]));
    security.lan_url(pick_lan(own, out)?)
}

/// Of this machine's own addresses, the one others on the LAN have most likely
/// a way to: the one it goes `out` from, when that is one.
fn pick_lan<'a>(
    own: impl Iterator<Item = (&'a str, IpAddr)>,
    out: Option<IpAddr>,
) -> Option<IpAddr> {
    own.filter(|(name, ip)| is_lan(*ip) && !is_virtual(name))
        .map(|(_, ip)| ip)
        .min_by_key(|ip| (Some(*ip) != out, ip.is_ipv6(), *ip))
}

fn local_toward(base: &str) -> Option<IpAddr> {
    local_ip(literal(&url::Url::parse(base).ok()?)?)
}

/// What an address is, for the page to name.
pub(crate) fn kind(raw: &str) -> &'static str {
    let Ok(url) = url::Url::parse(raw) else {
        return "other";
    };
    match (literal(&url), url.host_str()) {
        (Some(ip), _) if is_tailscale(ip) => "tailnet",
        (Some(ip), _) if is_lan(ip) => "lan",
        (None, Some(host)) if host.to_ascii_lowercase().ends_with(".ts.net") => "tailnet",
        _ => "other",
    }
}

fn plain(base: &str) -> bool {
    base.starts_with("http://")
}

// ---- A channel.

/// The hash of a pairing's key, as the handshake takes it.
fn shared(hash: &str) -> Option<[u8; 32]> {
    let mut key = [0; 32];
    if hash.len() != 64 || !hash.is_ascii() {
        return None;
    }
    for (byte, pair) in key.iter_mut().zip(hash.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

fn noise(hash: &str, asking: bool) -> Option<HandshakeState> {
    let key = shared(hash)?;
    let builder = snow::Builder::new(NOISE.parse().ok()?)
        .prologue(PROLOGUE)
        .ok()?
        .psk(0, &key)
        .ok()?;
    if asking {
        builder.build_initiator().ok()
    } else {
        builder.build_responder().ok()
    }
}

/// A connection both ends proved themselves on. Used for one call.
pub(crate) struct Channel {
    keys: StatelessTransportState,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

/// Why no channel was opened.
enum Closed {
    /// Nothing took the connection, or it went quiet.
    Unreachable(String),
    /// Something answered, and did not take part in the handshake.
    Unproven,
    /// A proxy answered for a Tendly that is not running: 5xx.
    Down,
}

/// Why an address did not do.
struct Miss {
    why: String,
    /// Something answered there that is not the paired machine, or no longer
    /// holds the pairing. Unset when the machine may only be away.
    unproven: bool,
}

impl From<String> for Miss {
    fn from(why: String) -> Self {
        Miss {
            why,
            unproven: false,
        }
    }
}

impl Channel {
    /// Open one to the machine that keeps `hash`, at `base`.
    async fn open(
        base: &str,
        hash: &str,
        limit: Duration,
    ) -> std::result::Result<(Self, Option<IpAddr>), Closed> {
        match tokio::time::timeout(limit, Self::shake(base, hash)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(Closed::Unreachable("it did not answer in time".into())),
        }
    }

    async fn shake(base: &str, hash: &str) -> std::result::Result<(Self, Option<IpAddr>), Closed> {
        let mut noise = noise(hash, true)
            .ok_or_else(|| Closed::Unreachable("its key is not readable".into()))?;
        let address = format!("{}{CHANNEL}", base.trim_end_matches('/')).replacen("http", "ws", 1);
        let mut request = address
            .into_client_request()
            .map_err(|_| Closed::Unproven)?;
        request
            .headers_mut()
            .insert("x-tendly-client", HeaderValue::from_static("peer"));
        let config = tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MESSAGE))
            .max_frame_size(Some(MESSAGE));
        let connected =
            tokio_tungstenite::connect_async_with_config(request, Some(config), true).await;
        let (mut socket, _) = match connected {
            Ok(connected) => connected,
            Err(tungstenite::Error::Io(_)) => {
                return Err(Closed::Unreachable(not_connected(base).await));
            }
            Err(tungstenite::Error::Http(answer)) if answer.status().is_server_error() => {
                return Err(Closed::Down);
            }
            Err(_) => return Err(Closed::Unproven),
        };
        let mut buffer = vec![0; MESSAGE];
        let length = noise
            .write_message(&[], &mut buffer)
            .map_err(|_| Closed::Unproven)?;
        let first = Bytes::copy_from_slice(&buffer[..length]);
        let sent = socket.send(tungstenite::Message::Binary(first)).await;
        sent.map_err(|_| Closed::Unproven)?;
        let Some(Ok(tungstenite::Message::Binary(answer))) = socket.next().await else {
            return Err(Closed::Unproven);
        };
        noise
            .read_message(&answer, &mut buffer)
            .map_err(|_| Closed::Unproven)?;
        let at = match socket.get_ref() {
            MaybeTlsStream::Plain(stream) => stream.peer_addr().ok().map(|at| at.ip()),
            _ => None,
        };
        let keys = noise
            .into_stateless_transport_mode()
            .map_err(|_| Closed::Unproven)?;
        Ok((Self { keys, socket }, at))
    }

    /// The channel as a plain stream of bytes. It ends when that is dropped.
    pub(crate) fn stream(self) -> DuplexStream {
        let (near, far) = tokio::io::duplex(2 * CHUNK);
        let (to, from) = self.socket.split();
        let from = from
            .take_while(|message| ready(matches!(message, Ok(message) if !message.is_close())))
            .filter_map(|message| {
                ready(match message {
                    Ok(tungstenite::Message::Binary(bytes)) => Some(bytes),
                    _ => None,
                })
            });
        let to = to.with(|bytes| {
            ready(Ok::<_, tungstenite::Error>(tungstenite::Message::Binary(
                bytes,
            )))
        });
        tokio::spawn(carry(self.keys, far, to, from));
        near
    }

    /// Make a call through it, in place of a connection of `request`'s own.
    pub(crate) async fn send(
        self,
        request: reqwest::Request,
    ) -> std::result::Result<reqwest::Response, String> {
        let (mut caller, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(self.stream()))
                .await
                .map_err(|error| error.to_string())?;
        tokio::spawn(connection);
        let mut request: axum::http::Request<reqwest::Body> = request
            .try_into()
            .map_err(|error: reqwest::Error| error.to_string())?;
        // As a connection made for the address would have it.
        let host = request.uri().authority().map(|host| host.to_string());
        if let Some(host) = host.and_then(|host| HeaderValue::from_str(&host).ok()) {
            request.headers_mut().insert(header::HOST, host);
        }
        if let Some(path) = request.uri().path_and_query().cloned() {
            *request.uri_mut() = Uri::from(path);
        }
        let answer = caller
            .send_request(request)
            .await
            .map_err(|error| error.to_string())?;
        Ok(answer.map(reqwest::Body::wrap).into())
    }
}

/// Move bytes between a plain stream and the encrypted messages of a channel
/// until either ends. Messages are numbered from nothing on each side, so one
/// given twice, left out or moved does not open, and ends it.
async fn carry<To, From>(keys: StatelessTransportState, plain: DuplexStream, to: To, from: From)
where
    To: Sink<Bytes>,
    From: Stream<Item = Bytes>,
{
    let (mut reading, mut writing) = tokio::io::split(plain);
    let (mut to, mut from) = (std::pin::pin!(to), std::pin::pin!(from));
    let out = async {
        let (mut text, mut sealed) = (vec![0; CHUNK], vec![0; MESSAGE]);
        for number in 0u64.. {
            let Ok(length @ 1..) = reading.read(&mut text).await else {
                break;
            };
            let Ok(length) = keys.write_message(number, &text[..length], &mut sealed) else {
                break;
            };
            let message = Bytes::copy_from_slice(&sealed[..length]);
            if to.send(message).await.is_err() {
                break;
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), to.close()).await;
    };
    let back = async {
        let mut text = vec![0; MESSAGE];
        for number in 0u64.. {
            let Some(message) = from.next().await else {
                break;
            };
            let Ok(length) = keys.read_message(number, &message, &mut text) else {
                break;
            };
            if writing.write_all(&text[..length]).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { _ = out => {}, _ = back => {} }
}

/// Where another machine opens a channel. Anyone may ask; the handshake says
/// who it is, and one that does not hold a pairing's key gets nothing.
pub(crate) async fn channel(
    State(state): State<AppState>,
    served: Option<Extension<Served>>,
    from: Option<Extension<ConnectInfo<SocketAddr>>>,
    via: Option<Extension<crate::security::ViaTailnet>>,
    socket: WebSocketUpgrade,
) -> Response {
    let app = served.map_or_else(
        || state.peers.app(&state),
        |Extension(Served(app))| app.clone(),
    );
    socket
        .max_message_size(MESSAGE)
        .max_frame_size(MESSAGE)
        .on_upgrade(move |socket| async move {
            let shaken = tokio::time::timeout(Duration::from_secs(5), accept(&state, socket)).await;
            let Ok(Some((peer, keys, socket))) = shaken else {
                return;
            };
            let (near, far) = tokio::io::duplex(2 * CHUNK);
            let (to, from_there) = socket.split();
            let from_there = from_there
                .take_while(|message| {
                    ready(matches!(message, Ok(message) if !matches!(message, Message::Close(_))))
                })
                .filter_map(|message| {
                    ready(match message {
                        Ok(Message::Binary(bytes)) => Some(bytes),
                        _ => None,
                    })
                });
            let to = to.with(|bytes| ready(Ok::<_, axum::Error>(Message::Binary(bytes))));
            let inside = hyper::service::service_fn(move |request| {
                let (state, app) = (state.clone(), app.clone());
                let mut request: Request = request_body(request);
                if let Some(Extension(from)) = &from {
                    request.extensions_mut().insert(*from);
                }
                if let Some(Extension(via)) = &via {
                    request.extensions_mut().insert(*via);
                }
                async move { inside(&state, peer, app, request).await }
            });
            let serving = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(near), inside)
                .with_upgrades();
            // `carry` ends once what was answered is on its way.
            let _ = tokio::join!(serving, carry(keys, far, to, from_there));
        })
}

fn request_body(request: axum::http::Request<hyper::body::Incoming>) -> Request {
    request.map(Body::new)
}

async fn accept(
    state: &AppState,
    mut socket: WebSocket,
) -> Option<(Uuid, StatelessTransportState, WebSocket)> {
    let Message::Binary(first) = socket.recv().await?.ok()? else {
        return None;
    };
    let mut buffer = vec![0; MESSAGE];
    // The first message opens only with the key of the pairing it is about.
    let (peer, mut noise) = state.peers.list().into_iter().find_map(|peer| {
        let mut noise = noise(&peer.inbound, false)?;
        noise.read_message(&first, &mut buffer).ok()?;
        Some((peer.id, noise))
    })?;
    let length = noise.write_message(&[], &mut buffer).ok()?;
    let answer = Bytes::copy_from_slice(&buffer[..length]);
    socket.send(Message::Binary(answer)).await.ok()?;
    Some((peer, noise.into_stateless_transport_mode().ok()?, socket))
}

/// A call through the channel `peer` opened: only what is for paired
/// machines, and only with that machine's own key.
async fn inside(
    state: &AppState,
    peer: Uuid,
    app: Router,
    mut request: Request,
) -> std::result::Result<Response, std::convert::Infallible> {
    let path = request.uri().path();
    // Pairing is not for a machine that is paired: it takes who it is from an
    // invite, or from Tailscale, which has not seen what is said in here.
    if !path.starts_with("/api/peer/") || path == CHANNEL || path == "/api/peer/pair" {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    request.headers_mut().remove(crate::peers::TAILSCALE_LOGIN);
    match crate::peers::calling(state, request.headers()) {
        Ok(caller) if caller.id == peer => app.oneshot(request).await,
        Ok(_) => Ok(StatusCode::UNAUTHORIZED.into_response()),
        Err(error) => Ok(error.into_response()),
    }
}

// ---- What is known of each address, while running.

#[derive(Clone)]
enum Seen {
    /// It proved itself there. Each call has it do so again.
    Proved,
    /// The older version it is known to be: it answers, without a channel.
    Older,
    /// Nothing there, or something else.
    Bad,
}

#[derive(Clone)]
struct Line {
    seen: Seen,
    /// By the wall clock, which goes on while the machine sleeps.
    at: i64,
    /// This machine's own address on the way there: another is another network.
    from: Option<IpAddr>,
}

impl Line {
    fn within(&self, age: Duration, from: Option<IpAddr>) -> bool {
        let passed = chrono::Utc::now().timestamp_millis() - self.at;
        self.from == from && (0..age.as_millis() as i64).contains(&passed)
    }
}

#[derive(Default)]
pub(crate) struct Lines {
    seen: Mutex<HashMap<(Uuid, String), Line>>,
    /// The LAN address each machine was last met at.
    near: Mutex<HashMap<Uuid, IpAddr>>,
}

impl Lines {
    fn get(&self, id: Uuid, base: &str) -> Option<Line> {
        let seen = self.seen.lock().expect("peer lines");
        seen.get(&(id, base.to_owned())).cloned()
    }
    fn set(&self, id: Uuid, base: &str, seen: Seen, from: Option<IpAddr>) {
        let at = chrono::Utc::now().timestamp_millis();
        self.seen
            .lock()
            .expect("peer lines")
            .insert((id, base.to_owned()), Line { seen, at, from });
    }
    pub(crate) fn met(&self, id: Uuid, ip: IpAddr) {
        self.near.lock().expect("peers met").insert(id, ip);
    }
    /// Whether `base`, by a name, is where a machine was met on a LAN.
    pub(crate) fn met_at(&self, id: Uuid, base: &str) -> bool {
        plain(base)
            && url::Url::parse(base).is_ok_and(|url| literal(&url).is_none())
            && self.near.lock().expect("peers met").contains_key(&id)
    }
    /// As if everything known were a day old.
    #[cfg(test)]
    pub(crate) fn age(&self) {
        for line in self.seen.lock().unwrap().values_mut() {
            line.at -= 24 * 60 * 60 * 1000;
        }
    }
    pub(crate) fn forget(&self, id: Uuid) {
        self.near.lock().expect("peers met").remove(&id);
        self.seen
            .lock()
            .expect("peer lines")
            .retain(|(peer, _), _| *peer != id);
    }
    /// Whether this machine is known to be at `base` right now.
    pub(crate) fn proved(&self, id: Uuid, base: &str) -> bool {
        self.get(id, base).is_some_and(|line| {
            matches!(line.seen, Seen::Proved) && line.within(RETRY, local_toward(base))
        })
    }
}

/// What this machine tells a paired one of its own LAN address.
#[derive(Debug, PartialEq)]
pub(crate) enum Told {
    At(String),
    /// It is not reached at one: it listens on loopback only, or the person
    /// set the address it is reached at.
    Never,
    /// The two have not met on a LAN, so there is nothing to say.
    Unknown,
}

/// This machine's address for another at `to`, on a LAN both are on.
pub(crate) fn own_lan(state: &AppState, to: IpAddr) -> Option<String> {
    if crate::peers::configured_url().is_some() {
        return None;
    }
    state.security.lan_url(local_ip(to)?)
}

pub(crate) fn told(state: &AppState, peer: &Peer) -> Told {
    if !state.security.listens_beyond_loopback() || crate::peers::configured_url().is_some() {
        return Told::Never;
    }
    let met = state
        .peers
        .lines()
        .near
        .lock()
        .expect("peers met")
        .get(&peer.id)
        .copied();
    met.into_iter()
        .chain(peer.lan.as_deref().and_then(lan_ip))
        .chain(peer.url.as_deref().and_then(lan_ip))
        .find_map(|to| own_lan(state, to))
        .map_or(Told::Unknown, Told::At)
}

/// Whether an answer that came the way `route` says has it that the machine
/// listens on loopback only: it has no LAN address, and nobody set another for
/// it. An older version says nothing of either.
pub(crate) fn says_loopback_only(route: &Route, answer: &Value) -> bool {
    (route.proved || !plain(&route.base))
        && answer.get("lan").is_some_and(Value::is_null)
        && answer["set"] == Value::Bool(false)
}

/// Whether another machine has only the tailnet to reach this one by: it
/// listens on loopback, and no address is set for it.
pub(crate) fn only_by_tailnet(state: &AppState) -> bool {
    !state.security.listens_beyond_loopback()
        && crate::peers::configured_url().is_none()
        && state.tailnet.published_url().is_some()
}

/// Add this machine's addresses to an answer. `lan` is left out when there is
/// nothing to say, and null when it has none.
pub(crate) fn introduce(state: &AppState, peer: &Peer, answer: &mut Value) {
    answer["url"] = json!(crate::peers::own_url(state));
    // The person set it, so it goes before every other.
    answer["set"] = json!(crate::peers::configured_url().is_some());
    match told(state, peer) {
        Told::At(lan) => answer["lan"] = json!(lan),
        Told::Never => answer["lan"] = Value::Null,
        Told::Unknown => {}
    }
}

/// What a paired machine said of its LAN address: `""` for none. A new one is
/// kept once the machine has proved itself there, in the background.
pub(crate) fn consider(state: &AppState, peer: &Peer, said: &str) {
    if said.is_empty() {
        if peer.lan.is_some() {
            state.peers.amend(peer.id, |peer| peer.lan = None);
        }
        return;
    }
    let Ok(base) = crate::peers::base_url(said).map(|url| url.to_string()) else {
        return;
    };
    if !plain(&base)
        || lan_ip(&base).is_none()
        || peer.token.is_none()
        || peer.lan.as_deref() == Some(&base)
        || peer.url.as_deref() == Some(&base)
    {
        return;
    }
    let from = local_toward(&base);
    let lines = state.peers.lines();
    if lines
        .get(peer.id, &base)
        .is_some_and(|line| line.within(RETRY, from))
    {
        return;
    }
    // Marked first, so that calls meanwhile do not each try it.
    lines.set(peer.id, &base, Seen::Bad, from);
    let (state, peer) = (state.clone(), peer.clone());
    tokio::spawn(async move {
        if let Ok(Some(_)) = probe(&state, &peer, &base, PROOF_ONLY).await {
            tracing::info!(peer = %peer.name, "reached on this network");
            state
                .peers
                .amend(peer.id, move |peer| peer.lan = Some(base));
        }
    });
}

/// What a call that came with a paired machine's key says of it.
pub(crate) fn consider_header(state: &AppState, peer: &Peer, headers: &HeaderMap) {
    let old = !headers.contains_key(CHANNEL_HEADER);
    // Once it took a channel, nothing less will do: a key read off the
    // network while it was older must not make it look so again.
    if peer.old != Some(false) && peer.old != Some(old) {
        state.peers.amend(peer.id, |peer| {
            if peer.old != Some(false) {
                peer.old = Some(old);
            }
        });
    }
    if let Some(said) = headers.get(LAN_HEADER).and_then(|v| v.to_str().ok()) {
        consider(state, peer, said);
    }
}

/// The same from an answer that came the way `route` says.
pub(crate) fn consider_answer(state: &AppState, peer: &Peer, route: &Route, answer: &Value) {
    if let Some(lan) = answer["lan"].as_str() {
        consider(state, peer, lan);
    }
    // What anyone on the network could have written is not taken at its word.
    if plain(&route.base) && !route.proved {
        return;
    }
    if answer.get("lan").is_some_and(Value::is_null) {
        consider(state, peer, "");
    }
    if let Some(url) = answer.get("url") {
        learn_url(state, peer, url, &answer["set"]);
    }
}

fn learn_url(state: &AppState, peer: &Peer, url: &Value, set: &Value) {
    let said = url
        .as_str()
        .and_then(|url| crate::peers::base_url(url).ok())
        .map(|url| url.to_string());
    let (set, away) = if set == &Value::Bool(true) {
        // What it was reached at before stays, for when this does not answer.
        (said, peer.away.clone())
    } else {
        (None, said.filter(|url| peer.url.as_ref() != Some(url)))
    };
    if set != peer.set || away != peer.away {
        state.peers.amend(peer.id, move |peer| {
            peer.set = set;
            peer.away = away;
        });
    }
}

/// Open a channel to `peer` at `base`, and keep how that went. `None` when it
/// is an older version there, by its own word, that is called without one.
async fn probe(
    state: &AppState,
    peer: &Peer,
    base: &str,
    limit: Duration,
) -> std::result::Result<Option<Channel>, Miss> {
    let from = local_toward(base);
    let (seen, outcome) = match ask(state, peer, base, limit).await {
        Ok(Some(channel)) => (Seen::Proved, Ok(Some(channel))),
        Ok(None) => (Seen::Older, Ok(None)),
        Err(why) => (Seen::Bad, Err(why)),
    };
    state.peers.lines().set(peer.id, base, seen, from);
    outcome
}

/// Whether a machine is known just now to be an older version, and `base` is
/// where it was paired with: the one case it is called without a channel.
fn is_older(state: &AppState, id: Uuid, base: &str) -> bool {
    let now = state.peers.get(id);
    now.is_some_and(|now| now.old == Some(true) && now.url.as_deref() == Some(base))
}

async fn ask(
    state: &AppState,
    peer: &Peer,
    base: &str,
    limit: Duration,
) -> std::result::Result<Option<Channel>, Miss> {
    let token = peer
        .token
        .as_ref()
        .ok_or_else(|| "it gave no key".to_owned())?;
    match Channel::open(base, &digest(token), limit).await {
        Ok((channel, at)) => {
            if let Some(ip) = at.filter(|ip| is_lan(*ip)) {
                state.peers.lines().met(peer.id, ip);
            }
            if peer.old != Some(false) {
                state.peers.amend(peer.id, |peer| peer.old = Some(false));
            }
            Ok(Some(channel))
        }
        Err(Closed::Unreachable(why)) => Err(why.into()),
        // Only at the address it was paired with, and only as it said itself
        // that it is older. Not because of how this went.
        Err(closed @ (Closed::Unproven | Closed::Down)) => {
            if is_older(state, peer.id, base) {
                return Ok(None);
            }
            Err(Miss {
                why: "what answers at its address did not show that it is the paired machine, so no key was sent. Update Tendly there, or remove it here and pair again.".into(),
                unproven: matches!(closed, Closed::Unproven),
            })
        }
    }
}

// ---- Choosing.

/// One way to reach a machine, and what to present there.
pub(crate) struct Route {
    /// Ends in `/`.
    pub(crate) base: String,
    pub(crate) secret: String,
    /// The connection it proved itself on, which the call has to use.
    pub(crate) channel: Option<Channel>,
    pub(crate) proved: bool,
}

/// The ways to reach a machine, best first, each tried once.
pub(crate) struct Walk<'a> {
    state: &'a AppState,
    peer: Peer,
    left: VecDeque<String>,
    /// Failed a moment ago: tried again only when nothing else is left.
    put_off: VecDeque<String>,
    pub(crate) why: String,
    /// Whether one address so far may only be away, and whether one answered
    /// as something that is not the paired machine.
    away: bool,
    unproven: bool,
}

impl<'a> Walk<'a> {
    pub(crate) fn new(state: &'a AppState, peer: &Peer) -> Self {
        // As it is now: what was learned since the caller read it counts.
        let peer = state.peers.get(peer.id).unwrap_or_else(|| peer.clone());
        Self {
            state,
            left: peer.addresses().into(),
            put_off: VecDeque::new(),
            peer,
            why: "nothing answered at its address".into(),
            away: false,
            unproven: false,
        }
    }

    pub(crate) async fn next(&mut self) -> Option<Route> {
        let token = self.peer.token.clone()?;
        loop {
            let (base, last_resort) = match self.left.pop_front() {
                Some(base) => (base, false),
                None => (self.put_off.pop_front()?, true),
            };
            let route = |channel: Option<Channel>| Route {
                base: base.clone(),
                secret: token.clone(),
                proved: channel.is_some(),
                channel,
            };
            let from = local_toward(&base);
            let line = self.state.peers.lines().get(self.peer.id, &base);
            let recent = line.as_ref().is_some_and(|line| line.within(RETRY, from));
            match line.map(|line| line.seen) {
                // Asked again: it may have said since that it is updated.
                Some(Seen::Older)
                    if recent && !last_resort && is_older(self.state, self.peer.id, &base) =>
                {
                    return Some(route(None));
                }
                // No one waits for an address that was not there a moment ago
                // while there is another: it is looked at alongside.
                Some(Seen::Bad)
                    if (recent || plain(&base)) && !self.left.is_empty() && !last_resort =>
                {
                    if !recent {
                        self.look_again(&base, from);
                    }
                    self.put_off.push_back(base);
                    continue;
                }
                _ => {}
            }
            // A certificate says who answers there.
            if !plain(&base) {
                return Some(route(None));
            }
            let others = !self.left.is_empty() || !self.put_off.is_empty() || last_resort;
            let limit = if others { PROOF } else { PROOF_ONLY };
            match probe(self.state, &self.peer, &base, limit).await {
                Ok(channel) => return Some(route(channel)),
                Err(miss) => {
                    self.why = miss.why;
                    self.away |= !miss.unproven;
                    self.unproven |= miss.unproven;
                }
            }
        }
    }

    fn look_again(&self, base: &str, from: Option<IpAddr>) {
        let lines = self.state.peers.lines();
        lines.set(self.peer.id, base, Seen::Bad, from);
        let (state, peer, base) = (self.state.clone(), self.peer.clone(), base.to_owned());
        tokio::spawn(async move { drop(probe(&state, &peer, &base, PROOF_ONLY).await) });
    }

    /// Whether every address answered, and none as the paired machine.
    pub(crate) fn refused(&self) -> bool {
        self.unproven && !self.away
    }

    /// A call there came to nothing.
    pub(crate) fn failed(&mut self, base: &str, why: String) {
        self.state
            .peers
            .lines()
            .set(self.peer.id, base, Seen::Bad, local_toward(base));
        self.away = true;
        self.why = why;
    }
}

/// Whether this machine is still on the network it reached `base` from.
pub(crate) fn same_network(base: &str, from: Option<IpAddr>) -> bool {
    local_toward(base) == from
}
pub(crate) fn network_toward(base: &str) -> Option<IpAddr> {
    local_toward(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ends after a handshake between a caller and a called machine.
    fn shaken(asking: &str, asked: &str) -> Option<[StatelessTransportState; 2]> {
        let (mut here, mut there) = (noise(asking, true)?, noise(asked, false)?);
        let (mut wire, mut text) = (vec![0; MESSAGE], vec![0; MESSAGE]);
        let length = here.write_message(&[], &mut wire).unwrap();
        there.read_message(&wire[..length], &mut text).ok()?;
        let length = there.write_message(&[], &mut wire).unwrap();
        here.read_message(&wire[..length], &mut text).ok()?;
        Some([here, there].map(|side| side.into_stateless_transport_mode().unwrap()))
    }

    #[test]
    fn only_the_two_ends_of_one_pairing_get_through_the_handshake() {
        let (key, other) = (digest("one"), digest("another"));
        assert!(shaken(&key, &key).is_some());
        assert!(shaken(&key, &other).is_none());
        assert!(noise("", true).is_none() && noise("00", false).is_none());
    }

    #[test]
    fn what_a_channel_carried_opens_once_in_its_place_and_on_no_other() {
        let key = digest("one");
        let [here, there] = shaken(&key, &key).unwrap();
        let [_, another] = shaken(&key, &key).unwrap();
        let (mut wire, mut text) = (vec![0; MESSAGE], vec![0; MESSAGE]);
        let length = here.write_message(0, b"a call", &mut wire).unwrap();
        let sent = &wire[..length];
        assert!(!sent.windows(4).any(|part| part == b"call"));
        assert!(there.read_message(1, sent, &mut text).is_err());
        assert!(another.read_message(0, sent, &mut text).is_err());
        assert_eq!(there.read_message(0, sent, &mut text).unwrap(), 6);
    }

    #[test]
    fn a_lan_address_is_a_private_one_that_is_not_tailscales() {
        for (url, is) in [
            ("http://192.168.0.5:28789/", "lan"),
            ("http://10.1.2.3/", "lan"),
            ("http://172.31.0.1/", "lan"),
            ("http://[fd12::5]:28789/", "lan"),
            ("http://100.101.1.2:28789/", "tailnet"),
            ("http://[fd7a:115c:a1e0::1]/", "tailnet"),
            ("https://box.tail1.ts.net/", "tailnet"),
            ("http://172.32.0.1/", "other"),
            ("http://127.0.0.1:1/", "other"),
            ("http://169.254.1.1/", "other"),
            ("https://tendly.example.com/", "other"),
        ] {
            assert_eq!(kind(url), is, "{url}");
            assert_eq!(lan_ip(url).is_some(), is == "lan", "{url}");
        }
    }

    #[test]
    fn the_lan_address_of_an_invite_is_the_one_others_have_a_way_to() {
        let ip = |ip: &str| ip.parse::<IpAddr>().unwrap();
        let own = [
            ("lo", ip("127.0.0.1")),
            ("docker0", ip("172.17.0.1")),
            ("utun4", ip("10.8.0.2")),
            ("utun5", ip("100.64.0.1")),
            ("en0", ip("fd12::5")),
            ("en0", ip("192.168.0.5")),
            ("en1", ip("192.168.0.7")),
        ];
        let pick = |out: Option<&str>| pick_lan(own.into_iter(), out.map(ip));
        assert_eq!(pick(Some("192.168.0.7")), Some(ip("192.168.0.7")));
        assert_eq!(pick(None), Some(ip("192.168.0.5")), "no way out at all");
        assert_eq!(pick(Some("10.8.0.2")), Some(ip("192.168.0.5")), "a VPN");
        assert_eq!(pick(Some("100.64.0.1")), Some(ip("192.168.0.5")));
        assert_eq!(pick_lan(own[..4].iter().copied(), None), None);
    }

    #[test]
    fn no_interface_of_a_tunnel_or_a_virtual_machine_gives_the_lan_address() {
        let vpn: IpAddr = "10.8.0.2".parse().unwrap();
        let lan: IpAddr = "192.168.0.5".parse().unwrap();
        // Whether an address on `name` is taken, going out from it or not.
        let taken = |name: &str| {
            let alone = pick_lan([(name, vpn)].into_iter(), Some(vpn));
            let beside = pick_lan([(name, vpn), ("en0", lan)].into_iter(), Some(vpn));
            assert_eq!(
                beside,
                Some(if alone.is_some() { vpn } else { lan }),
                "{name}"
            );
            alone.is_some()
        };
        for name in [
            "ppp0",
            "ipsec0",
            "nordlynx",
            "ztabcd1234",
            "ZeroTier One [abcdef]",
            "wg0",
            "tun0",
            "tap0",
            "utun4",
            "Tailscale",
            "docker0",
            "br-0123456789ab",
            "podman0",
            "cni-podman0",
            "lxcbr0",
            "lxdbr0",
            "virbr0",
            "veth1a2b3c4",
            "vethXy12Ab",
            "bridge100",
            "vmnet8",
            "VMware Network Adapter VMnet8",
            "VirtualBox Host-Only Network",
            "vEthernet (Default Switch)",
            "vEthernet (WSL)",
            "vEthernet (WSL (Hyper-V firewall))",
            "vEthernet (DockerNAT)",
            "vEthernet (nat)",
        ] {
            assert!(!taken(name), "{name}");
        }
        for name in [
            "eth0",
            "enp3s0",
            "wlan0",
            "br0",
            "br-lan",
            "br-guest",
            "Ethernet",
            "Wi-Fi",
            "以太网",
            "vEthernet (External Switch)",
            "vEthernet (外部交换机)",
        ] {
            assert!(taken(name), "{name}");
        }
    }

    #[test]
    fn an_invite_has_a_lan_address_only_where_the_server_listens() {
        let lan = |bound: &str| {
            listening_lan(&crate::security::Security::for_test(
                bound.parse().unwrap(),
                Some("t"),
            ))
        };
        assert_eq!(lan("127.0.0.1:4000"), None);
        assert_eq!(lan("100.64.0.1:4000"), None, "Tailscale's");
        assert_eq!(
            lan("192.168.0.5:4000").as_deref(),
            Some("http://192.168.0.5:4000/")
        );
        // Whatever network this runs on, it is a LAN's or none.
        assert!(lan("0.0.0.0:4000").is_none_or(|url| lan_ip(&url).is_some()));
    }

    #[test]
    fn only_a_machine_that_says_so_is_taken_to_listen_on_loopback() {
        let says = |base: &str, proved: bool, answer: Value| {
            let route = Route {
                base: base.into(),
                secret: String::new(),
                channel: None,
                proved,
            };
            says_loopback_only(&route, &answer)
        };
        let alone = || json!({ "lan": null, "set": false });
        assert!(says("https://box.tail1.ts.net/", false, alone()));
        assert!(says("http://100.64.0.9:1/", true, alone()));
        assert!(
            !says("http://100.64.0.9:1/", false, alone()),
            "anyone's word"
        );
        let tailnet = |answer| says("https://box.tail1.ts.net/", false, answer);
        assert!(!tailnet(json!({})), "an older version");
        assert!(!tailnet(json!({ "set": false })), "not met on a LAN");
        assert!(!tailnet(json!({ "lan": null, "set": true })), "one is set");
        assert!(!tailnet(
            json!({ "lan": "http://192.168.0.9:1/", "set": false })
        ));
    }

    #[test]
    fn a_lan_address_is_claimed_only_where_the_server_listens() {
        let lan = |bound: &str, own: &str| {
            crate::security::Security::for_test(bound.parse().unwrap(), Some("t"))
                .lan_url(own.parse().unwrap())
        };
        let at = Some("http://192.168.0.5:4000/".to_owned());
        assert_eq!(lan("0.0.0.0:4000", "192.168.0.5"), at);
        assert_eq!(lan("192.168.0.5:4000", "192.168.0.5"), at);
        assert_eq!(lan("192.168.0.6:4000", "192.168.0.5"), None);
        assert_eq!(lan("127.0.0.1:4000", "192.168.0.5"), None);
        assert_eq!(lan("0.0.0.0:4000", "100.64.0.1"), None, "Tailscale's");
        assert_eq!(lan("0.0.0.0:4000", "fd12::5"), None);
        assert_eq!(
            lan("[::]:4000", "fd12::5").as_deref(),
            Some("http://[fd12::5]:4000/")
        );
    }
}
