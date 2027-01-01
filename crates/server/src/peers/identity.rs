//! Recognise an installation across pairings without carrying over any grant.
//! The first authenticated hello pins its public key to the pairing id. Each
//! side signs both fresh pairing keys in sender order, so copying a name,
//! public key or even a whole earlier hello cannot claim a ticket.
//! Older peers ignore the header and extra response field.

use super::{Peer, Peers, digest};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use uuid::Uuid;

pub(super) const CAPABILITY: &str = "x-tendly-identity-version";
pub(super) const HEADER: &str = "x-tendly-identity";

fn message(issued: &str, received: &str) -> String {
    format!("Tendly peer identity v1\n{issued}\n{received}")
}

impl Peers {
    fn signing_key(&self) -> Option<Ed25519KeyPair> {
        let dir = self.0.path.parent()?;
        let path = dir.join("peer-identity");
        if !path.try_exists().ok()? {
            let key = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).ok()?;
            crate::providers::write_private(&path, &STANDARD.encode(key.as_ref())).ok()?;
        }
        let saved = STANDARD.decode(std::fs::read(path).ok()?).ok()?;
        Ed25519KeyPair::from_pkcs8(&saved).ok()
    }

    pub(super) fn proof(&self, peer: &Peer) -> Option<String> {
        let key = self
            .0
            .identity
            .get_or_init(|| {
                let key = self.signing_key();
                if key.is_none() {
                    tracing::warn!("could not load the machine key for recognising new pairings");
                }
                key
            })
            .as_ref()?;
        let text = message(&peer.inbound, &digest(peer.token.as_deref()?));
        let signature = key.sign(text.as_bytes());
        Some(STANDARD.encode([key.public_key().as_ref(), signature.as_ref()].concat()))
    }

    pub(super) fn introduce_identity(&self, peer: &Peer, answer: &mut serde_json::Value) {
        if let Some(proof) = self.proof(peer) {
            answer["identity_version"] = serde_json::json!(1);
            answer["identity"] = serde_json::json!(proof);
        }
    }

    pub(super) fn check_identity(&self, peer: &Peer, answer: &serde_json::Value) {
        if answer["identity_version"] == 1
            && let Some(proof) = answer["identity"].as_str()
        {
            self.remember_identity(peer, proof);
        }
    }

    pub(super) fn remember_identity(&self, peer: &Peer, proof: &str) {
        let Some(token) = &peer.token else { return };
        if self.links().identities.contains_key(&peer.id) {
            return;
        }
        let Ok(bytes) = STANDARD.decode(proof) else {
            return;
        };
        let Some((key, signature)) = bytes.split_at_checked(32) else {
            return;
        };
        let text = message(&digest(token), &peer.inbound);
        if UnparsedPublicKey::new(&ED25519, key)
            .verify(text.as_bytes(), signature)
            .is_err()
        {
            return;
        }
        self.link(|links| {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                links.identities.entry(peer.id)
            {
                entry.insert(STANDARD.encode(key));
                return true;
            }
            false
        });
        crate::scheduler::wake();
    }

    /// No guess between multiple pairings, even with the same key. Each
    /// pairing can have different permissions.
    pub(crate) fn replacement(&self, old: Uuid) -> Option<Uuid> {
        let peers = self.list();
        let links = self.links();
        let key = links.identities.get(&old)?;
        let mut matches = peers
            .iter()
            .filter(|peer| links.identities.get(&peer.id) == Some(key));
        let found = matches.next()?.id;
        (found != old && matches.next().is_none()).then_some(found)
    }
}
