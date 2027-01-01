//! Other machines running Tendly, paired with this one.
//!
//! There is no hub. Every machine is the only authority over its own sessions,
//! and a pairing is a pair of keys: each side issues the other a token, kept
//! by the side that presents it, and decides for itself what the other may do
//! there. Either side can end it alone. A machine that is off is simply shown
//! as unreachable; nothing anywhere waits for it.
//!
//! Pairing starts with an invite made on the machine to be reached: a link to
//! its own address with a one-time code in the fragment, good for minutes. The
//! other machine redeems it by calling that address, and sends back its own
//! key and, when it has one, the address it can be reached at.
//!
//! Two machines signed in to the same Tailscale account need no invite: the
//! one adding calls the other's tailnet address, and `tailscale serve` there
//! says which account the call comes from. Being that account is proof
//! enough, so both grants are decided in one place, on the machine adding.
//!
//! Two machines on one network use their addresses there, and any other they
//! have when that does not answer: `peer_route` finds which, and makes sure
//! that it is the paired machine that answers before anything is sent. Where
//! only one of them gets to the other, it keeps a connection there, which the
//! other uses it by (`peer_link`).
//!
//! What a machine may do here, from least to most:
//!
//! - `view`: see the workspaces and sessions here (titles and status only);
//! - `spawn`: also start sessions here and follow the ones it started, which is
//!   what an agent on that machine reaches through `tendly_spawn` with
//!   `machine`; and send the code of a ticket here to have it worked on, which
//!   runs that code (`remote_runs`);
//! - `control`: also open this machine's own window, signed in, from there,
//!   and use its sessions from that machine's window (`peer_proxy`).
//!
//! The peer API lives under `/api/peer/` and takes a peer's key and nothing
//! else: a key opens that prefix only, as a session's agent token opens
//! `/api/agent/` only. Calls that arrive from another machine never reach a
//! third: a forwarded call cannot be forwarded again, and a session another
//! machine started cannot start sessions anywhere.
mod identity;

use crate::{
    ApiError, AppState, Result,
    agent::{Caller, text},
    agent_sessions, db, peer_link,
    peer_route::{self, Route, Told, Walk},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post, put},
};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tendly_domain::{AgentRole, Session, SessionId};
use uuid::Uuid;

/// The version of the conversation between two machines. A machine refuses a
/// peer speaking another, rather than half-working with it.
const PEER_API: u64 = 1;
const STATE_FILE: &str = "peers.json";
/// Which sessions started which, across machines, kept over a restart.
const LINKS_FILE: &str = "peer-sessions.json";
const INVITE_LIFETIME: Duration = Duration::from_secs(10 * 60);
const TICKET_LIFETIME: Duration = Duration::from_secs(60);
/// Wrong invite codes tolerated before every open invite is withdrawn.
const INVITE_FAILURES: u32 = 10;
/// Leave time for an answer even after a slow TLS handshake over a relay.
const CONNECT: Duration = Duration::from_secs(5);
const GLANCE: Duration = Duration::from_secs(6);
/// All routes and the retry share this budget for each machine in a list.
const PROBE_BUDGET: Duration = Duration::from_secs(7);
const LINK_DOWN: &str = "the connection it keeps to this machine is down. It comes back by itself once that machine is on, Tendly runs there, and it reaches this one.";
const NO_REPLY: &str = "the connection was established, but it did not answer in time";
/// The longest a forwarded call may take: `tendly_session` wait is 120 s.
const LONGEST_CALL: Duration = Duration::from_secs(150);
/// How long planning a ticket waits for another machine's endpoints: it may
/// have to ask each for its models.
const ENDPOINTS_CALL: Duration = Duration::from_secs(30);
/// The header `tailscale serve` puts the caller's Tailscale account in. It
/// replaces any the caller sent, and only `serve` reaches the tailnet listener.
pub(crate) const TAILSCALE_LOGIN: &str = "Tailscale-User-Login";
/// The fragment an invite link carries its code in.
pub const INVITE_FRAGMENT: &str = "tendly-pair";

/// What a paired machine may do on this one. Ordered: each includes the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grant {
    View,
    Spawn,
    Control,
}

/// A machine this one is paired with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Peer {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    /// Where it is reached; `None` when it has no address this machine can
    /// reach, and then only it can call here.
    pub(crate) url: Option<String>,
    /// The key this machine presents there.
    pub(crate) token: Option<String>,
    /// The SHA-256 of the key it presents here.
    pub(crate) inbound: String,
    /// What it may do here.
    grant: Grant,
    /// What it lets this machine do there, as it last said.
    granted: Option<Grant>,
    paired_at: String,
    /// Its address on a network both are on, kept once it proved itself there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lan: Option<String>,
    /// Another address it says it has: its tailnet one, when `url` is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) away: Option<String>,
    /// The address the person there set for it, which goes before the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) set: Option<String>,
    /// Whether it is a version that takes no channel (`peer_route`), as it
    /// said itself; `None` while it has said nothing. Only one known to be
    /// older is sent the key over plain HTTP; one that took a channel once is
    /// never taken for older again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) old: Option<bool>,
    /// Whether what it may do here was chosen, or used, knowing that it can.
    /// Absent from a pairing of an older version that only this machine could
    /// use: see [`Peers::must_confirm`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) both_ways: Option<bool>,
}

impl Peer {
    /// Where it may be reached, best first.
    pub(crate) fn addresses(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for url in [&self.set, &self.lan, &self.url, &self.away]
            .into_iter()
            .flatten()
        {
            if !all.contains(url) {
                all.push(url.clone());
            }
        }
        all
    }

    /// Whether it is still the same pairing.
    pub(crate) fn same_keys(&self, other: &Peer) -> bool {
        self.inbound == other.inbound && self.token == other.token
    }

    /// All that whether and how a link is kept to it depends on.
    pub(crate) fn stance(&self) -> impl PartialEq + use<> {
        (
            self.id,
            self.addresses(),
            self.token.clone(),
            self.inbound.clone(),
            self.grant,
            self.both_ways,
        )
    }
}

struct Invite {
    code: String,
    grant: Grant,
    until: Instant,
}

struct Ticket {
    code: String,
    until: Instant,
}

/// Which sessions started which across machines. Kept in a file of its own,
/// so a restart on either side neither lets a session follow what it could
/// not before, nor loses what it started.
#[derive(Default, Serialize, Deserialize)]
struct Links {
    /// Verified public keys stay with their pairing ids after removal. Only
    /// unsent tickets can follow one to a new pairing.
    #[serde(default)]
    identities: std::collections::HashMap<Uuid, String>,
    /// Sessions here that a paired machine started: they cannot start more.
    #[serde(default)]
    children: Vec<(SessionId, Uuid)>,
    /// Sessions on other machines (by machine and id there) that a session
    /// here started, and only it may follow.
    #[serde(default)]
    remote_children: Vec<(SessionId, Uuid, String)>,
    /// Sessions here the person let start sessions on other machines.
    #[serde(default)]
    remote_spawners: Vec<SessionId>,
}

#[derive(Default)]
struct Inner {
    path: PathBuf,
    links_path: PathBuf,
    links: Mutex<Links>,
    identity: std::sync::OnceLock<Option<ring::signature::Ed25519KeyPair>>,
    peers: Mutex<Vec<Peer>>,
    /// The file is there and could not be read: which machines are paired is
    /// not known, which is not the same as none.
    unread: std::sync::atomic::AtomicBool,
    invites: Mutex<Vec<Invite>>,
    failures: Mutex<u32>,
    tickets: Mutex<Vec<Ticket>>,
    lines: peer_route::Lines,
    standing: peer_link::Standing,
    open_here: crate::peer_proxy::Open,
    /// The app itself, which `peer_proxy` hands what it lets through to.
    app: std::sync::OnceLock<Router>,
    /// An address a test has [`Peers::via`] call the tailnet's: it has no
    /// tailnet to reach a machine over.
    #[cfg(test)]
    as_tailnet: std::sync::OnceLock<String>,
}

#[derive(Clone, Default)]
pub struct Peers(Arc<Inner>);

#[cfg(test)]
impl Peers {
    /// What another machine reaches here, in place of the app itself.
    pub(crate) fn serve_with(&self, app: Router) {
        self.0.app.set(app).expect("set before it is used");
    }
    pub(crate) fn take_as_tailnet(&self, base: String) {
        self.0.as_tailnet.set(base).expect("set once");
    }
}

fn secret(prefix: &str) -> String {
    format!(
        "{prefix}{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

pub(crate) fn digest(token: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |n, (x, y)| n | (x ^ y)) == 0
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

/// The machines a file says are paired; none when there is no file. What is
/// wrong with it is told without its text, which has keys in it.
fn saved_peers(path: &std::path::Path) -> std::result::Result<Vec<Peer>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_str(&text).map_err(|error| {
        format!(
            "its content is damaged at line {}, column {}",
            error.line(),
            error.column()
        )
    })
}

impl Peers {
    pub fn new(state_dir: &std::path::Path) -> Self {
        let path = state_dir.join(STATE_FILE);
        let (peers, unread) = match saved_peers(&path) {
            Ok(peers) => (peers, false),
            Err(why) => {
                tracing::warn!(file = %path.display(), "the paired machines could not be read: {why}");
                (Vec::new(), true)
            }
        };
        let links_path = state_dir.join(LINKS_FILE);
        let links = std::fs::read_to_string(&links_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self(Arc::new(Inner {
            path,
            peers: Mutex::new(peers),
            unread: unread.into(),
            links_path,
            links: Mutex::new(links),
            ..Inner::default()
        }))
    }

    #[cfg(test)]
    pub(crate) fn file(&self) -> &std::path::Path {
        &self.0.path
    }

    pub(crate) fn app(&self, state: &AppState) -> Router {
        self.0
            .app
            .get_or_init(|| crate::router(state.clone()))
            .clone()
    }

    pub(crate) fn lines(&self) -> &peer_route::Lines {
        &self.0.lines
    }

    pub(crate) fn standing(&self) -> &peer_link::Standing {
        &self.0.standing
    }

    /// The sockets other machines have open on this one.
    pub(crate) fn open_here(&self) -> &crate::peer_proxy::Open {
        &self.0.open_here
    }

    /// Whether the person here has to say so before `peer` can use this machine
    /// over a connection this one keeps to it: the one place this is decided.
    ///
    /// An older version said of a pairing only this machine could use that it
    /// goes one way, so what was chosen for the other then may not have been
    /// meant. Looking is let through; more waits until the grant is saved again
    /// (`regrant`), unless the machine got here before by itself.
    pub(crate) fn must_confirm(&self, peer: &Peer) -> bool {
        peer.grant > Grant::View
            && peer.both_ways != Some(true)
            && self.children_of(peer.id).is_empty()
    }

    /// Whether there is any way to call it.
    pub(crate) fn has_way(&self, peer: &Peer) -> bool {
        peer.token.is_some()
            && (!peer.addresses().is_empty() || self.standing().borrowed(peer.id).is_some())
    }

    /// What stands in the way of the two using each other, for the page:
    /// `confirm` when the person here has to allow it, `waiting` when the one
    /// there has to, and `old` when it is not reached and its version keeps no
    /// connection here.
    fn link_state(&self, peer: &Peer, online: bool) -> Option<&'static str> {
        let standing = self.standing();
        if peer.token.is_some()
            && !peer.addresses().is_empty()
            && self.must_confirm(peer)
            && !standing.lacks(peer.id)
        {
            return Some("confirm");
        }
        if online {
            return None;
        }
        if standing.waiting(peer.id) {
            return Some("waiting");
        }
        standing
            .older(peer.id, !peer.addresses().is_empty())
            .then_some("old")
    }

    /// End what pairings that are not what they were have open, and have the
    /// rest looked at.
    fn settle(&self, before: &[Peer], after: &[Peer]) {
        let standing = self.standing();
        for was in before {
            let now = after.iter().find(|now| now.id == was.id);
            // What it has open here, a terminal say, ends with its full
            // control, whether it came over a link or by itself.
            if now.is_none_or(|now| {
                !now.same_keys(was) || was.grant == Grant::Control && now.grant < Grant::Control
            }) {
                standing.cut_lent(was.id);
                self.open_here().cut(was.id);
            }
            match now {
                None => standing.gone(was.id),
                Some(now) if !now.same_keys(was) => standing.cut_borrowed(was.id),
                Some(_) => {}
            }
        }
        let stances = |peers: &[Peer]| peers.iter().map(Peer::stance).collect::<Vec<_>>();
        if stances(before) != stances(after) {
            standing.stir();
        }
    }

    /// Change what is known of one machine. A failure to write is logged: it
    /// is learned again.
    pub(crate) fn amend(&self, id: Uuid, amend: impl FnOnce(&mut Peer)) {
        let saved = self.change(|peers| {
            if let Some(peer) = peers.iter_mut().find(|peer| peer.id == id) {
                amend(peer);
            }
        });
        if let Err(error) = saved {
            tracing::warn!(%error, "could not keep how a paired machine is reached");
        }
    }

    pub(crate) fn list(&self) -> Vec<Peer> {
        self.0.peers.lock().expect("peers").clone()
    }

    /// Whether it is not known which machines are paired.
    pub(crate) fn unread(&self) -> bool {
        self.0.unread.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn get(&self, id: Uuid) -> Option<Peer> {
        self.list().into_iter().find(|peer| peer.id == id)
    }

    /// Change the paired machines and keep the result, owner-only: the file
    /// holds the keys this machine presents elsewhere. One that could not be
    /// read is tried again, and otherwise kept beside the new one.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Peer>) -> T) -> std::io::Result<T> {
        use std::sync::atomic::Ordering;
        let mut peers = self.0.peers.lock().expect("peers");
        let before = peers.clone();
        if self.unread()
            && let Ok(saved) = saved_peers(&self.0.path)
        {
            *peers = saved;
            self.0.unread.store(false, Ordering::SeqCst);
        }
        let outcome = change(&mut peers);
        self.settle(&before, &peers);
        if self.unread() {
            if peers.is_empty() {
                return Ok(outcome);
            }
            let aside = format!("json.unreadable-{}", chrono::Utc::now().timestamp());
            if let Err(error) = std::fs::rename(&self.0.path, self.0.path.with_extension(aside)) {
                peers.clear();
                return Err(error);
            }
            self.0.unread.store(false, Ordering::SeqCst);
        }
        if let Some(parent) = self.0.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&*peers).map_err(std::io::Error::other)?;
        crate::security::write_owner_only(&self.0.path, &text)?;
        Ok(outcome)
    }

    /// As if every pairing had been removed here alone.
    #[cfg(test)]
    pub fn forget_all(&self) {
        self.change(Vec::clear).unwrap();
    }

    /// The machine presenting this request's key, if any does.
    fn presenting(&self, headers: &HeaderMap) -> Option<Peer> {
        let presented = bearer(headers)?;
        let hash = digest(presented);
        self.list()
            .into_iter()
            .find(|peer| equal(&peer.inbound, &hash))
    }

    /// Whether a request carries a paired machine's key. The guard lets these
    /// through to `/api/peer/` only.
    pub fn is_peer_request(&self, headers: &HeaderMap) -> bool {
        self.presenting(headers).is_some()
    }

    pub(crate) fn invite(&self, grant: Grant) -> String {
        // Twelve characters a person could read aloud, from 60 random bits.
        let code: String = Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
        let mut invites = self.0.invites.lock().expect("invites");
        let now = Instant::now();
        invites.retain(|invite| invite.until > now);
        // A few at a time is plenty; the oldest goes first.
        while invites.len() >= 3 {
            invites.remove(0);
        }
        invites.push(Invite {
            code: code.clone(),
            grant,
            until: now + INVITE_LIFETIME,
        });
        code
    }

    /// Spend an invite: its grant once, then never again. Too many wrong codes
    /// withdraw every open invite, so guessing has a fixed, small budget.
    fn redeem_invite(&self, code: &str) -> Option<Grant> {
        let mut invites = self.0.invites.lock().expect("invites");
        let now = Instant::now();
        invites.retain(|invite| invite.until > now);
        let code = code.trim().to_ascii_uppercase();
        if let Some(index) = invites.iter().position(|invite| equal(&invite.code, &code)) {
            return Some(invites.remove(index).grant);
        }
        let mut failures = self.0.failures.lock().expect("invite failures");
        *failures += 1;
        if *failures >= INVITE_FAILURES {
            invites.clear();
            *failures = 0;
        }
        None
    }

    fn ticket(&self) -> String {
        let code = secret("tdt_");
        let mut tickets = self.0.tickets.lock().expect("tickets");
        let now = Instant::now();
        tickets.retain(|ticket| ticket.until > now);
        tickets.push(Ticket {
            code: code.clone(),
            until: now + TICKET_LIFETIME,
        });
        code
    }

    /// Spend a sign-in ticket a paired machine was given: once, within a minute.
    pub fn redeem_ticket(&self, code: &str) -> bool {
        let mut tickets = self.0.tickets.lock().expect("tickets");
        let now = Instant::now();
        tickets.retain(|ticket| ticket.until > now);
        match tickets.iter().position(|ticket| equal(&ticket.code, code)) {
            Some(index) => {
                tickets.remove(index);
                true
            }
            None => false,
        }
    }

    fn links(&self) -> std::sync::MutexGuard<'_, Links> {
        self.0.links.lock().expect("peer links")
    }

    /// Change the links and keep them. A failure to write is logged, not
    /// returned: the session it concerns has started already.
    fn link(&self, change: impl FnOnce(&mut Links) -> bool) {
        let mut links = self.links();
        if !change(&mut links) || self.0.links_path.as_os_str().is_empty() {
            return;
        }
        let saved = serde_json::to_string_pretty(&*links)
            .map_err(std::io::Error::other)
            .and_then(|text| {
                if let Some(parent) = self.0.links_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                crate::security::write_owner_only(&self.0.links_path, &text)
            });
        if let Err(error) = saved {
            tracing::warn!(%error, "could not keep which sessions started which across machines");
        }
    }

    /// Whether another machine started this session.
    pub fn started_by_peer(&self, session: SessionId) -> bool {
        self.links().children.iter().any(|(id, _)| *id == session)
    }

    pub(crate) fn adopt(&self, session: SessionId, peer: Uuid) {
        self.link(|links| {
            links.children.push((session, peer));
            true
        });
    }

    pub(crate) fn children_of(&self, peer: Uuid) -> Vec<SessionId> {
        self.links()
            .children
            .iter()
            .filter(|(_, owner)| *owner == peer)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Whether `session` here started `id` on `peer`.
    fn started_there(&self, session: SessionId, peer: Uuid, id: &str) -> bool {
        self.links()
            .remote_children
            .iter()
            .any(|(by, on, there)| *by == session && *on == peer && there == id)
    }

    pub(crate) fn started(&self, session: SessionId, peer: Uuid, id: &str) {
        self.link(|links| {
            links.remote_children.push((session, peer, id.to_owned()));
            true
        });
    }

    fn may_start_elsewhere(&self, session: SessionId) -> bool {
        self.links().remote_spawners.contains(&session)
    }

    fn let_start_elsewhere(&self, session: SessionId) {
        self.link(|links| {
            let new = !links.remote_spawners.contains(&session);
            if new {
                links.remote_spawners.push(session);
            }
            new
        });
    }

    /// What to call the way it is reached.
    fn via(&self, peer: &Peer, base: &str) -> &'static str {
        #[cfg(test)]
        if self.0.as_tailnet.get().is_some_and(|stands| stands == base) {
            return "tailnet";
        }
        // A name on the LAN is one all the same: it was met there.
        match peer_route::kind(base) {
            "other" if self.lines().met_at(peer.id, base) => "lan",
            kind => kind,
        }
    }

    pub(crate) fn name_of(&self, id: Uuid) -> Option<String> {
        self.get(id).map(|peer| peer.name)
    }

    /// Whether that machine lets this one use its sessions from here.
    pub(crate) fn controls(&self, id: Uuid) -> bool {
        self.get(id)
            .is_some_and(|peer| peer.granted == Some(Grant::Control))
    }

    /// Who a call from a paired machine is, for the activity a person sees.
    pub fn who(&self, id: Uuid) -> Value {
        json!({ "kind": "machine", "peer_id": id, "title": self.name_of(id) })
    }
}

