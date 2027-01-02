//! The desktop owns one directed profile. Only the onboarding worker may
//! access the vault. Invitations and public packages use explicit handoff.
use super::{
    adapter::{Call, Pin, Role, Route, Text},
    worker::{Host, Keys, Profile},
};
use crate::peers::identity::mailbox::{self, Lease};
use irc_mailbox::persistent::Binding;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const INVALID: &str =
    "Mailbox pairing does not match this device. Verify both contacts and the service.";

pub(super) fn create(owner: Pin, role: Role, label: &str) -> Result<Binding, String> {
    mailbox::create(owner, role, label)
}

pub(super) fn local(owner: Pin) -> Result<Binding, String> {
    Ok(Lease::open(owner)?.record.local.clone())
}

fn route(owner: Pin, local: &Binding, peer: &Binding, service: &str) -> Result<Route, String> {
    let (from, to) = match local.role {
        Role::Sender => (local, peer),
        Role::Recipient => (peer, local),
    };
    let tls = |card: &str| iarsee_direct::fingerprint(card).map_err(|_| INVALID);
    let mls = |binding: &Binding| {
        serde_json::to_vec(&binding.pin)
            .map(|bytes| Sha256::digest(bytes).into())
            .map_err(|_| INVALID)
    };
    let r = Route {
        desktop: owner,
        local: local.role,
        service: tls(service)?,
        sender_tls: tls(&from.card)?,
        recipient_tls: tls(&to.card)?,
        sender_mls: mls(from)?,
        recipient_mls: mls(to)?,
    };
    if peer.role == local.role || !r.valid(owner) {
        return Err(INVALID.into());
    }
    Ok(r)
}

pub(super) fn pair(owner: Pin, peer: Binding, service: String) -> Result<(), String> {
    let mut lease = Lease::open(owner)?;
    route(owner, &lease.record.local, &peer, &service)?;
    if let Some((known, card)) = &lease.record.route {
        return if known == &peer && card == &service {
            Ok(())
        } else {
            Err(INVALID.into())
        };
    }
    lease.commit(Some((peer, service)), 1)
}

pub(super) fn open(owner: Pin) -> Result<(Profile, Keys, Box<dyn Host>), String> {
    let lease = Lease::open(owner)?;
    let record = &lease.record;
    let (peer, service) = record.route.as_ref().ok_or(INVALID)?;
    let profile = Profile {
        directory: lease.directory.clone(),
        local: record.local.clone(),
        peer: peer.clone(),
        service: service.clone(),
        route: route(owner, &record.local, peer, service)?,
    };
    let keys = Keys {
        identity: Zeroizing::new(record.identity),
        state: Zeroizing::new(record.state),
    };
    Ok((profile, keys, Box::new(lease)))
}

impl Host for Lease {
    fn retained(&self, p: &Profile) -> Option<u64> {
        let r = &self.record;
        let (peer, service) = r.route.as_ref()?;
        if self.directory != p.directory
            || r.local != p.local
            || peer != &p.peer
            || service != &p.service
            || route(r.owner, &r.local, peer, service).ok()? != p.route
        {
            return None;
        }
        Lease::retained(self)
    }

    fn advance(&mut self, p: &Profile, expected: u64, committed: u64) -> bool {
        Host::retained(self, p) == Some(expected)
            && self.commit(None, committed).is_ok()
            && Host::retained(self, p) == Some(committed)
    }

    fn take_invitation(&mut self, _: Call) -> Option<Text> {
        None
    }
    fn take_package(&mut self) -> Option<(u64, Vec<u8>)> {
        None
    }
    fn save_package(&mut self, _: Vec<u8>) -> bool {
        false
    }
}
