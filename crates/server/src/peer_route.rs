//! How a paired machine is reached: its address on this network when that is
//! really it, its Tailscale or public address otherwise.
//!
//! A LAN address is plain HTTP and says nothing about who answers there: on
//! another network the same address is a stranger's. So nothing of a pairing
//! is sent to one before the machine there has shown that it holds the
//! pairing, and the key itself is never sent there at all.
//!
//! Both sides of a pairing know the SHA-256 of the key one presents to the
//! other: the caller holds the key, the called keeps its hash. With that as
//! the HMAC key (`K`):
//!
//! 1. The caller asks `POST /api/peer/prove` with a fresh random `nonce`, and
//!    `who`, an HMAC of it that tells the called which pairing is meant.
//! 2. The called answers with an HMAC over the nonce, the address the
//!    connection was accepted at, how long the proof holds, and the addresses
//!    it says it has.
//! 3. The caller checks the HMAC, and that the address in it is the one it is
//!    connected to. An answer fetched from the real machine by someone in
//!    between names that machine's address, not theirs.
//! 4. Calls then carry a credential made from `K` that ends within a minute,
//!    in place of the key.
//!
//! The rest of a call is as readable on the network as plain HTTP is.
use crate::{
    ApiError, AppState, Result,
    peers::{Peer, digest, equal, not_connected},
};
use axum::{
    Extension, Json, Router,
    extract::{
        ConnectInfo, Request, State,
        connect_info::{Connected, IntoMakeServiceWithConnectInfo},
    },
    http::{HeaderMap, StatusCode},
    serve::IncomingStream,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{LazyLock, Mutex},
    time::Duration,
};
use uuid::Uuid;

/// How long a machine that proved itself is taken to still be there.
const TRUSTED: Duration = Duration::from_secs(10);
/// The same for a call that cannot be sent twice, as its body is a stream.
pub(crate) const TRUSTED_ONCE: Duration = Duration::from_secs(2);
/// How long an address that failed is left alone while there is another.
const RETRY: Duration = Duration::from_secs(30);
/// How long a proof may take where there is another address to use instead.
const PROOF: Duration = Duration::from_millis(1200);
/// And where there is none.
const PROOF_ONLY: Duration = Duration::from_secs(4);
/// How long a credential made after a proof is good for.
const CREDENTIAL_SECONDS: i64 = 60;
const CREDENTIAL: &str = "tdl_";
/// The header a caller names its own LAN address in; empty when it has none.
/// Only a hint: the address is kept once the machine there has proved itself.
pub(crate) const LAN_HEADER: &str = "X-Tendly-Lan";

/// Where a request was accepted, as this machine's own socket says.
#[derive(Clone, Copy)]
pub(crate) struct Ends {
    local: Option<SocketAddr>,
    remote: SocketAddr,
}

impl Connected<IncomingStream<'_, tokio::net::TcpListener>> for Ends {
    fn connect_info(stream: IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self {
            local: stream.io().local_addr().ok(),
            remote: *stream.remote_addr(),
        }
    }
}

/// The app, told both ends of each connection.
pub(crate) fn listening(app: Router) -> IntoMakeServiceWithConnectInfo<Router, Ends> {
    app.layer(axum::middleware::map_request(
        |mut request: Request| async move {
            if let Some(ConnectInfo(ends)) = request.extensions().get::<ConnectInfo<Ends>>() {
                let remote = ends.remote;
                request.extensions_mut().insert(ConnectInfo(remote));
            }
            request
        },
    ))
    .into_make_service_with_connect_info::<Ends>()
}

/// Straight there: a proxy would be the one answering, and a connection kept
/// open could outlast the network it was made on.
static DIRECT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(1500))
        .pool_max_idle_per_host(0)
        .build()
        .unwrap_or_default()
});

pub(crate) fn direct() -> &'static reqwest::Client {
    &DIRECT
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

/// HMAC-SHA-256 over the parts as a JSON list, so where one ends and the next
/// begins is never in doubt.
fn seal(key: &str, parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key.as_bytes()));
    } else {
        block[..key.len()].copy_from_slice(key.as_bytes());
    }
    let inner = Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x36))
        .chain_update(json!(parts).to_string())
        .finalize();
    Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn who(key: &str, nonce: &str) -> String {
    seal(key, &["tendly-prove-1", "ask", nonce])
}