/// This machine's name, as the others show it.
fn own_name(state: &AppState) -> String {
    std::env::var("TENDLY_INSTANCE_LABEL")
        .ok()
        .filter(|label| !label.trim().is_empty())
        .or_else(|| {
            state
                .tailnet
                .name()
                .and_then(|name| name.split('.').next().map(str::to_owned))
        })
        .or_else(sysinfo::System::host_name)
        .unwrap_or_else(|| "Tendly".into())
}

/// Whether an address could be reached from another machine at all.
fn reachable_elsewhere(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => !name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => !ip.is_loopback() && !ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => !ip.is_loopback() && !ip.is_unspecified(),
        None => false,
    }
}

/// `TENDLY_PUBLIC_URL`, as it is set behind a reverse proxy or a LAN name:
/// the person said so, and nothing here can check it.
pub(crate) fn configured_url() -> Option<String> {
    let url = std::env::var("TENDLY_PUBLIC_URL").ok()?;
    configured(&url)
}

fn configured(url: &str) -> Option<String> {
    (!url.trim().is_empty())
        .then(|| base_url(url).ok())
        .flatten()
        .map(|url| url.to_string())
}

/// The address this machine is reached at from anywhere it can be.
pub(crate) fn own_url(state: &AppState) -> Option<String> {
    configured_url().or_else(|| state.tailnet.published_url())
}

/// The address to give a machine being paired with, `near` being where it is
/// when that is on a LAN. The tailnet's comes before the LAN's, which every
/// version can use from anywhere; the LAN's is told apart (`peer_route`).
fn url_for(state: &AppState, near: Option<IpAddr>, page: Option<&str>) -> Option<String> {
    choose_url(
        configured_url(),
        state.tailnet.published_url(),
        near.and_then(|to| peer_route::own_lan(state, to)),
        page,
    )
}

/// The address an invite link leads to: the LAN one the page is open at, when
/// it is, as that is the network the person is on. Else as ever.
fn invite_url(
    configured: Option<String>,
    tailnet: Option<String>,
    page: Option<&str>,
) -> Option<String> {
    let lan = page.filter(|page| peer_route::lan_ip(page).is_some());
    match lan {
        Some(_) => choose_url(configured, None, None, page),
        None => choose_url(configured, tailnet, None, page),
    }
}

/// Every address an invite may lead to, each with what it is: the one the
/// person set, the LAN's (`lan`, or the one the page is open at), the
/// tailnet's; and the page's own (`page`) when that is all there is or is what
/// [`invite_url`] has. That one comes first in the answer, and is in the list.
fn invite_urls(
    configured: Option<String>,
    tailnet: Option<String>,
    lan: Option<String>,
    page: Option<&str>,
) -> Option<(String, Vec<(&'static str, String)>)> {
    let open_at = page
        .filter(|page| peer_route::lan_ip(page).is_some())
        .and_then(|page| choose_url(None, None, None, Some(page)));
    let lan = open_at.or(lan);
    let first = invite_url(configured.clone(), tailnet.clone(), page).or_else(|| lan.clone())?;
    let mut all: Vec<(&'static str, String)> = Vec::new();
    for (kind, url) in [("public", configured), ("lan", lan), ("tailnet", tailnet)] {
        if let Some(url) = url.filter(|url| all.iter().all(|(_, known)| known != url)) {
            all.push((kind, url));
        }
    }
    if all.iter().all(|(_, known)| *known != first) {
        let kind = match peer_route::kind(&first) {
            "other" => "page",
            kind => kind,
        };
        all.insert(0, (kind, first.clone()));
    }
    Some((first, all))
}

/// What the person set, else the tailnet's when it is published, else the
/// LAN's, else the page's own, when that is not this machine's loopback.
fn choose_url(
    configured: Option<String>,
    tailnet: Option<String>,
    lan: Option<String>,
    page: Option<&str>,
) -> Option<String> {
    if let Some(url) = configured.or(tailnet).or(lan) {
        return Some(url);
    }
    let page = url::Url::parse(page?).ok()?;
    (matches!(page.scheme(), "http" | "https") && reachable_elsewhere(&page))
        .then(|| format!("{}/", page.origin().ascii_serialization()))
}

/// An address as a base URL ending in `/`, or an error saying what is wrong.
pub(crate) fn base_url(raw: &str) -> Result<url::Url> {
    let mut url =
        url::Url::parse(raw.trim()).map_err(|_| ApiError::bad("That is not a link to Tendly"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(ApiError::bad("That is not a link to Tendly"));
    }
    url.set_fragment(None);
    url.set_query(None);
    url.set_path("/");
    Ok(url)
}

/// Whatever was typed to add a machine, as the address to call and the invite
/// code to give it, if any. One reading for every way in: an invite link
/// carries its code in `#tendly-pair=…`; an address typed with the code apart,
/// `192.168.0.5:28789` and `AB12CD34EF56`, is the same invite; an address with
/// no code at all is the two-way pairing of one Tailscale account. An address
/// without a scheme is plain HTTP, as `tendly --lan` serves.
fn pairing_target(address: &str, code: Option<&str>) -> Result<(url::Url, Option<String>)> {
    let typed = address.trim();
    if typed.is_empty() {
        return Err(ApiError::bad(
            "Give the other machine's address or invite link",
        ));
    }
    let has_scheme = typed.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let raw = if has_scheme {
        typed.to_owned()
    } else {
        format!("http://{typed}")
    };
    let url = base_url(&raw)?;
    let in_link = url::Url::parse(&raw).ok().and_then(|parsed| {
        url::form_urlencoded::parse(parsed.fragment()?.as_bytes())
            .find(|(key, _)| key == INVITE_FRAGMENT)
            .map(|(_, value)| value.trim().to_owned())
    });
    let typed_code = code
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(str::to_owned);
    let code = match (in_link, typed_code) {
        (Some(linked), _) if linked.is_empty() => {
            return Err(ApiError::bad("That link has no invite code in it"));
        }
        (Some(linked), Some(typed)) if !linked.eq_ignore_ascii_case(&typed) => {
            return Err(ApiError::bad(
                "The link and the code are from different invites",
            ));
        }
        (Some(linked), _) => Some(linked),
        (None, typed) => typed,
    };
    if code
        .as_deref()
        .is_some_and(|code| !code.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return Err(ApiError::bad("That is not an invite code"));
    }
    Ok((url, code))
}

/// Share established HTTPS connections with the session pane. Downloads
/// have no overall timeout, so callers set their own request deadlines.
pub(crate) static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT)
        .retry(reqwest::retry::never())
        .build()
        .expect("build peer HTTP client")
});

/// Why a call to another machine came to nothing.
#[derive(Debug, Clone)]
enum Failure {
    /// This machine has no address or key for it.
    NoAddress,
    /// It could not be reached, or did not answer in time. `sent` when the
    /// call may have arrived all the same.
    Unreachable { why: String, sent: bool },
    /// Something answered at its address and could not show that it is the
    /// paired machine: one that has unpaired this one cannot either.
    Unproven(String),
    /// It answered that it does not know this machine.
    Unknown,
    /// It answered with an error of its own.
    Refused(StatusCode, String),
}

/// A failure, and where: for the page to show the address a reason is about.
struct Missed {
    failure: Failure,
    /// The address the failure is told of; `None` when none was called.
    at: Option<String>,
    /// The other addresses that did not do, each with why.
    others: Vec<(String, String)>,
}

impl From<Failure> for Missed {
    fn from(failure: Failure) -> Self {
        Missed {
            failure,
            at: None,
            others: Vec::new(),
        }
    }
}

impl From<Missed> for Failure {
    fn from(missed: Missed) -> Self {
        missed.failure
    }
}

impl AsRef<Failure> for Missed {
    fn as_ref(&self) -> &Failure {
        &self.failure
    }
}

impl AsRef<Failure> for Failure {
    fn as_ref(&self) -> &Failure {
        self
    }
}

impl Failure {
    /// Why it may only be away for now. `None` when it answered with a refusal,
    /// or cannot be asked at all. A proxy in front of a Tendly that is not
    /// running answers 5xx.
    fn away(&self) -> Option<&str> {
        match self {
            Failure::Unreachable { why, .. } => Some(why),
            Failure::Refused(status, message) if status.is_server_error() => Some(message),
            _ => None,
        }
    }