/// What the called machine puts its name to.
fn proof(key: &str, nonce: &str, answer: &Value) -> String {
    // Left out and null are two things to say.
    let text = |name: &str| {
        answer
            .get(name)
            .map_or_else(|| "absent".to_owned(), Value::to_string)
    };
    seal(
        key,
        &[
            "tendly-prove-1",
            "answer",
            nonce,
            &text("at"),
            &text("until"),
            &text("url"),
            &text("lan"),
        ],
    )
}

fn credential(key: &str, until: i64) -> String {
    let mac = seal(key, &["tendly-prove-1", "call", &until.to_string()]);
    format!("{CREDENTIAL}{until}_{mac}")
}

/// Whether `presented` is a credential made from `key` that still holds, by
/// this machine's own clock, which also set when it ends.
pub(crate) fn credential_holds(key: &str, presented: &str) -> bool {
    let Some(until) = presented
        .strip_prefix(CREDENTIAL)
        .and_then(|rest| rest.split_once('_'))
        .and_then(|(until, _)| until.parse::<i64>().ok())
    else {
        return false;
    };
    let left = until - chrono::Utc::now().timestamp();
    (0..=CREDENTIAL_SECONDS).contains(&left) && equal(presented, &credential(key, until))
}

// ---- What is known of each address, while running.