    /// Why no ticket can be planned for a machine whose `hello` came to this,
    /// when it is not only away.
    fn refusal(self, name: &str) -> ApiError {
        match self {
            Failure::Unproven(why) => {
                ApiError::conflict(format!("{name} could not be verified: {why}"))
            }
            Failure::Refused(StatusCode::FORBIDDEN, message) => ApiError::conflict(format!(
                "{name} does not accept this machine: {}. Remove it here and pair again.",
                message.trim_end_matches('.')
            )),
            failure => failure.into_api(name),
        }
    }

    fn into_api(self, name: &str) -> ApiError {
        match self {
            Failure::NoAddress => ApiError::conflict(format!(
                "{name} has no address this machine can reach. It can reach this one; set up Remote access there to reach it from here."
            )),
            Failure::Unreachable { why, .. } | Failure::Unproven(why) => unreachable(name, &why),
            Failure::Unknown => ApiError::conflict(format!(
                "{name} no longer recognises this machine. Remove it here and pair again."
            )),
            Failure::Refused(status, message) => ApiError {
                status: if status.is_client_error() {
                    status
                } else {
                    StatusCode::BAD_GATEWAY
                },
                message: format!("{name}: {message}"),
            },
        }
    }
}

fn unreachable(name: &str, why: &str) -> ApiError {
    ApiError::conflict(format!("{name} cannot be reached: {why}"))
}

/// For what changes something, when it was sent and no answer came: unlike one
/// that never left, it may be done, and doing it again would do it twice.
pub(crate) fn unconfirmed(name: &str) -> ApiError {
    ApiError {
        status: StatusCode::GATEWAY_TIMEOUT,
        message: format!(
            "This was sent to {name}, but no answer came back. It may have been done there all the same: check before trying it again."
        ),
    }
}

async fn send(
    base: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    limit: Duration,
) -> std::result::Result<Value, Failure> {
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let mut request = CLIENT.request(method, url).timeout(limit);
    if path == "/api/peer/pair" {
        request = request.header(identity::CAPABILITY, "1");
    }
    answered(base, None, request, body).await
}

async fn answered(
    base: &str,
    channel: Option<peer_route::Channel>,
    mut request: reqwest::RequestBuilder,
    body: Option<&Value>,
) -> std::result::Result<Value, Failure> {
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = responded(base, channel, request).await?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| Failure::Unreachable {
            why: if error.is_timeout() {
                NO_REPLY.into()
            } else {
                error.to_string()
            },
            sent: true,
        })?;
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status == StatusCode::UNAUTHORIZED {
        return Err(Failure::Unknown);
    }
    if !status.is_success() {
        let message = value["error"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if status.is_server_error() {
                    peer_route::down(status)
                } else {
                    format!("it answered {status}; is that Tendly, and up to date?")
                }
            });
        return Err(Failure::Refused(status, message));
    }
    Ok(value)
}

/// Send a request and wait for the head of its answer.
async fn responded(
    base: &str,
    channel: Option<peer_route::Channel>,
    request: reqwest::RequestBuilder,
) -> std::result::Result<reqwest::Response, Failure> {
    let request = request
        .header("X-Tendly-Client", "peer")
        .header(peer_route::CHANNEL_HEADER, peer_link::SPEAKS);
    let sent = match channel {
        None => request.send().await,
        Some(channel) => {
            let lost = |why: String| Failure::Unreachable { why, sent: true };
            let request = request.build().map_err(|error| lost(error.to_string()))?;
            Ok(channel.send(request).await.map_err(lost)?)
        }
    };
    match sent {
        Ok(response) => Ok(response),
        Err(error) => {
            let sent = !error.is_connect();
            let why = if error.is_connect() {
                if error.is_timeout() {
                    "nothing answered at its address before the connection timeout. Check the network and that Tendly is running there.".into()
                } else {
                    not_connected(base).await
                }
            } else if error.is_timeout() {
                NO_REPLY.into()
            } else {
                error.to_string()
            };
            Err(Failure::Unreachable { why, sent })
        }
    }
}

/// Why a connection to `base` failed, in terms of what to do about it.
///
/// A name that does not resolve and a machine that does not answer were one
/// message, "nothing answered", which sent people to look at the other
/// machine when the trouble was here: a tailnet name resolves only while
/// Tailscale runs on the machine asking.
pub(crate) async fn not_connected(base: &str) -> String {
    let Some(host) = url::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
    else {
        return "nothing answered at its address".into();
    };
    let resolves = tokio::net::lookup_host((host.as_str(), 443)).await.is_ok();
    unreachable_reason(&host, resolves).into()
}

fn unreachable_reason(host: &str, resolves: bool) -> &'static str {
    match (host.to_ascii_lowercase().ends_with(".ts.net"), resolves) {
        (true, false) => {
            "its tailnet name is unknown to this machine. Start Tailscale here and sign in to the same tailnet, then try again."
        }
        (false, false) => {
            "its name could not be found. Check the address, and that this machine can reach that network."
        }
        (true, true) => {
            "nothing answered at its address. Check that Tendly is running there with Remote access on."
        }
        (false, true) => {
            "nothing answered at its address. Check that Tendly is running there and reachable from this network."
        }
    }
}

/// Call a paired machine with the key it issued this one.
async fn call(
    state: &AppState,
    peer: &Peer,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    limit: Duration,
) -> Result<Value> {
    call_by(state, peer, method, path, body, limit)
        .await
        .map(|(answer, _)| answer)
}

/// [`call`], and the way it was reached. Where one address does not take the
/// connection the next is tried; a call that may have arrived is sent again
/// only if it asks and changes nothing.
async fn call_by(
    state: &AppState,
    peer: &Peer,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    limit: Duration,
) -> Result<(Value, Route)> {
    try_call(state, peer, method, path, body, limit)
        .await
        .map_err(|failure| failure.into_api(&peer.name))
}

/// [`call_by`], with a failure still told apart by what it was.
async fn try_call(
    state: &AppState,
    peer: &Peer,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    limit: Duration,
) -> std::result::Result<(Value, Route), Failure> {
    tried_call(state, peer, method, path, body, limit)
        .await
        .map_err(Failure::from)
}

/// [`try_call`], with where it failed.
async fn tried_call(
    state: &AppState,
    peer: &Peer,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    limit: Duration,
) -> std::result::Result<(Value, Route), Missed> {
    let again = method == reqwest::Method::GET;
    let ask = |until| {
        walked(
            state,
            peer,
            method.clone(),
            path,
            Time { each: limit, until },
            again,
            |base, channel, request| {
                Box::pin(async move { answered(&base, channel, request, body).await })
            },
        )
    };
    let (answer, route) =
        if again && limit == GLANCE && matches!(path, "/api/peer/hello" | "/api/peer/sessions") {
            probe(|until| ask(Some(until))).await?
        } else {
            ask(None).await?
        };
    if let Some(peer) = state.peers.get(peer.id) {
        if path == "/api/peer/hello" {
            state.peers.check_identity(&peer, &answer);
        }
        peer_route::consider_answer(state, &peer, &route, &answer);
    }
    Ok((answer, route))
}

/// Only for read-only probes. A refusal, including a failed identity check,
/// is an answer. `ask` ends by the time it is given, and says then what it knows
/// so far. If the retry runs out of time, keep the first diagnosis.
async fn probe<T, E, F>(ask: impl Fn(tokio::time::Instant) -> F) -> std::result::Result<T, E>
where
    E: AsRef<Failure>,
    F: Future<Output = std::result::Result<T, E>>,
{
    let until = tokio::time::Instant::now() + PROBE_BUDGET;
    let over = || tokio::time::Instant::now() >= until;
    let away = |missed: &E| matches!(missed.as_ref(), Failure::Unreachable { .. });
    let first = ask(until).await;
    if over() || !first.as_ref().is_err_and(away) {
        return first;
    }
    let second = ask(until).await;
    if over() && second.as_ref().is_err_and(away) {
        first
    } else {
        second
    }
}

/// Why there is nothing to call a machine by just now.
fn no_way(state: &AppState, peer: &Peer) -> Failure {
    if state.peers.standing().was_borrowed(peer.id) {
        return Failure::Unreachable {
            why: LINK_DOWN.into(),
            sent: false,
        };
    }
    Failure::NoAddress
}

/// Whether this is what a Tendly says to `hello`, and not a page that something
/// in front of it answers everything with.
fn says_hello(answer: &Value) -> bool {
    answer["peer_api"].as_u64() == Some(PEER_API) && Grant::deserialize(&answer["grant"]).is_ok()
}

/// Whether a machine answers at one of its addresses, without the connection
/// it keeps to this one.
pub(crate) async fn reaches(state: &AppState, peer: &Peer) -> bool {
    let trying = async {
        let mut walk = Walk::direct(state, peer);
        while let Some(mut route) = walk.next().await {
            let hello = format!("{}api/peer/hello", route.base);
            let request = CLIENT.get(hello).bearer_auth(&route.secret);
            let channel = route.channel.take();
            match answered(&route.base, channel, request, None).await {
                Ok(answer) if says_hello(&answer) => {
                    walk.answered(&route.base);
                    return true;
                }
                Err(Failure::Unreachable { why, .. }) => walk.failed(&route.base, why),
                Ok(_) | Err(_) => {}
            }
        }
        false
    };
    tokio::time::timeout(GLANCE, trying).await.unwrap_or(false)
}

/// How long a call may take: at one address, and by when all of them are tried.
struct Time {
    each: Duration,
    until: Option<tokio::time::Instant>,
}

/// Make a call at the first address of `peer` that takes it, with `make`
/// sending the request and reading what comes back, all within `time`.
/// `again` says that a call which may have arrived can be made once more.
async fn walked<'a, T>(
    state: &AppState,
    peer: &Peer,
    method: reqwest::Method,
    path: &str,
    time: Time,
    again: bool,
    make: impl Fn(
        String,
        Option<peer_route::Channel>,
        reqwest::RequestBuilder,
    ) -> BoxFuture<'a, std::result::Result<T, Failure>>,
) -> std::result::Result<(T, Route), Missed> {
    if !state.peers.has_way(peer) {
        return Err(no_way(state, peer).into());
    }
    let mut walk = Walk::new(state, peer);
    let mut may_have_arrived = false;
    // On the heap: the handshakes in it are more than a deep caller's stack holds.
    loop {
        let next = Box::pin(walk.next());
        let next = match time.until {
            Some(until) => tokio::time::timeout_at(until, next).await,
            None => Ok(next.await),
        };
        let mut route = match next {
            Ok(Some(route)) => route,
            Ok(None) => break,
            Err(_) => {
                walk.ran_out();
                break;
            }
        };
        let url = format!("{}{path}", route.base.trim_end_matches('/'));
        let mut request = CLIENT
            .request(method.clone(), url)
            .timeout(time.each)
            .bearer_auth(&route.secret);
        if path == "/api/peer/hello"
            && let Some(proof) = state.peers.proof(peer)
        {
            request = request
                .header(identity::CAPABILITY, "1")
                .header(identity::HEADER, proof);
        }
        // Read again: the handshake just made may have said where it is.
        let told = state
            .peers
            .get(peer.id)
            .map(|peer| peer_route::told(state, &peer));
        match told {
            Some(Told::At(lan)) => request = request.header(peer_route::LAN_HEADER, lan),
            Some(Told::Never) => request = request.header(peer_route::LAN_HEADER, ""),
            Some(Told::Unknown) | None => {}
        }
        let channel = route.channel.take();
        let own = tokio::time::Instant::now() + time.each;
        let end = time.until.map_or(own, |until| until.min(own));
        let making = make(route.base.clone(), channel, request);
        let outcome = tokio::time::timeout_at(end, making).await;
        if outcome.is_err() && end < own {
            may_have_arrived = true;
            walk.ran_out();
            break;
        }
        let outcome = outcome.unwrap_or_else(|_| {
            Err(Failure::Unreachable {
                why: NO_REPLY.into(),
                sent: true,
            })
        });
        match outcome {
            Ok(answer) => {
                walk.answered(&route.base);
                return Ok((answer, route));
            }
            Err(Failure::Unreachable { why, sent }) => {
                walk.failed(&route.base, why);
                may_have_arrived |= sent;
                if sent && !again {
                    break;
                }
            }
            Err(failure) => {
                walk.answered(&route.base);
                let at = Some(route.base);
                let mut others = walk.misses();
                others.retain(|(base, _)| Some(base) != at.as_ref());
                return Err(Missed {
                    failure,
                    at,
                    others,
                });
            }
        }
    }
    let refused = walk.refused();
    let mut misses = walk.misses().into_iter();
    let (at, why) = match misses.next() {
        Some((base, why)) => (Some(base), why),
        None => (None, "nothing answered at its address".into()),
    };
    Err(Missed {
        failure: if refused {
            Failure::Unproven(why)
        } else {
            Failure::Unreachable {
                why,
                sent: may_have_arrived,
            }
        },
        at,
        others: misses.collect(),
    })
}