#[derive(Clone)]
enum Seen {
    /// It proved itself: the credential for calls there.
    Proved(String),
    /// It answers, but as a version that cannot prove itself does.
    Unproven,
    /// Nothing there, or something else.
    Bad(String),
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
            matches!(line.seen, Seen::Proved(_)) && line.within(RETRY, local_toward(base))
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

/// Add this machine's addresses to an answer. `lan` is left out when there is
/// nothing to say, and null when it has none.
pub(crate) fn introduce(state: &AppState, peer: &Peer, answer: &mut Value) {
    answer["url"] = json!(crate::peers::own_url(state));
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
    lines.set(peer.id, &base, Seen::Bad("not tried yet".into()), from);
    let (state, peer) = (state.clone(), peer.clone());
    tokio::spawn(async move {
        if let Seen::Proved(_) = probe(&state, &peer, &base, PROOF_ONLY).await {
            tracing::info!(peer = %peer.name, "reached on this network");
            state
                .peers
                .amend(peer.id, move |peer| peer.lan = Some(base));
        }
    });
}

pub(crate) fn consider_header(state: &AppState, peer: &Peer, headers: &HeaderMap) {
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
    if plain(&route.base) {
        return;
    }
    if answer.get("lan").is_some_and(Value::is_null) {
        consider(state, peer, "");
    }
    if let Some(url) = answer.get("url") {
        learn_away(state, peer, url);
    }
}

fn learn_away(state: &AppState, peer: &Peer, url: &Value) {
    let away = url
        .as_str()
        .and_then(|url| crate::peers::base_url(url).ok())
        .map(|url| url.to_string())
        .filter(|url| peer.url.as_ref() != Some(url));
    if away != peer.away {
        state.peers.amend(peer.id, move |peer| peer.away = away);
    }
}

// ---- Asking for a proof, and giving one.

/// Ask what answers at `base` to show that it is `peer`.
async fn probe(state: &AppState, peer: &Peer, base: &str, limit: Duration) -> Seen {
    let from = local_toward(base);
    let seen = ask(state, peer, base, limit).await;
    state.peers.lines().set(peer.id, base, seen.clone(), from);
    seen
}

async fn ask(state: &AppState, peer: &Peer, base: &str, limit: Duration) -> Seen {
    let Some(token) = &peer.token else {
        return Seen::Bad("it gave no key".into());
    };
    let key = digest(token);
    let nonce = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let sent = DIRECT
        .post(format!("{base}api/peer/prove"))
        .timeout(limit)
        .header("X-Tendly-Client", "peer")
        .json(&json!({ "nonce": nonce, "who": who(&key, &nonce) }))
        .send()
        .await;
    let response = match sent {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return Seen::Bad("it did not answer in time".into());
        }
        Err(_) => return Seen::Bad(not_connected(base).await),
    };
    let (status, connected) = (response.status(), response.remote_addr());
    let answer: Value = response.json().await.unwrap_or(Value::Null);
    let genuine = answer["proof"]
        .as_str()
        .is_some_and(|given| equal(given, &proof(&key, &nonce, &answer)));
    let at = answer["at"]
        .as_str()
        .and_then(|at| at.parse::<SocketAddr>().ok());
    if genuine
        && at.zip(connected).is_some_and(|(at, connected)| {
            at.port() == connected.port() && at.ip().to_canonical() == connected.ip().to_canonical()
        })
        && let Some(until) = answer["until"].as_i64()
    {
        if let Some(ip) = connected
            .map(|address| address.ip())
            .filter(|ip| is_lan(*ip))
        {
            state.peers.lines().met(peer.id, ip);
        }
        if peer.url.as_deref() == Some(base) && !peer.proven {
            state.peers.amend(peer.id, |peer| peer.proven = true);
        }
        learn_away(state, peer, &answer["url"]);
        match answer.get("lan") {
            Some(Value::String(lan)) => consider(state, peer, lan),
            Some(Value::Null) => consider(state, peer, ""),
            _ => {}
        }
        return Seen::Proved(credential(&key, until));
    }
    // The address the person gave, of a machine that never proved itself
    // there: an older version, or one behind a forwarded port. It is used as
    // it always was. Once it has proved itself, nothing less will do.
    if peer.url.as_deref() == Some(base) && !peer.proven {
        return Seen::Unproven;
    }
    Seen::Bad(if status == StatusCode::UNAUTHORIZED {
        "what answers at its address does not know this machine. If it was unpaired there, remove it here and pair again.".into()
    } else {
        "something else answers at its address on this network".into()
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProveInput {
    nonce: String,
    who: String,
}

pub(crate) async fn prove(
    State(state): State<AppState>,
    ends: Option<Extension<ConnectInfo<Ends>>>,
    Json(input): Json<ProveInput>,
) -> Result<Json<Value>> {
    let peer = Some(&input.nonce)
        .filter(|nonce| (32..=128).contains(&nonce.len()))
        .and_then(|nonce| {
            state
                .peers
                .list()
                .into_iter()
                .find(|peer| equal(&input.who, &who(&peer.inbound, nonce)))
        })
        .ok_or_else(|| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "This machine does not know yours".into(),
        })?;
    let at = ends
        .and_then(|Extension(ConnectInfo(ends))| ends.local)
        .ok_or_else(|| ApiError::conflict("Where this was asked is not known"))?;
    let mut answer = json!({
        "at": SocketAddr::new(at.ip().to_canonical(), at.port()).to_string(),
        "until": chrono::Utc::now().timestamp() + CREDENTIAL_SECONDS,
    });
    introduce(&state, &peer, &mut answer);
    answer["proof"] = json!(proof(&peer.inbound, &input.nonce, &answer));
    Ok(Json(answer))
}

// ---- Choosing.

/// One way to reach a machine, and what to present there.
#[derive(Clone, Debug)]
pub(crate) struct Route {
    /// Ends in `/`.
    pub(crate) base: String,
    pub(crate) secret: String,
    /// It proved itself: the calls go straight there.
    pub(crate) proved: bool,
}

/// The ways to reach a machine, best first, each tried once.
pub(crate) struct Walk<'a> {
    state: &'a AppState,
    peer: Peer,
    left: VecDeque<String>,
    /// Failed a moment ago: tried again only when nothing else is left.
    put_off: VecDeque<String>,
    trusted: Duration,
    pub(crate) why: String,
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
            trusted: TRUSTED,
            why: "nothing answered at its address".into(),
        }
    }

    pub(crate) fn trusting(mut self, trusted: Duration) -> Self {
        self.trusted = trusted;
        self
    }

    pub(crate) async fn next(&mut self) -> Option<Route> {
        let token = self.peer.token.clone()?;
        loop {
            let (base, last_resort) = match self.left.pop_front() {
                Some(base) => (base, false),
                None => (self.put_off.pop_front()?, true),
            };
            let route = |secret: String, proved| Route {
                base: base.clone(),
                secret,
                proved,
            };
            // A certificate says who answers there.
            if !plain(&base) {
                return Some(route(token, false));
            }
            let from = local_toward(&base);
            let line = self.state.peers.lines().get(self.peer.id, &base);
            match line.as_ref().map(|line| &line.seen) {
                Some(Seen::Proved(credential))
                    if line.as_ref()?.within(self.trusted, from) && !last_resort =>
                {
                    return Some(route(credential.clone(), true));
                }
                Some(Seen::Unproven) if line.as_ref()?.within(RETRY, from) && !last_resort => {
                    return Some(route(token, false));
                }
                // No one waits for an address that was not there a moment ago
                // while there is another: it is looked at alongside.
                Some(Seen::Bad(_)) if !self.left.is_empty() && !last_resort => {
                    if !line.as_ref()?.within(RETRY, from) {
                        self.look_again(&base, from);
                    }
                    self.put_off.push_back(base);
                    continue;
                }
                _ => {}
            }
            let others = !self.left.is_empty() || !self.put_off.is_empty() || last_resort;
            let limit = if others { PROOF } else { PROOF_ONLY };
            match probe(self.state, &self.peer, &base, limit).await {
                Seen::Proved(credential) => return Some(route(credential, true)),
                Seen::Unproven => return Some(route(token, false)),
                Seen::Bad(why) => self.why = why,
            }
        }
    }

    fn look_again(&self, base: &str, from: Option<IpAddr>) {
        let lines = self.state.peers.lines();
        lines.set(self.peer.id, base, Seen::Bad("tried again".into()), from);
        let (state, peer, base) = (self.state.clone(), self.peer.clone(), base.to_owned());
        tokio::spawn(async move { probe(&state, &peer, &base, PROOF_ONLY).await });
    }

    /// A call there came to nothing.
    pub(crate) fn failed(&mut self, route: &Route, why: String) {
        if plain(&route.base) {
            self.state.peers.lines().set(
                self.peer.id,
                &route.base,
                Seen::Bad(why.clone()),
                local_toward(&route.base),
            );
        }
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

    #[test]
    fn the_seal_is_hmac_sha256_over_the_parts() {
        assert_eq!(
            seal("key", &["a", "b"]),
            "4c9c68cc21ef697376ec27566b925e01f361aa92acb3008fac1053cbb7a30acf"
        );
        assert_eq!(
            seal(&"k".repeat(70), &["a", "b"]),
            "62175ef6b145fa1476369f001984a778d0c1f14a08fc447c8547f15dfd83f061"
        );
        assert_ne!(seal("key", &["a", "b"]), seal("key", &["ab"]));
    }

    #[test]
    fn a_credential_ends_and_is_good_for_one_pairing() {
        let now = chrono::Utc::now().timestamp();
        let good = credential("key", now + 30);
        assert!(credential_holds("key", &good));
        assert!(!credential_holds("other", &good));
        assert!(!credential_holds("key", &credential("key", now - 1)));
        assert!(
            !credential_holds("key", &credential("key", now + 3600)),
            "none is made to last longer"
        );
        let stretched = good.replacen(&(now + 30).to_string(), &(now + 50).to_string(), 1);
        assert!(!credential_holds("key", &stretched));
        assert!(!credential_holds("key", "tdl_"));
        assert!(!credential_holds("key", "tdp_key"));
    }

    #[test]
    fn nothing_said_in_a_proof_can_be_changed() {
        let answer = json!({ "at": "192.168.0.5:1", "until": 5, "url": null, "lan": null });
        let given = proof("key", "nonce", &answer);
        for (name, value) in [
            ("at", json!("192.168.0.6:1")),
            ("until", json!(6)),
            ("url", json!("https://evil.example/")),
            ("lan", json!("http://192.168.0.7:1/")),
        ] {
            let mut changed = answer.clone();
            changed[name] = value;
            assert_ne!(proof("key", "nonce", &changed), given, "{name}");
        }
        let mut without = answer.clone();
        without.as_object_mut().unwrap().remove("lan");
        assert_ne!(proof("key", "nonce", &without), given);
        assert_ne!(proof("key", "another", &answer), given);
        assert_ne!(who("key", "nonce"), given);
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