/// What goes along with a call about a run.
pub(crate) enum Sent<'a> {
    Nothing,
    Json(&'a Value),
    File(&'a std::path::Path),
}

/// How a call about a run went wrong before the other machine said anything
/// about it.
#[derive(Debug)]
pub(crate) enum Unanswered {
    /// It is not paired with this machine any more, or says so.
    Unpaired(String),
    /// It cannot be reached for now. `sent` when the call may have arrived.
    Away { why: String, sent: bool },
}

/// Make a call about a run of this machine's on `id`, which may be made any
/// number of times. `read` takes the answer in, whatever its status.
pub(crate) async fn on_run<T: Send>(
    state: &AppState,
    id: Uuid,
    method: reqwest::Method,
    path: &str,
    sent: Sent<'_>,
    limit: Duration,
    read: fn(reqwest::Response) -> BoxFuture<'static, std::result::Result<T, String>>,
) -> std::result::Result<T, Unanswered> {
    let Some(peer) = state.peers.get(id) else {
        return Err(if state.peers.unread() {
            Unanswered::Away {
                why: "the list of paired machines could not be read".into(),
                sent: false,
            }
        } else {
            Unanswered::Unpaired("it is not paired with this machine any more".into())
        });
    };
    let sent = &sent;
    let made = walked(
        state,
        &peer,
        method,
        path,
        Time {
            each: limit,
            until: None,
        },
        true,
        |base, channel, mut request| {
            Box::pin(async move {
                match sent {
                    Sent::Nothing => {}
                    Sent::Json(body) => request = request.json(body),
                    Sent::File(path) => {
                        let lost = |error: std::io::Error| Failure::Unreachable {
                            why: format!("the code to send could not be read: {error}"),
                            sent: false,
                        };
                        let file = tokio::fs::File::open(path).await.map_err(lost)?;
                        let size = file.metadata().await.map_err(lost)?.len();
                        request = request
                            .header(header::CONTENT_LENGTH, size)
                            .body(reqwest::Body::from(file));
                    }
                }
                let response = responded(&base, channel, request).await?;
                if response.status() == StatusCode::UNAUTHORIZED {
                    return Err(Failure::Unknown);
                }
                if response.status().is_server_error() {
                    let status = response.status();
                    return Err(Failure::Unreachable {
                        why: format!("it answered {status}"),
                        sent: true,
                    });
                }
                read(response)
                    .await
                    .map_err(|why| Failure::Unreachable { why, sent: true })
            })
        },
    )
    .await;
    match made.map_err(Failure::from) {
        Ok((answer, _)) => Ok(answer),
        Err(Failure::Unknown) => Err(Unanswered::Unpaired(
            "it no longer recognises this machine".into(),
        )),
        Err(Failure::NoAddress) => Err(Unanswered::Away {
            why: "it has no address this machine can reach".into(),
            sent: false,
        }),
        Err(Failure::Unproven(why)) => Err(Unanswered::Away { why, sent: false }),
        Err(Failure::Unreachable { why, sent }) => Err(Unanswered::Away { why, sent }),
        Err(Failure::Refused(status, message)) => Err(Unanswered::Away {
            why: format!("it answered {status}: {message}"),
            sent: true,
        }),
    }
}

// ---- What the person sees and does, from this machine's own window.

fn view(peer: &Peer) -> Value {
    json!({
        "id": peer.id,
        "name": peer.name,
        "url": peer.url.as_ref().or(peer.lan.as_ref()),
        "grant": peer.grant,
        "granted": peer.granted,
        "paired_at": peer.paired_at,
    })
}

/// Why a machine that said `hello` does not take tickets from this one, if it
/// does not, and what to do about it.
fn tickets_problem(hello: &Value) -> Option<String> {
    if hello["peer_api"].as_u64() != Some(PEER_API) {
        return Some("It runs a different version of Tendly. Update both.".into());
    }
    if hello["platform"] == "windows" {
        return Some(crate::remote_runs::WINDOWS_PROBLEM.into());
    }
    if hello["ticket_runs"].as_u64().is_none_or(|runs| runs < 1) {
        return Some(format!(
            "Its version of Tendly ({}) does not run tickets for another machine. Update Tendly there.",
            hello["version"].as_str().unwrap_or("unknown")
        ));
    }
    let granted = serde_json::from_value::<Grant>(hello["grant"].clone()).ok();
    if granted < Some(Grant::Spawn) {
        return Some(
            "It lets this machine only look. In its Settings → Machines, let this machine start sessions too."
                .into(),
        );
    }
    None
}

/// Ask a machine that refused something about a run whether it still takes
/// tickets from this one: why not, if it does not. `Err` when it did not say.
pub(crate) async fn ticket_refusal(
    state: &AppState,
    id: Uuid,
) -> std::result::Result<Option<String>, ()> {
    let peer = state.peers.get(id).ok_or(())?;
    try_call(
        state,
        &peer,
        reqwest::Method::GET,
        "/api/peer/hello",
        None,
        GLANCE,
    )
    .await
    .map(|(hello, _)| tickets_problem(&hello))
    .map_err(|_| ())
}

/// The machine a ticket names, as it answered while the ticket was planned.
pub(crate) struct TicketHost {
    name: String,
    /// Its endpoints as its `tendly_list` has them, or why nothing could be
    /// asked of it just now.
    endpoints: std::result::Result<Vec<Value>, String>,
}

/// Ask the machine a ticket is for whether it takes tickets, and for its
/// endpoints. One that does not answer is no error: it is asked again before
/// the ticket is sent there.
pub(crate) async fn ticket_host(state: &AppState, id: Uuid) -> Result<TicketHost> {
    let peer = state.peers.get(id).ok_or_else(|| {
        ApiError::bad("The ticket's machine is no longer paired with this one. Choose another from tendly_machines, or set machine to an empty string to run it here.")
    })?;
    let name = peer.name.clone();
    let hello = try_call(
        state,
        &peer,
        reqwest::Method::GET,
        "/api/peer/hello",
        None,
        GLANCE,
    )
    .await;
    let hello = match hello {
        Ok((hello, _)) => hello,
        Err(failure) => {
            return match failure.away() {
                Some(why) => Ok(TicketHost {
                    endpoints: Err(format!(
                        "{name} did not answer: {}. Nothing about it was checked: whether it lets this machine start sessions, whether it runs tickets, and the endpoint. It is checked before the ticket is sent there.",
                        why.trim_end_matches('.')
                    )),
                    name,
                }),
                None => Err(failure.refusal(&name)),
            };
        }
    };
    if let Some(problem) = tickets_problem(&hello) {
        return Err(ApiError::bad(format!(
            "{name} cannot run tickets: {problem}"
        )));
    }
    let answer = try_call(
        state,
        &peer,
        reqwest::Method::POST,
        "/api/peer/call",
        Some(&json!({ "name": "tendly_list", "arguments": { "what": "endpoints" } })),
        ENDPOINTS_CALL,
    )
    .await;
    let endpoints = match answer {
        Ok((answer, _)) => {
            if let Some(error) = answer["error"].as_str() {
                return Err(ApiError::bad(format!("{name}: {error}")));
            }
            Ok(answer["ok"].as_array().cloned().unwrap_or_default())
        }
        Err(failure) => match failure.away() {
            Some(why) => Err(format!(
                "{name} did not list its endpoints ({why}), so the endpoint was not checked. It is checked before the ticket is sent there."
            )),
            None => return Err(failure.into_api(&name)),
        },
    };
    Ok(TicketHost { name, endpoints })
}

/// The endpoints a ticket can be sent out on there, for the person who sends one
/// out anew. The grant that takes tickets is enough: names and models, no key.
async fn ticket_endpoints(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let (endpoints, problem) = match ticket_host(&state, id).await?.endpoints {
        Ok(endpoints) => (endpoints, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    let endpoints: Vec<Value> = endpoints
        .iter()
        .map(|endpoint| {
            json!({
                "id": endpoint["id"],
                "name": endpoint["name"],
                "provider": endpoint["provider"],
                "model": endpoint["default_model"],
                "usable": endpoint["usable"] == true,
                "reason": endpoint["reason_text"],
                // It can run all the same, on the model it has.
                "catalog_error": endpoint["catalog_error"],
            })
        })
        .collect();
    Ok(Json(json!({ "endpoints": endpoints, "problem": problem })))
}

impl TicketHost {
    /// Whether a ticket's executor is one this machine has. `Some` says what
    /// could not be checked.
    pub(crate) fn check(&self, ticket: &tendly_domain::Ticket) -> Result<Option<String>> {
        let (name, key, client) = (&self.name, &ticket.key, ticket.provider);
        let look = format!("tendly_list with what=endpoints and machine={name:?} shows them");
        let Some(id) = ticket.endpoint_id else {
            return Err(ApiError::bad(format!(
                "Ticket {key} names no endpoint_id. With machine, name one of the {} endpoints on {name}: {look}.",
                client.label()
            )));
        };
        crate::providers::validate_effort(ticket.effort.as_deref())?;
        let endpoints = match &self.endpoints {
            Ok(endpoints) => endpoints,
            Err(why) => return Ok(Some(why.clone())),
        };
        let Some(endpoint) = endpoints
            .iter()
            .find(|endpoint| endpoint["id"] == json!(id))
        else {
            return Err(ApiError::bad(format!(
                "Ticket {key}: {name} has no endpoint {id}. With machine, endpoint_id is one of that machine's, not of this one's: {look}."
            )));
        };
        let called = endpoint["name"].as_str().unwrap_or_default();
        if endpoint["provider"] != json!(client) {
            return Err(ApiError::bad(format!(
                "Ticket {key}: endpoint {called} on {name} is not for {}: {look}.",
                client.label()
            )));
        }
        if endpoint["usable"] != true {
            return Err(ApiError::bad(format!(
                "Ticket {key}: endpoint {called} on {name} cannot be used now: {}. Choose another: {look}.",
                endpoint["reason_text"]
                    .as_str()
                    .unwrap_or("it gave no reason")
                    .trim_end_matches('.')
            )));
        }
        let models = endpoint["models"].as_array().map_or(&[][..], Vec::as_slice);
        let find = |model: &str| models.iter().find(|entry| entry["id"] == model);
        if let Some(model) = &ticket.model
            && find(model).is_none()
        {
            let known: Vec<&str> = models.iter().filter_map(|m| m["id"].as_str()).collect();
            return Err(ApiError::bad(format!(
                "Model {model:?} is unavailable on {called} on {name}. Available models: {}{}",
                if known.is_empty() {
                    "(none)".into()
                } else {
                    known.join(", ")
                },
                endpoint["catalog_error"]
                    .as_str()
                    .map_or_else(String::new, |error| format!(". {error}")),
            )));
        }
        Ok(None)
    }
}

/// A paired machine, and how it answers just now.
async fn glance(state: &AppState, peer: Peer) -> Value {
    let mut out = view(&peer);
    if !state.peers.has_way(&peer) {
        out["online"] = json!(null);
        // One that was reached over its own connection is away, no more.
        if let away @ Failure::Unreachable { .. } = no_way(state, &peer) {
            out["online"] = json!(false);
            out["problem"] = json!(away.into_api(&peer.name).message);
        }
        out["link"] = json!(state.peers.link_state(&peer, false));
        return out;
    }
    let hello = tried_call(
        state,
        &peer,
        reqwest::Method::GET,
        "/api/peer/hello",
        None,
        GLANCE,
    )
    .await;
    match hello {
        Ok((hello, route)) => {
            out["online"] = json!(true);
            // The way it is reached just now, which is what the page shows.
            // Over its own connection it is at no address.
            out["url"] = json!((!route.borrowed()).then_some(&route.base));
            let via = state.peers.via(&peer, &route.base);
            out["via"] = json!(via);
            // Where its window opens too, for a browser that does not get to
            // the address this machine reaches it at.
            if via != "tailnet"
                && let Some(url) = tailnet_address(&peer)
            {
                out["tailnet_url"] = json!(url);
            }
            // Why it is not reached on the LAN, when it said so itself.
            out["loopback_only"] =
                json!(via == "tailnet" && peer_route::says_loopback_only(&route, &hello));
            // The two share a LAN, and yet it cannot come back that way.
            let near = via == "lan"
                || peer
                    .url
                    .as_deref()
                    .is_some_and(|url| state.peers.via(&peer, url) == "lan");
            out["back_by_tailnet"] = json!(near && peer_route::only_by_tailnet(state));
            // Reached another way, what was wrong with its LAN address. Not
            // where an address was set for it: that one goes first.
            if via != "lan" && peer.set.as_ref() != Some(&route.base) {
                let misses = state.peers.lines().lan_misses(&peer);
                out["unused"] = unused(state, &peer, misses);
            }
            out["version"] = hello["version"].clone();
            // Which of the calls for tickets it has; 0 for one too old for them.
            out["ticket_runs"] = json!(hello["ticket_runs"].as_u64().unwrap_or(0));
            let granted = serde_json::from_value::<Grant>(hello["grant"].clone()).ok();
            let name = hello["name"].as_str().map(str::to_owned);
            if granted != peer.granted || name.as_ref().is_some_and(|name| *name != peer.name) {
                let id = peer.id;
                let _ = state.peers.change(|peers| {
                    if let Some(saved) = peers.iter_mut().find(|saved| saved.id == id) {
                        saved.granted = granted;
                        if let Some(name) = name {
                            saved.name = name;
                        }
                    }
                });
            }
            out["granted"] = json!(granted);
            if let Some(name) = hello["name"].as_str() {
                out["name"] = json!(name);
            }
            out["tickets_problem"] = json!(tickets_problem(&hello));
            if hello["peer_api"].as_u64() != Some(PEER_API) {
                out["problem"] = json!("It runs a different version of Tendly. Update both.");
            }
        }
        Err(Missed {
            failure,
            at,
            others,
        }) => {
            out["online"] = json!(false);
            // The address the reason is about, not another it is known by.
            if let Some(at) = at {
                out["via"] = json!(state.peers.via(&peer, &at));
                out["url"] = json!((at != peer_link::BORROWED).then_some(at));
            }
            out["unused"] = unused(state, &peer, others);
            // Not away: a ticket for it is refused with the same words.
            if failure.away().is_none() {
                out["tickets_problem"] = json!(failure.clone().refusal(&peer.name).message);
            }
            out["problem"] = json!(failure.into_api(&peer.name).message);
        }
    }
    // As it is by now: the call may have said more of it.
    let peer = state.peers.get(peer.id).unwrap_or(peer);
    out["link"] = json!(state.peers.link_state(&peer, out["online"] == true));
    out
}

/// Addresses that did not do, for the page: what each is, and why.
fn unused(state: &AppState, peer: &Peer, misses: Vec<(String, String)>) -> Value {
    misses
        .into_iter()
        .filter(|(url, _)| url != peer_link::BORROWED)
        .map(|(url, why)| json!({ "via": state.peers.via(peer, &url), "url": url, "problem": why }))
        .collect()
}

async fn list(State(state): State<AppState>) -> Json<Value> {
    let looks = state
        .peers
        .list()
        .into_iter()
        .map(|peer| glance(&state, peer));
    let (mut peers, running) = tokio::join!(
        futures_util::future::join_all(looks),
        crate::remote_dispatch::running(&state)
    );
    // Only where there are any: a list without them reads as it always did.
    let running = running.unwrap_or_default();
    for peer in &mut peers {
        let id = peer["id"].as_str().and_then(|id| id.parse::<Uuid>().ok());
        if let Some(count) = id.and_then(|id| running.get(&id)) {
            peer["tickets_running"] = json!(count);
        }
    }
    Json(json!({ "name": own_name(&state), "peers": peers }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackInput {
    address: String,
    #[serde(default)]
    origin: Option<String>,
}

/// Whether the machine at an address could reach this one back, were it
/// paired with from here: for the page to say before that is done.
async fn back(State(state): State<AppState>, Json(input): Json<BackInput>) -> Result<Json<Value>> {
    let (url, _) = pairing_target(&input.address, None)?;
    let near = peer_route::near(&url).await;
    let own = url_for(&state, near, input.origin.as_deref());
    Ok(Json(json!({ "back": leads_back(own.as_deref(), near) })))
}

/// Whether `own`, the address given to a machine, is one it can use: a LAN's
/// is none to a machine that is not on one, as `near` says.
fn leads_back(own: Option<&str>, near: Option<IpAddr>) -> bool {
    own.is_some_and(|own| near.is_some() || peer_route::lan_ip(own).is_none())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InviteInput {
    grant: Grant,
    #[serde(default)]
    origin: Option<String>,
}

async fn invite(
    State(state): State<AppState>,
    Json(input): Json<InviteInput>,
) -> Result<Json<Value>> {
    let Some((url, all)) = invite_urls(
        configured_url(),
        state.tailnet.published_url(),
        peer_route::listening_lan(&state.security),
        input.origin.as_deref(),
    ) else {
        return Err(ApiError::conflict(
            "Other machines cannot reach this one yet. Turn on Remote access first, or open Tendly here at an address they can reach.",
        ));
    };
    let code = state.peers.invite(input.grant);
    let link = |url: &str| format!("{url}#{INVITE_FRAGMENT}={code}");
    let links: Vec<Value> = all
        .iter()
        .map(|(kind, url)| json!({ "kind": kind, "url": url, "link": link(url) }))
        .collect();
    Ok(Json(json!({
        "link": link(&url),
        "code": code,
        "url": url,
        // The same invite at each address this machine has.
        "links": links,
        // Why there may be no LAN one among them.
        "loopback_only": !state.security.listens_beyond_loopback(),
        "expires_in": INVITE_LIFETIME.as_secs(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddInput {
    /// The other machine: an invite link it made, or its address. See
    /// [`pairing_target`] for how each is read.
    #[serde(default, alias = "invite", alias = "url")]
    address: String,
    /// The invite code, when the address came without it.
    #[serde(default)]
    code: Option<String>,
    /// What that machine may do here.
    grant: Grant,
    /// What this machine may do there; only a machine of the same account
    /// takes it, as an invite carries its own.
    #[serde(default)]
    asked: Option<Grant>,
    #[serde(default)]
    origin: Option<String>,
}

async fn add(State(state): State<AppState>, Json(input): Json<AddInput>) -> Result<Json<Value>> {
    let (url, code) = pairing_target(&input.address, input.code.as_deref())?;
    let base = url.to_string();
    let near = peer_route::near(&url).await;
    let own = url_for(&state, near, input.origin.as_deref());
    let own_lan = near.and_then(|to| peer_route::own_lan(&state, to));
    // Pairing without an invite is the two-way kind: the other machine has to
    // be able to call back.
    if code.is_none() && own.is_none() {
        return Err(ApiError::conflict(
            "The other machine could not reach this one back. Turn on Remote access here first.",
        ));
    }
    if [&own, &own_lan]
        .into_iter()
        .any(|own| own.as_deref() == Some(base.as_str()))
    {
        return Err(ApiError::bad(if code.is_some() {
            "That invite is from this machine. Use it on the other one."
        } else {
            "That is this machine."
        }));
    }
    if state.peers.list().iter().any(|peer| {
        // A LAN address it has since left may be another machine's by now.
        [&peer.url, &peer.away, &peer.set]
            .into_iter()
            .flatten()
            .any(|url| *url == base)
            || peer.lan.as_deref() == Some(base.as_str())
                && state.peers.lines().proved(peer.id, &base)
    }) {
        return Err(ApiError::conflict(
            "That machine is paired already. Remove it first to pair again.",
        ));
    }
    let key = secret("tdp_");
    let mut request = json!({
        "name": own_name(&state),
        "url": own,
        "token": key,
        "grant": input.grant,
        "peer_api": PEER_API,
    });
    match code {
        Some(code) => request["code"] = json!(code),
        None => request["asked"] = json!(input.asked.unwrap_or(Grant::View)),
    }
    let answer = send(
        &base,
        reqwest::Method::POST,
        "/api/peer/pair",
        Some(&request),
        Duration::from_secs(15),
    )
    .await
    .map_err(|failure| failure.into_api(url.host_str().unwrap_or("That machine")))?;
    if answer["peer_api"].as_u64() != Some(PEER_API) {
        return Err(ApiError::conflict(
            "That machine runs a different version of Tendly. Update both, then pair again.",
        ));
    }
    let (Some(name), Some(token)) = (answer["name"].as_str(), answer["token"].as_str()) else {
        return Err(ApiError::conflict("That machine's answer was not readable"));
    };
    let peer = Peer {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        url: Some(base),
        token: Some(token.to_owned()),
        inbound: digest(&key),
        grant: input.grant,
        granted: serde_json::from_value(answer["grant"].clone()).ok(),
        paired_at: chrono::Utc::now().to_rfc3339(),
        lan: None,
        away: None,
        set: None,
        old: Some(answer["channel"].as_u64().is_none()),
        both_ways: Some(true),
    };
    let saved = peer.clone();
    state
        .peers
        .change(move |peers| peers.push(saved))
        .map_err(ApiError::internal)?;
    state.peers.check_identity(&peer, &answer);
    tracing::info!(peer = %peer.name, "paired with another machine");
    // The first call has it prove itself at this address, from now on, and
    // tells it this machine's own LAN address, which `pair` has no field for:
    // an older version would refuse one it does not know.
    if let Some(ip) = near {
        state.peers.lines().met(peer.id, ip);
    }
    let _ = call(
        &state,
        &peer,
        reqwest::Method::GET,
        "/api/peer/hello",
        None,
        GLANCE,
    )
    .await;
    Ok(Json(view(&peer)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantInput {
    grant: Grant,
}

async fn regrant(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(input): Json<GrantInput>,
) -> Result<Json<Value>> {
    let changed = state
        .peers
        .change(|peers| {
            peers.iter_mut().find(|peer| peer.id == id).map(|peer| {
                peer.grant = input.grant;
                peer.both_ways = Some(true);
                peer.clone()
            })
        })
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("Machine"))?;
    // Only so the other side's window says it; what is allowed here is
    // decided here whether or not it hears of it.
    let told = call_by(
        &state,
        &changed,
        reqwest::Method::POST,
        "/api/peer/granted",
        Some(&json!({ "grant": input.grant })),
        GLANCE,
    )
    .await;
    // The address and what it is go together, or neither is said.
    let mut out = view(&changed);
    match told {
        Ok((_, route)) => {
            out["url"] = json!((!route.borrowed()).then_some(&route.base));
            out["via"] = json!(state.peers.via(&changed, &route.base));
        }
        Err(_) => {
            out.as_object_mut().map(|out| out.remove("url"));
        }
    }
    Ok(Json(out))
}

async fn remove(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<StatusCode> {
    // What that machine has open here ends now. The connection it keeps to this
    // one is of use to this one only, and may be the one way to tell it.
    paired(&state, id)?;
    state.peers.standing().part(id);
    let removed = state
        .peers
        .change(|peers| {
            let found = peers.iter().position(|peer| peer.id == id);
            found.map(|index| peers.remove(index))
        })
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("Machine"))?;
    // Its key here is gone already; telling it is a courtesy that lets its
    // window stop showing this machine.
    let told = call(
        &state,
        &removed,
        reqwest::Method::POST,
        "/api/peer/unpair",
        None,
        GLANCE,
    )
    .await;
    tracing::info!(peer = %removed.name, told = told.is_ok(), "removed a paired machine");
    state.peers.lines().forget(id);
    state.peers.standing().forget(id);
    crate::remote_runs::left_behind(&state);
    Ok(StatusCode::NO_CONTENT)
}

fn paired(state: &AppState, id: Uuid) -> Result<Peer> {
    state
        .peers
        .get(id)
        .ok_or_else(|| ApiError::missing("Machine"))
}

async fn remote_sessions(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let peer = paired(&state, id)?;
    call(
        &state,
        &peer,
        reqwest::Method::GET,
        "/api/peer/sessions",
        None,
        Duration::from_secs(10),
    )
    .await
    .map(Json)
}

/// Every paired machine's sessions at once, for the sidebar. Each machine is
/// asked in parallel and given a few seconds; one that does not answer, or
/// does not let this machine see, is listed with why.
async fn all_sessions(State(state): State<AppState>) -> Json<Value> {
    let state = &state;
    let looks = state.peers.list().into_iter().map(|peer| async move {
        let mut out = json!({
            "id": peer.id,
            "name": peer.name,
            "granted": peer.granted,
            "online": null,
            "workspaces": [],
            "sessions": [],
        });
        if !state.peers.has_way(&peer) && !state.peers.standing().was_borrowed(peer.id) {
            out["problem"] = json!("No address this machine can reach");
            return out;
        }
        match call(
            state,
            &peer,
            reqwest::Method::GET,
            "/api/peer/sessions",
            None,
            GLANCE,
        )
        .await
        {
            Ok(listing) => {
                out["online"] = json!(true);
                if !listing["grant"].is_null() {
                    out["granted"] = listing["grant"].clone();
                }
                out["workspaces"] = listing["workspaces"].clone();
                out["sessions"] = listing["sessions"].clone();
            }
            Err(error) => {
                out["online"] = json!(false);
                out["problem"] = json!(error.message);
            }
        }
        out
    });
    Json(json!({ "machines": futures_util::future::join_all(looks).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenInput {
    #[serde(default)]
    session_id: Option<SessionId>,
    /// That session is a super agent: the window opens on it, ledger and all.
    #[serde(default)]
    super_agent: bool,
    /// At its Tailscale address, as the person chose: this machine cannot tell
    /// whether their browser gets to the LAN one.
    #[serde(default)]
    over_tailnet: bool,
}

/// The Tailscale address of a paired machine, if it has one.
fn tailnet_address(peer: &Peer) -> Option<String> {
    let mut all = peer.addresses().into_iter();
    all.find(|url| peer_route::kind(url) == "tailnet")
}

/// Whether a browser that came here over the tailnet is on the LAN that `base`
/// is an address of: it is on this very machine, or Tailscale has a direct way
/// to it on a network this machine shares with both. Else, or where Tailscale
/// does not say, it is not known to be.
async fn browser_on_lan(headers: &HeaderMap, base: &str) -> bool {
    let Some(there) = peer_route::lan_ip(base) else {
        return false;
    };
    // Set by `tailscale serve`, which is all that reaches the tailnet listener.
    let from = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next()?.trim().parse::<IpAddr>().ok());
    let Some(from) = from else {
        return false;
    };
    match crate::tailscale::whereabouts(from).await {
        Some(crate::tailscale::Whereabouts::Here) => true,
        Some(crate::tailscale::Whereabouts::At(ip)) => peer_route::on_one_lan(&[ip, there]),
        None => false,
    }
}

/// A link that opens the other machine's own window, signed in. The ticket in
/// its fragment is good once, for a minute, and never reaches a server log.
async fn open(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    via: Option<Extension<crate::security::ViaTailnet>>,
    headers: HeaderMap,
    Json(input): Json<OpenInput>,
) -> Result<Json<Value>> {
    let peer = paired(&state, id)?;
    let tailnet = tailnet_address(&peer);
    if input.over_tailnet && tailnet.is_none() {
        return Err(ApiError::conflict(format!(
            "{} has no Tailscale address this machine knows of.",
            peer.name
        )));
    }
    // One of its own each time: a ticket is good once.
    let (answer, route) = call_by(
        &state,
        &peer,
        reqwest::Method::POST,
        "/api/peer/ticket",
        Some(&json!({})),
        GLANCE,
    )
    .await?;
    let ticket = answer["ticket"]
        .as_str()
        .ok_or_else(|| ApiError::conflict("That machine gave no sign-in ticket"))?;
    // The browser goes there itself. One that came here over the tailnet may
    // be nowhere near the LAN this machine reaches it on: it is sent there only
    // when it is known to be on that LAN as well.
    let elsewhere = input.over_tailnet
        || via.is_some()
            && peer.set.as_ref() != Some(&route.base)
            && !browser_on_lan(&headers, &route.base).await
        || route.borrowed();
    // A browser cannot use the connection between the two machines.
    if route.borrowed() && tailnet.is_none() {
        return Err(ApiError::conflict(format!(
            "{} is reached only by the connection it keeps to this machine, which a browser cannot use. Open its sessions here instead.",
            peer.name
        )));
    }
    let base = tailnet.filter(|_| elsewhere).unwrap_or(route.base);
    // Made here of an id alone, so that it leads nowhere but into that window.
    let page = match input.session_id {
        Some(session) if input.super_agent => format!("session/{session}?orchestrator=1"),
        Some(session) => format!("session/{session}"),
        None => String::new(),
    };
    Ok(Json(
        json!({ "url": format!("{base}{page}#tendly-ticket={ticket}") }),
    ))
}

/// Machines on the tailnet, and which of them run Tendly.
async fn discover(State(state): State<AppState>) -> Result<Json<Value>> {
    let machines = crate::tailscale::peers().await.map_err(|problem| {
        ApiError::conflict(format!("The tailnet could not be read: {}", problem.detail))
    })?;
    let paired: Vec<String> = state
        .peers
        .list()
        .into_iter()
        .flat_map(|peer| peer.addresses())
        .collect();
    let looks = machines.into_iter().filter(|machine| machine.online).map(|machine| {
        let paired = &paired;
        async move {
            let url = crate::tailscale::url(&machine.name);
            let health = probe(|until| {
                let left = until.saturating_duration_since(tokio::time::Instant::now());
                send(&url, reqwest::Method::GET, "/api/health", None, GLANCE.min(left))
            })
            .await;
            let tendly = health
                .as_ref()
                .ok()
                .filter(|health| health["service"] == "tendly-server");
            json!({
                "name": machine.host,
                "url": url,
                "os": machine.os,
                "tendly": tendly.is_some(),
                "version": tendly.map(|health| health["version"].clone()),
                "pairs": tendly.is_some_and(|health| health["capabilities"].as_array().is_some_and(|caps| caps.iter().any(|cap| cap == "peers"))),
                "paired": paired.contains(&url),
                "mine": machine.mine,
            })
        }
    });
    Ok(Json(json!(futures_util::future::join_all(looks).await)))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/peers", get(list).post(add))
        .route("/api/peers/invite", post(invite))
        .route("/api/peers/back", post(back))
        .route("/api/peers/discover", get(discover))
        .route("/api/peers/sessions", get(all_sessions))
        .route("/api/peers/{id}", put(regrant).delete(remove))
        .route("/api/peers/{id}/sessions", get(remote_sessions))
        .route("/api/peers/{id}/endpoints", get(ticket_endpoints))
        .route("/api/peers/{id}/open", post(open))
        // What other machines call, with the key this machine issued them.
        .route("/api/peer/pair", post(pair))
        .route(peer_route::CHANNEL, get(peer_route::channel))
        .route(peer_link::LINK, get(peer_link::link))
        .route("/api/peer/hello", get(hello))
        .route("/api/peer/granted", post(granted))
        .route("/api/peer/unpair", post(unpair))
        .route("/api/peer/sessions", get(sessions))
        .route("/api/peer/ticket", post(ticket))
        .route("/api/peer/call", post(peer_call))
}

// ---- What other machines call.

pub(crate) fn calling(state: &AppState, headers: &HeaderMap) -> Result<Peer> {
    state.peers.presenting(headers).ok_or_else(|| ApiError {
        status: StatusCode::UNAUTHORIZED,
        message: "This machine does not know yours".into(),
    })
}

/// `peer`, which called with its key just now, as it is by now.
pub(crate) fn calling_as(state: &AppState, peer: &Peer) -> Result<Peer> {
    let now = state.peers.get(peer.id);
    now.filter(|now| now.same_keys(peer))
        .ok_or_else(|| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "This machine does not know yours".into(),
        })
}

pub(crate) fn allowed(peer: &Peer, needed: Grant) -> Result<()> {
    if peer.grant >= needed {
        return Ok(());
    }
    let what = match needed {
        Grant::View => "see its sessions",
        Grant::Spawn => "start sessions there or run tickets with their code there",
        Grant::Control => "open its window",
    };
    Err(ApiError {
        status: StatusCode::FORBIDDEN,
        message: format!(
            "It does not let this machine {what}. That is changed in its Settings → Machines."
        ),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairInput {
    /// The invite's code; absent when the caller is of the same Tailscale
    /// account.
    #[serde(default)]
    code: Option<String>,
    /// What the caller may do here, when there is no invite to say.
    #[serde(default)]
    asked: Option<Grant>,
    name: String,
    url: Option<String>,
    token: String,
    /// What the inviting side may do there.
    grant: Grant,
    peer_api: u64,
}

/// Whether a request came over the tailnet from the Tailscale account this
/// machine is signed in to.
fn same_account(state: &AppState, via_tailnet: bool, headers: &HeaderMap) -> bool {
    let theirs = headers
        .get(TAILSCALE_LOGIN)
        .and_then(|value| value.to_str().ok())
        .filter(|login| !login.is_empty());
    via_tailnet
        && theirs
            .zip(state.tailnet.login())
            .is_some_and(|(theirs, mine)| theirs.eq_ignore_ascii_case(&mine))
}

async fn pair(
    State(state): State<AppState>,
    via: Option<Extension<crate::security::ViaTailnet>>,
    headers: HeaderMap,
    Json(input): Json<PairInput>,
) -> Result<Json<Value>> {
    let grant = match input.code.as_deref() {
        Some(code) => state.peers.redeem_invite(code).ok_or_else(|| ApiError {
            status: StatusCode::FORBIDDEN,
            message: "That invite is not valid. It may have expired or been used; make a new one."
                .into(),
        })?,
        None if same_account(&state, via.is_some(), &headers) => input.asked.unwrap_or(Grant::View),
        None => {
            return Err(ApiError {
                status: StatusCode::FORBIDDEN,
                message: "It is not signed in to the same Tailscale account as this machine, so pairing takes an invite: make one in this machine's Settings → Machines."
                    .into(),
            });
        }
    };
    if input.peer_api != PEER_API {
        return Err(ApiError::conflict(
            "The two machines run different versions of Tendly. Update both, then pair again.",
        ));
    }
    if input.token.len() < 32 {
        return Err(ApiError::bad("That key is too short"));
    }
    let name = crate::bounded_name(&input.name)?;
    let url = input
        .url
        .as_deref()
        .map(base_url)
        .transpose()?
        .map(|url| url.to_string());
    let key = secret("tdp_");
    let again = url.clone();
    let peer = Peer {
        id: Uuid::new_v4(),
        name: name.clone(),
        url,
        token: Some(input.token),
        inbound: digest(&key),
        grant,
        granted: Some(input.grant),
        paired_at: chrono::Utc::now().to_rfc3339(),
        lan: None,
        away: None,
        set: None,
        old: Some(!headers.contains_key(peer_route::CHANNEL_HEADER)),
        both_ways: Some(true),
    };
    let mut answer = json!({
        "name": own_name(&state),
        "token": key,
        "grant": grant,
        "peer_api": PEER_API,
        "version": env!("CARGO_PKG_VERSION"),
        // It takes channels: see `peer_route`.
        "channel": 1,
    });
    if headers.get(identity::CAPABILITY).is_some_and(|v| v == "1") {
        state.peers.introduce_identity(&peer, &mut answer);
    }
    // A machine pairing again replaces the pairing it had: the other side
    // has forgotten it.
    state
        .peers
        .change(move |peers| {
            peers.retain(|known| again.is_none() || known.url != again);
            peers.push(peer)
        })
        .map_err(ApiError::internal)?;
    tracing::info!(peer = %name, "another machine paired with this one");
    crate::remote_runs::left_behind(&state);
    state.activity.notify(
        json!({ "kind": "machine", "title": name }),
        "Paired with this machine",
        json!({}),
        None,
    );
    Ok(Json(answer))
}

async fn hello(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let peer = calling(&state, &headers)?;
    peer_route::consider_header(&state, &peer, &headers);
    let mut answer = json!({
        "name": own_name(&state),
        "version": env!("CARGO_PKG_VERSION"),
        "peer_api": PEER_API,
        "grant": peer.grant,
        // Absent from versions that cannot run a ticket for another machine.
        "platform": state.platform,
        "ticket_runs": if state.platform == "windows" { 0 } else { crate::remote_runs::VERSION },
    });
    if headers.get(identity::CAPABILITY).is_some_and(|v| v == "1") {
        if let Some(proof) = headers
            .get(identity::HEADER)
            .and_then(|value| value.to_str().ok())
        {
            state.peers.remember_identity(&peer, proof);
        }
        state.peers.introduce_identity(&peer, &mut answer);
    }
    peer_route::introduce(&state, &peer, &mut answer);
    Ok(Json(answer))
}

async fn granted(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<GrantInput>,
) -> Result<StatusCode> {
    let peer = calling(&state, &headers)?;
    state
        .peers
        .change(|peers| {
            if let Some(saved) = peers.iter_mut().find(|saved| saved.id == peer.id) {
                saved.granted = Some(input.grant);
            }
        })
        .map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unpair(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode> {
    let peer = calling(&state, &headers)?;
    state
        .peers
        .change(|peers| peers.retain(|saved| saved.id != peer.id))
        .map_err(ApiError::internal)?;
    tracing::info!(peer = %peer.name, "a paired machine removed this one");
    crate::remote_runs::left_behind(&state);
    state.activity.notify(
        json!({ "kind": "machine", "title": peer.name }),
        "Unpaired from this machine",
        json!({}),
        None,
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn sessions(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let peer = calling(&state, &headers)?;
    allowed(&peer, Grant::View)?;
    peer_route::consider_header(&state, &peer, &headers);
    let workspaces = db(&state, |store| store.list_workspaces()).await?;
    let sessions = db(&state, |store| store.list_sessions(None)).await?;
    let brains = db(&state, |store| {
        store.sessions_with_role(AgentRole::Brain, false)
    })
    .await?;
    let mut answer = json!({
        "name": own_name(&state),
        "grant": peer.grant,
        "workspaces": workspaces.iter().map(|w| json!({ "id": w.id, "name": w.name })).collect::<Vec<_>>(),
        "sessions": sessions
            .iter()
            .filter(|session| session.archived_at.is_none())
            .enumerate()
            // A super agent is often older than what its tickets started.
            .filter(|(index, session)| *index < 200 || brains.contains(&session.id))
            .map(|(_, session)| {
                let mut view = crate::agent::session_view(session);
                // On every session: one without it is of a version that
                // does not say which are super agents.
                view["role"] = json!(brains.contains(&session.id).then_some("brain"));
                view["activity"] = json!(state.chats.get(session.id).map_or("stopped", |chat| chat.activity()));
                view
            })
            .collect::<Vec<_>>(),
    });
    peer_route::introduce(&state, &peer, &mut answer);
    Ok(Json(answer))
}

async fn ticket(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let peer = calling(&state, &headers)?;
    allowed(&peer, Grant::Control)?;
    if state.security.access_token().is_none() {
        return Err(ApiError::conflict(
            "It has no access token, so its window cannot be signed in to from elsewhere",
        ));
    }
    Ok(Json(json!({ "ticket": state.peers.ticket() })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallInput {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn peer_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CallInput>,
) -> Result<Json<Value>> {
    let peer = calling(&state, &headers)?;
    let arguments = if input.arguments.is_null() {
        json!({})
    } else {
        input.arguments
    };
    if arguments.get("machine").is_some() {
        return Err(ApiError::bad(
            "A call from another machine cannot reach a third",
        ));
    }
    let caller = Caller::Peer(peer.id);
    let outcome = match input.name.as_str() {
        "tendly_status" => Ok(json!({
            "tendly": { "version": env!("CARGO_PKG_VERSION") },
            "machine": own_name(&state),
            "you": { "kind": "machine", "name": peer.name, "may": peer.grant },
        })),
        "tendly_list" => match allowed(&peer, Grant::View) {
            Ok(()) => crate::agent::list(&state, caller, &arguments).await,
            Err(error) => Err(error),
        },
        "tendly_spawn" => serve_spawn(&state, &peer, &arguments).await,
        "tendly_session" => serve_session(&state, &peer, &arguments).await,
        other => Err(ApiError::bad(format!(
            "{other} is not available to another machine"
        ))),
    };
    // A tool that fails is still an answer: the agent that asked reads it.
    Ok(Json(match outcome {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.message }),
    }))
}

/// The workspace a call names, by id or by name.
async fn workspace_named(state: &AppState, named: &str) -> Result<tendly_domain::Workspace> {
    let workspaces = db(state, |store| store.list_workspaces()).await?;
    workspaces
        .into_iter()
        .find(|w| w.id.to_string() == named || w.name.eq_ignore_ascii_case(named))
        .ok_or_else(|| {
            ApiError::bad(format!(
                "There is no workspace {named:?} here; tendly_list with what=workspaces shows them"
            ))
        })
}

async fn serve_spawn(state: &AppState, peer: &Peer, arguments: &Value) -> Result<Value> {
    allowed(peer, Grant::Spawn)?;
    let named = text(arguments, "workspace")
        .or_else(|| text(arguments, "workspace_id"))
        .ok_or_else(|| ApiError::bad("workspace is required: which workspace there to start in"))?;
    let workspace = workspace_named(state, named).await?;
    // Tickets it has running here (`remote_runs`) count too.
    let _admission = crate::remote_runs::ADMISSION.lock().await;
    let limit = crate::remote_runs::RUNNING_PER_PEER;
    if crate::remote_runs::running_for(state, peer.id).await? >= limit {
        return Err(ApiError::conflict(format!(
            "{limit} sessions or tickets your machine started there are still running; wait for one to finish"
        )));
    }
    // Kept in its list by default: nobody there opened it, so a temporary
    // session would be one nobody could find.
    let mut start = agent_sessions::start_of(arguments, true)?;
    start.title = format!("⇠ {} · {}", peer.name, start.title.trim_start_matches("↳ "));
    let (owner, title) = (peer.id, crate::bounded_name(&start.title)?);
    agent_sessions::start_in(
        state,
        workspace.id,
        start,
        None,
        Some(state.peers.who(peer.id)),
        |id| async move {
            state.peers.adopt(id, owner);
            // Set, not derived: the first message would otherwise replace it,
            // and with it the one sign of where the session came from.
            db(state, move |s| s.update_session_title(id, &title)).await?;
            Ok(())
        },
    )
    .await
}

async fn peer_child(state: &AppState, peer: &Peer, id: SessionId) -> Result<Session> {
    if !state.peers.children_of(peer.id).contains(&id) {
        return Err(ApiError::bad("That is not a session your machine started"));
    }
    if db(state, move |s| s.remote_run_of_session(id))
        .await?
        .is_some()
    {
        return Err(ApiError::bad(
            "That session works on a ticket of your machine; follow it through the ticket",
        ));
    }
    db(state, move |s| s.get_session(id))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))
}

async fn serve_session(state: &AppState, peer: &Peer, arguments: &Value) -> Result<Value> {
    allowed(peer, Grant::Spawn)?;
    match text(arguments, "action") {
        Some("list") => {
            let mut list = Vec::new();
            for id in state.peers.children_of(peer.id) {
                if let Some(session) = db(state, move |s| s.get_session(id)).await? {
                    list.push(agent_sessions::child_view(state, &session));
                }
            }
            Ok(json!(list))
        }
        Some(action @ ("result" | "wait" | "message")) => {
            let target = peer_child(state, peer, agent_sessions::session_id(arguments)?).await?;
            agent_sessions::follow(state, target, action, arguments).await
        }
        _ => Err(ApiError::bad(
            "From another machine, action must be list, result, wait or message",
        )),
    }
}

// ---- The agent tools on this machine that reach another one.

pub fn tool() -> Value {
    crate::agent::tool(
        "tendly_machines",
        "Other machines running Tendly that this one is paired with, whether each is reachable now, and what each lets you do there: view (list its workspaces and sessions), spawn (also start sessions there and follow them, and send a ticket's code there and have it run) or control. can_run_tickets says whether a super agent's ticket may name it as its machine, and tickets_problem why not. Pass a machine's name or id as `machine` to tendly_list, tendly_spawn or tendly_session, where you have them, to run that call there.",
        json!({ "type": "object", "properties": {}, "additionalProperties": false }),
    )
}

/// The property that sends a call to another machine, for the tools that take it.
pub fn machine_property() -> Value {
    json!({ "type": "string", "description": "Run this call on another machine Tendly is paired with, by its name from tendly_machines. With tendly_spawn, also give workspace: the workspace there, by name or id; the default is one named like yours." })
}

pub async fn machines(state: &AppState) -> Result<Value> {
    let looks = state
        .peers
        .list()
        .into_iter()
        .map(|peer| glance(state, peer));
    let peers = futures_util::future::join_all(looks).await;
    Ok(json!({
        "this_machine": own_name(state),
        "machines": peers.iter().map(|peer| json!({
            "id": peer["id"],
            "name": peer["name"],
            "version": peer["version"],
            "reachable": peer["online"] == true,
            "you_may": peer["granted"],
            "problem": peer["problem"],
            "can_run_tickets": peer["online"] == true && peer["tickets_problem"].is_null(),
            "tickets_problem": match peer["online"].as_bool() {
                Some(true) => peer["tickets_problem"].clone(),
                Some(false) if peer["tickets_problem"].is_string() => peer["tickets_problem"].clone(),
                Some(false) => json!("It does not answer now. A ticket for it can be planned; it is checked before the ticket is sent."),
                None if peer["link"] == "waiting" => json!("It waits for the person there to allow this machine: in its Settings → Machines."),
                None => json!("This machine has no address for it. Set up Remote access there and pair again."),
            },
        })).collect::<Vec<_>>(),
    }))
}

fn peer_named(state: &AppState, named: &str) -> Result<Peer> {
    let named = named.trim();
    named_in(&state.peers.list(), named)
        .cloned()
        .ok_or_else(|| {
            ApiError::bad(format!(
                "No paired machine is called {named:?}; tendly_machines lists them"
            ))
        })
}

/// The paired machine a ticket names. Unlike a call, which shows at once where
/// it went, a ticket runs later: a name two machines have is refused.
pub(crate) fn ticket_machine(state: &AppState, named: &str) -> Result<Uuid> {
    only_in(&state.peers.list(), named.trim())
}

fn only_in(peers: &[Peer], named: &str) -> Result<Uuid> {
    let Some(found) = named_in(peers, named) else {
        return Err(ApiError::bad(format!(
            "No paired machine is called {named:?}; tendly_machines lists them. Leave machine out to run the ticket on this one."
        )));
    };
    if found.id.to_string() == named {
        return Ok(found.id);
    }
    // Whichever else the name could mean once the first is set aside.
    let others: Vec<Peer> = peers.iter().filter(|p| p.id != found.id).cloned().collect();
    if let Some(other) = named_in(&others, named)
        && (other.name.eq_ignore_ascii_case(named) || !found.name.eq_ignore_ascii_case(named))
    {
        return Err(ApiError::bad(format!(
            "More than one paired machine is called {named:?}. Give machine as an id from tendly_machines, such as {} or {}.",
            found.id, other.id
        )));
    }
    Ok(found.id)
}

/// The paired machine a name means: its id, its name, or its host name or
/// the first label of it (`box` for `box.tail1.ts.net`), ignoring case. An id
/// is looked for in all of them first: a name is whatever its machine says.
fn named_in<'a>(peers: &'a [Peer], named: &str) -> Option<&'a Peer> {
    let hosts_of = |peer: &Peer| {
        peer.addresses()
            .into_iter()
            .filter_map(|url| url::Url::parse(&url).ok()?.host_str().map(str::to_owned))
    };
    peers
        .iter()
        .find(|peer| peer.id.to_string() == named)
        .or_else(|| {
            peers
                .iter()
                .find(|peer| peer.name.eq_ignore_ascii_case(named))
        })
        .or_else(|| {
            peers.iter().find(|peer| {
                hosts_of(peer).any(|host| {
                    host.eq_ignore_ascii_case(named)
                        || host
                            .split('.')
                            .next()
                            .is_some_and(|first| first.eq_ignore_ascii_case(named))
                })
            })
        })
}

/// Run a tool call on another machine and return what it answered.
pub async fn forward(
    state: &AppState,
    caller: Caller,
    name: &str,
    arguments: &Value,
) -> Result<Value> {
    let session = match caller {
        Caller::Peer(_) => {
            return Err(ApiError::bad(
                "A call from another machine cannot reach a third",
            ));
        }
        Caller::Session(id) => {
            if agent_sessions::started_by_another(state, id).await? && name != "tendly_list" {
                return Err(ApiError::bad(
                    "A session started by another session cannot start or follow sessions on other machines",
                ));
            }
            Some(id)
        }
        Caller::External => None,
    };
    let peer = peer_named(state, text(arguments, "machine").unwrap_or(""))?;
    let mut arguments = arguments.clone();
    if let Some(object) = arguments.as_object_mut() {
        object.remove("machine");
    }
    let owner = match (name, session) {
        ("tendly_list", _) => None,
        (_, Some(session)) => Some(session),
        (_, None) => {
            return Err(ApiError::bad(format!(
                "{name} on another machine works only from a session Tendly launched"
            )));
        }
    };
    if let Some(session) = owner {
        match name {
            "tendly_spawn" => prepare_spawn(state, caller, session, &peer, &mut arguments).await?,
            "tendly_session" => {
                if let Some(id) = text(&arguments, "id")
                    && !state.peers.started_there(session, peer.id, id)
                {
                    return Err(ApiError::bad("That is not a session you started there"));
                }
            }
            _ => {}
        }
    }
    let reads = match name {
        "tendly_list" => true,
        "tendly_session" => matches!(text(&arguments, "action"), Some("list" | "result" | "wait")),
        _ => false,
    };
    let (answer, _) = try_call(
        state,
        &peer,
        reqwest::Method::POST,
        "/api/peer/call",
        Some(&json!({ "name": name, "arguments": arguments })),
        LONGEST_CALL,
    )
    .await
    .map_err(|failure| match failure {
        Failure::Unreachable { sent: true, .. } if !reads => unconfirmed(&peer.name),
        failure => failure.into_api(&peer.name),
    })?;
    if let Some(error) = answer["error"].as_str() {
        return Err(ApiError::bad(format!("{}: {error}", peer.name)));
    }
    let mut value = answer["ok"].clone();
    if let Some(session) = owner {
        let mine = |id: &str| state.peers.started_there(session, peer.id, id);
        match name {
            "tendly_spawn" => {
                if let Some(id) = value["started"]["id"].as_str() {
                    state.peers.started(session, peer.id, id);
                }
                value["machine"] = json!(peer.name);
                value["next"] = json!(format!(
                    "Call tendly_session with machine {:?}, action wait or result and this id to follow it.",
                    peer.name
                ));
            }
            // Of the sessions this machine started there, the ones this session did.
            "tendly_session" if text(&arguments, "action") == Some("list") => {
                if let Some(list) = value.as_array_mut() {
                    list.retain(|entry| entry["id"].as_str().is_some_and(mine));
                }
            }
            "tendly_session" if value["last_reply_full"].is_object() => {
                value["last_reply_full"]["machine"] = json!(peer.name);
            }
            _ => {}
        }
    }
    Ok(json!({ "machine": peer.name, "result": value }))
}

/// Before a session's first start on another machine, the person here says
/// yes; and a start names a workspace there, defaulting to one named like the
/// session's own.
async fn prepare_spawn(
    state: &AppState,
    caller: Caller,
    session: SessionId,
    peer: &Peer,
    arguments: &mut Value,
) -> Result<()> {
    let me = db(state, move |s| s.get_session(session))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))?;
    if text(arguments, "workspace").is_none() && text(arguments, "workspace_id").is_none() {
        let workspace_id = me.workspace_id;
        if let Some(workspace) = db(state, move |s| s.get_workspace(workspace_id)).await? {
            arguments["workspace"] = json!(workspace.name);
        }
    }
    // Branches and endpoint profiles are that machine's; ids from here mean nothing there.
    if let Some(object) = arguments.as_object_mut() {
        object.remove("workspace_id");
    }
    let start = agent_sessions::start_of(arguments, true)?;
    let first = !state.peers.may_start_elsewhere(session);
    if first {
        let excerpt: String = start.prompt.chars().take(300).collect();
        let answer = state
            .activity
            .ask(
                crate::agent_config::who(state, caller).await,
                "Start a {client} session on {machine}",
                json!({ "client": start.provider.label(), "machine": peer.name }),
                vec![
                    ("Task", excerpt),
                    ("Workspace", text(arguments, "workspace").unwrap_or("").to_owned()),
                ],
                vec!["It runs on that machine, in its own copy of the workspace. This session may then start more there without asking, read their replies and message them."],
                None,
            )
            .await?;
        if !matches!(answer, crate::activity::Answer::Approved { .. }) {
            return Err(ApiError::conflict(
                "The person declined. No session was started.",
            ));
        }
        state.peers.let_start_elsewhere(session);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unknown_name_is_told_apart_from_a_machine_that_does_not_answer() {
        // A tailnet name unknown here is this machine's to fix: Tailscale is off.
        assert!(
            unreachable_reason("Desktop-1.tail7ead88.TS.NET", false)
                .contains("Start Tailscale here")
        );
        assert!(
            unreachable_reason("desktop-1.tail7ead88.ts.net", true).contains("Remote access on")
        );
        let name = not_connected("https://no-such-host.invalid/").await;
        assert!(name.contains("could not be found"), "{name}");
        let silent = not_connected("http://127.0.0.1:1/").await;
        assert!(silent.starts_with("nothing answered"), "{silent}");
    }

    #[test]
    fn grants_include_everything_below_them() {
        assert!(Grant::Control > Grant::Spawn && Grant::Spawn > Grant::View);
        assert_eq!(serde_json::to_value(Grant::Spawn).unwrap(), json!("spawn"));
    }

    #[test]
    fn every_way_to_add_a_machine_reads_as_an_address_and_maybe_a_code() {
        let target = |address: &str, code: Option<&str>| {
            pairing_target(address, code).map(|(url, code)| (url.to_string(), code))
        };
        let link = "https://box.tail1.ts.net/settings/machines#tendly-pair=ab12CD34ef56";
        let invite = Some("ab12CD34ef56".to_owned());
        assert_eq!(
            target(link, None).unwrap(),
            ("https://box.tail1.ts.net/".into(), invite.clone())
        );
        // The code typed apart is the same invite, and agreeing with the link is fine.
        assert_eq!(target(link, Some(" AB12CD34EF56 ")).unwrap().1, invite);
        assert!(target(link, Some("OTHER")).is_err());
        // An address alone, with or without a scheme.
        assert_eq!(
            target(" 192.168.0.5:28789 ", Some("X1")).unwrap(),
            ("http://192.168.0.5:28789/".into(), Some("X1".into()))
        );
        assert_eq!(
            target("[fd00::5]:28789", Some("X1")).unwrap().0,
            "http://[fd00::5]:28789/"
        );
        assert_eq!(
            target("https://box.tail1.ts.net/", None).unwrap(),
            ("https://box.tail1.ts.net/".into(), None)
        );
        assert_eq!(target("box.tail1.ts.net", Some("  ")).unwrap().1, None);
        assert!(target("https://box/#tendly-pair=", None).is_err());
        assert!(target("box", Some("X 1")).is_err());
        assert!(target("", Some("X1")).is_err());
        assert!(target("not a link", None).is_err());
        assert!(target("ftp://box/#tendly-pair=x", None).is_err());
    }

    #[test]
    fn an_invite_is_good_once_and_guessing_has_a_budget() {
        let peers = Peers::default();
        let code = peers.invite(Grant::Spawn);
        assert_eq!(
            peers.redeem_invite(&code.to_ascii_lowercase()),
            Some(Grant::Spawn)
        );
        assert_eq!(peers.redeem_invite(&code), None, "used already");
        let open = peers.invite(Grant::View);
        for _ in 0..INVITE_FAILURES {
            assert_eq!(peers.redeem_invite("WRONGWRONG00"), None);
        }
        assert_eq!(
            peers.redeem_invite(&open),
            None,
            "withdrawn after too many guesses"
        );
    }

    fn peer(name: &str, url: Option<&str>) -> Peer {
        Peer {
            id: Uuid::new_v4(),
            name: name.into(),
            url: url.map(str::to_owned),
            token: None,
            inbound: String::new(),
            grant: Grant::View,
            granted: None,
            paired_at: String::new(),
            lan: None,
            away: None,
            set: None,
            old: None,
            both_ways: None,
        }
    }

    #[test]
    fn a_signed_identity_is_bound_to_both_keys_of_one_pairing() {
        let path = std::env::temp_dir().join(format!("tendly-identity-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        let signer = Peers::new(&path);
        let receiver = Peers::default();
        let mut there = peer("Here", None);
        there.token = Some(secret("tdp_"));
        let mut here = peer("There", None);
        here.token = Some(secret("tdp_"));
        here.inbound = digest(there.token.as_ref().unwrap());
        there.inbound = digest(here.token.as_ref().unwrap());
        let proof = signer.proof(&there).unwrap();
        let old = here.id;
        receiver.remember_identity(&here, &proof);
        assert!(receiver.links().identities.contains_key(&old));
        here.id = Uuid::new_v4();
        here.inbound = digest(&secret("tdp_"));
        receiver.remember_identity(&here, &proof);
        assert!(!receiver.links().identities.contains_key(&here.id));
        here.inbound = digest(there.token.as_ref().unwrap());
        here.token = Some(secret("tdp_"));
        receiver.remember_identity(&here, &proof);
        assert!(!receiver.links().identities.contains_key(&here.id));
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_machine_is_named_by_id_name_or_host_ignoring_case() {
        let peers = [
            peer("Linux Box", Some("https://box.tail1.ts.net/")),
            peer("studio", Some("http://192.168.0.9:28789/")),
            peer("phone-only", None),
        ];
        let named = |name: &str| named_in(&peers, name).map(|peer| peer.name.as_str());
        assert_eq!(named(&peers[1].id.to_string()), Some("studio"));
        assert_eq!(named("linux box"), Some("Linux Box"));
        assert_eq!(
            named("BOX"),
            Some("Linux Box"),
            "the tailnet name's first label"
        );
        assert_eq!(named("box.tail1.ts.net"), Some("Linux Box"));
        assert_eq!(named("192.168.0.9"), Some("studio"));
        assert_eq!(named("phone-only"), Some("phone-only"));
        assert_eq!(named("tail1"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn ticket_machine_executor_is_one_that_machine_offers() {
        let id = Uuid::new_v4();
        let ticket = |changes: Value| -> tendly_domain::Ticket {
            let mut ticket = json!({
                "id": Uuid::new_v4(), "requirement_id": Uuid::new_v4(), "key": "A", "title": "A",
                "task": "Do it", "provider": "codex", "endpoint_id": id,
                "workspace_id": Uuid::new_v4(), "deliverable": "code", "stage": "queued",
                "isolated": true, "scope": [], "depends_on": [], "acceptance": [],
                "created_by": "brain", "routing": {},
                "created_at": "2026-11-11T00:00:00Z", "updated_at": "2026-11-11T00:00:00Z",
            });
            for (key, value) in changes.as_object().unwrap() {
                ticket[key] = value.clone();
            }
            serde_json::from_value(ticket).unwrap()
        };
        let host = TicketHost {
            name: "studio".into(),
            endpoints: Ok(vec![json!({
                "id": id, "name": "work", "provider": "codex", "usable": true,
                "default_model": "plain",
                "models": [{ "id": "plain" }],
            })]),
        };
        let check = |changes: Value| host.check(&ticket(changes));
        assert_eq!(check(json!({})).unwrap(), None);
        assert_eq!(check(json!({ "model": "plain" })).unwrap(), None);
        assert!(check(json!({ "model": "other" })).is_err());
        assert!(check(json!({ "provider": "pi" })).is_err());
        assert!(check(json!({ "endpoint_id": Uuid::new_v4() })).is_err());
        // Unlisted, only what the ticket itself says is checked.
        let away = TicketHost {
            name: "studio".into(),
            endpoints: Err("not checked".into()),
        };
        let said = away.check(&ticket(json!({ "model": "other" }))).unwrap();
        assert_eq!(said.as_deref(), Some("not checked"));
        assert!(away.check(&ticket(json!({ "endpoint_id": null }))).is_err());
        assert!(
            away.check(&ticket(json!({ "effort": "enormous" })))
                .is_err()
        );
    }

    #[test]
    fn ticket_machine_name_must_mean_one_machine() {
        let peers = [
            peer("box", Some("https://one.tail1.ts.net/")),
            peer("Box", Some("https://two.tail1.ts.net/")),
            peer("studio", Some("https://mac.tail1.ts.net/")),
            peer("laptop", Some("https://mac.tail2.ts.net/")),
            peer("mini", Some("https://studio.tail1.ts.net/")),
        ];
        let named = |name: &str| only_in(&peers, name);
        assert!(named("BOX").is_err(), "two of that name");
        assert!(named("mac").is_err(), "two hosts of that first label");
        assert_eq!(named("one").unwrap(), peers[0].id);
        assert_eq!(named("mac.tail2.ts.net").unwrap(), peers[3].id);
        assert_eq!(
            named("studio").unwrap(),
            peers[2].id,
            "a name before a host"
        );
        assert_eq!(named(&peers[1].id.to_string()).unwrap(), peers[1].id);
        assert!(named("nowhere").is_err());

        // A machine that calls itself by another's id is not that one, whichever
        // of them was paired first.
        let id = peers[2].id;
        let mut posing = peers[..3].to_vec();
        posing[0].name = id.to_string();
        for _ in 0..2 {
            assert_eq!(only_in(&posing, &id.to_string()).unwrap(), id);
            assert_eq!(named_in(&posing, &id.to_string()).unwrap().id, id);
            posing.reverse();
        }
    }

    #[test]
    fn the_configured_address_wins_then_the_tailnet_then_a_reachable_page() {
        let tailnet = || Some("https://mac.tail1.ts.net/".to_owned());
        let lan = || Some("http://192.168.0.5:28789/".to_owned());
        assert_eq!(
            choose_url(
                configured("https://tendly.example.com/app?x#y"),
                tailnet(),
                lan(),
                None
            )
            .as_deref(),
            Some("https://tendly.example.com/"),
            "a base address, whatever was pasted"
        );
        assert_eq!(
            choose_url(configured("  "), tailnet(), lan(), None).as_deref(),
            Some("https://mac.tail1.ts.net/")
        );
        assert_eq!(
            choose_url(
                configured("not a url"),
                None,
                None,
                Some("http://192.168.0.5:28789/settings")
            )
            .as_deref(),
            Some("http://192.168.0.5:28789/")
        );
        assert_eq!(
            choose_url(None, None, lan(), Some("http://localhost:28789")),
            lan(),
            "the page being localhost does not make the machine unreachable"
        );
        assert_eq!(
            choose_url(None, None, None, Some("http://127.0.0.1:28789")),
            None
        );
        assert_eq!(choose_url(None, None, None, None), None);
    }

    #[test]
    fn a_lan_address_leads_back_only_from_a_lan() {
        let near = Some("192.168.0.9".parse().unwrap());
        let lan = Some("http://192.168.0.5:28789/");
        assert!(leads_back(lan, near));
        assert!(!leads_back(lan, None), "the target is not on this LAN");
        assert!(leads_back(Some("https://mac.tail1.ts.net/"), None));
        assert!(!leads_back(None, near) && !leads_back(None, None));
    }

    #[test]
    fn an_address_set_there_goes_before_the_others() {
        let mut peer = peer("box", Some("https://box.tail1.ts.net/"));
        peer.lan = Some("http://192.168.0.9:1/".into());
        peer.set = Some("https://box.example.com/".into());
        assert_eq!(
            peer.addresses(),
            [
                "https://box.example.com/",
                "http://192.168.0.9:1/",
                "https://box.tail1.ts.net/"
            ]
        );
    }

    #[test]
    fn an_invite_leads_to_the_network_the_page_is_open_on() {
        let tailnet = || Some("https://mac.tail1.ts.net/".to_owned());
        let page = Some("http://192.168.0.5:28789");
        assert_eq!(
            invite_url(None, tailnet(), page).as_deref(),
            Some("http://192.168.0.5:28789/")
        );
        assert_eq!(
            invite_url(None, tailnet(), Some("https://mac.tail1.ts.net")),
            tailnet()
        );
        assert_eq!(
            invite_url(None, tailnet(), Some("http://localhost:28789")),
            tailnet()
        );
        assert_eq!(invite_url(None, None, Some("http://localhost:28789")), None);
        let set = || Some("https://tendly.example.com/".to_owned());
        assert_eq!(invite_url(set(), tailnet(), page), set());
    }

    #[test]
    fn an_invite_has_a_link_for_every_address_there_is() {
        let (lan, tailnet) = ("http://192.168.0.5:28789/", "https://mac.tail1.ts.net/");
        let set = "https://tendly.example.com/";
        let (local, at_lan) = ("http://localhost:28789", "http://192.168.0.5:28789");
        let urls = |set: Option<&str>, tailnet: Option<&str>, lan: Option<&str>, page: &str| {
            let own = |url: Option<&str>| url.map(str::to_owned);
            invite_urls(own(set), own(tailnet), own(lan), Some(page))
        };
        let is = |first: &str, all: &[(&'static str, &str)]| {
            let all = all.iter().map(|(kind, url)| (*kind, (*url).to_owned()));
            Some((first.to_owned(), all.collect::<Vec<_>>()))
        };
        // Listening on loopback, with and without Tailscale.
        assert_eq!(
            urls(None, Some(tailnet), None, local),
            is(tailnet, &[("tailnet", tailnet)])
        );
        assert_eq!(urls(None, None, None, local), None);
        // On the LAN alone, wherever the page is open.
        for page in [local, at_lan] {
            assert_eq!(urls(None, None, Some(lan), page), is(lan, &[("lan", lan)]));
        }
        // Both; the first is as it was when there was one link only.
        let both = [("lan", lan), ("tailnet", tailnet)];
        assert_eq!(
            urls(None, Some(tailnet), Some(lan), local),
            is(tailnet, &both)
        );
        assert_eq!(urls(None, Some(tailnet), Some(lan), at_lan), is(lan, &both));
        // With one set, which goes first; and once only when it is another too.
        assert_eq!(
            urls(Some(set), Some(tailnet), Some(lan), at_lan),
            is(set, &[("public", set), both[0], both[1]])
        );
        assert_eq!(
            urls(Some(lan), None, Some(lan), local),
            is(lan, &[("public", lan)])
        );
        // The address the page is open at says which of the LAN's works.
        let other = "http://10.0.0.5:28789/";
        assert_eq!(
            urls(None, None, Some(lan), "http://10.0.0.5:28789"),
            is(other, &[("lan", other)])
        );
        // Open at a name nothing here knows, that stays the first.
        let named = "http://box.local:28789/";
        assert_eq!(
            urls(None, None, Some(lan), "http://box.local:28789"),
            is(named, &[("page", named), ("lan", lan)])
        );
        let tail_ip = "http://100.64.0.1:28789/";
        assert_eq!(
            urls(None, None, None, "http://100.64.0.1:28789"),
            is(tail_ip, &[("tailnet", tail_ip)])
        );
    }

    #[test]
    fn three_tools_take_a_machine_and_the_list_names_them() {
        let tools = crate::agent::tools();
        let schema = |name: &str| {
            tools
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("{name}"))["inputSchema"]
                .clone()
        };
        for name in ["tendly_list", "tendly_spawn", "tendly_session"] {
            assert!(schema(name)["properties"]["machine"].is_object(), "{name}");
        }
        assert!(schema("tendly_spawn")["properties"]["workspace"].is_object());
        for name in [
            "tendly_status",
            "tendly_show",
            "tendly_endpoint",
            "tendly_canvas",
        ] {
            assert!(
                schema(name)["properties"].get("machine").is_none(),
                "{name}"
            );
        }
        assert!(
            schema("tendly_machines")["properties"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        assert!(crate::agent::INSTRUCTIONS.contains("tendly_machines"));
    }

    #[test]
    fn an_invite_left_too_long_is_not_good() {
        let peers = Peers::default();
        let code = peers.invite(Grant::View);
        peers.0.invites.lock().unwrap()[0].until = Instant::now() - Duration::from_secs(1);
        assert_eq!(peers.redeem_invite(&code), None);
    }

    #[test]
    fn only_three_invites_are_open_at_once_the_oldest_going_first() {
        let peers = Peers::default();
        let codes: Vec<_> = (0..4).map(|_| peers.invite(Grant::View)).collect();
        assert_eq!(peers.redeem_invite(&codes[0]), None);
        for code in &codes[1..] {
            assert_eq!(peers.redeem_invite(code), Some(Grant::View));
        }
    }

    #[test]
    fn a_ticket_signs_in_once() {
        let peers = Peers::default();
        let ticket = peers.ticket();
        assert!(peers.redeem_ticket(&ticket));
        assert!(!peers.redeem_ticket(&ticket));
        assert!(!peers.redeem_ticket("tdt_guess"));
    }

    #[test]
    fn only_an_address_another_machine_could_reach_is_offered() {
        for (page, offered) in [
            ("http://127.0.0.1:28789", false),
            ("http://localhost:28789", false),
            ("http://[::1]:28789", false),
            ("http://0.0.0.0:28789", false),
            ("http://192.168.0.5:28789", true),
            ("https://box.example.com", true),
        ] {
            let url = url::Url::parse(page).unwrap();
            assert_eq!(reachable_elsewhere(&url), offered, "{page}");
        }
    }

    #[test]
    fn which_session_started_which_survives_a_restart_on_either_side() {
        let dir = std::env::temp_dir().join(format!("tendly-peers-{}", Uuid::new_v4()));
        let (here, there, machine) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        {
            let peers = Peers::new(&dir);
            peers.adopt(there, machine);
            peers.started(here, machine, "remote-1");
            peers.let_start_elsewhere(here);
            peers.let_start_elsewhere(here);
        }
        let reloaded = Peers::new(&dir);
        assert!(
            reloaded.started_by_peer(there),
            "a peer's session still cannot start more"
        );
        assert_eq!(reloaded.children_of(machine), [there]);
        assert!(reloaded.started_there(here, machine, "remote-1"));
        assert!(
            !reloaded.started_there(there, machine, "remote-1"),
            "only by the session that started it"
        );
        assert!(reloaded.may_start_elsewhere(here) && !reloaded.may_start_elsewhere(there));
        assert_eq!(reloaded.links().remote_spawners.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(LINKS_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_file_an_older_version_wrote_is_read() {
        let old = json!([{
            "id": Uuid::new_v4(), "name": "box", "url": "https://box.tail1.ts.net/",
            "token": "theirs", "inbound": "00", "grant": "view", "granted": "spawn",
            "paired_at": "2026-01-01T00:00:00Z",
        }]);
        let read: Vec<Peer> = serde_json::from_value(old).unwrap();
        assert_eq!(read[0].addresses(), ["https://box.tail1.ts.net/"]);
        assert_eq!(read[0].old, None, "not known, so not assumed");
        assert_eq!(read[0].both_ways, None);
        // Nothing is written that was not known, and an older version reads
        // past what is.
        let written = serde_json::to_value(&read[0]).unwrap();
        assert!(written.get("both_ways").is_none(), "{written}");
        let mut known = read[0].clone();
        known.both_ways = Some(true);
        let written = serde_json::to_value(&known).unwrap();
        assert_eq!(written["both_ways"], true);
        let again: Peer = serde_json::from_value(written).unwrap();
        assert_eq!(again.both_ways, Some(true));
    }

    #[test]
    fn keys_are_kept_owner_only_and_recognised_by_their_hash_alone() {
        let dir = std::env::temp_dir().join(format!("tendly-peers-{}", Uuid::new_v4()));
        let peers = Peers::new(&dir);
        let key = secret("tdp_");
        let peer = Peer {
            id: Uuid::new_v4(),
            name: "box".into(),
            url: None,
            token: Some("theirs".into()),
            inbound: digest(&key),
            grant: Grant::View,
            granted: None,
            paired_at: String::new(),
            lan: None,
            away: None,
            set: None,
            old: None,
            both_ways: None,
        };
        peers.change(|all| all.push(peer)).unwrap();
        let saved = std::fs::read_to_string(dir.join(STATE_FILE)).unwrap();
        assert!(
            !saved.contains(&key),
            "the key it presents here is never written"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(STATE_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let reloaded = Peers::new(&dir);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {key}").parse().unwrap(),
        );
        assert!(reloaded.is_peer_request(&headers));
        headers.insert(header::AUTHORIZATION, "Bearer tdp_other".parse().unwrap());
        assert!(!reloaded.is_peer_request(&headers));
        std::fs::remove_dir_all(dir).ok();
    }
}
