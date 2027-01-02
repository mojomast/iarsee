//! One volatile decision per request. Nothing in this module can issue a
//! request, obtain a credential from custody or write to the clipboard.
use super::{
    adapter::*,
    worker::{self, Host, Profile},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use irc_mailbox::persistent::Binding;
use std::sync::{Arc, Mutex};

const ENDPOINT: &str = "iarsee-mailbox-endpoint-v1.";
const PACKAGE: &str = "iarsee-mailbox-package-v1.";

fn decode(code: &str, prefix: &str, max: usize) -> Option<Vec<u8>> {
    if code.len() > max {
        return None;
    }
    B64.decode(code.trim().strip_prefix(prefix)?).ok()
}

pub(super) fn endpoint(binding: &Binding) -> Option<String> {
    let code = format!(
        "{ENDPOINT}{}",
        B64.encode(serde_json::to_vec(binding).ok()?)
    );
    (code.len() <= 32768).then_some(code)
}

pub(super) fn parse_endpoint(code: &str) -> Option<Binding> {
    let binding = serde_json::from_slice(&decode(code, ENDPOINT, 32768)?).ok()?;
    (endpoint(&binding)? == code.trim()).then_some(binding)
}

pub(super) fn tls(card: &str) -> Option<Pin> {
    iarsee_direct::fingerprint(card).ok()
}

pub(super) fn mls(binding: &Binding) -> Option<Pin> {
    Some(worker::hash(&serde_json::to_vec(&binding.pin).ok()?))
}

pub(super) fn registration(local: &Binding, peer: &Binding) -> Option<String> {
    if local.role == peer.role {
        return None;
    }
    let (a, b) = if local.role == Role::Sender {
        (local, peer)
    } else {
        (peer, local)
    };
    let bytes = irc_mailbox::registration(&a.card, a.pin.clone(), &b.card, b.pin.clone()).ok()?;
    String::from_utf8(bytes).ok()
}

pub(super) fn route(owner: Pin, local: &Binding, peer: &Binding, service: &str) -> Option<Route> {
    registration(local, peer)?;
    let (a, b) = if local.role == Role::Sender {
        (local, peer)
    } else {
        (peer, local)
    };
    let route = Route {
        desktop: owner,
        local: local.role,
        service: tls(service)?,
        sender_tls: tls(&a.card)?,
        recipient_tls: tls(&b.card)?,
        sender_mls: mls(a)?,
        recipient_mls: mls(b)?,
    };
    route.valid(owner).then_some(route)
}

pub(super) struct Invitation {
    pub address: std::net::SocketAddr,
    pub text: Text,
}

impl Invitation {
    pub fn parse(text: Text, route: Route) -> Option<Self> {
        // The library verifies both pins and expiry again at dispatch.
        let (address, service, guest) = iarsee_direct::inspect(&text).ok()?;
        let local = match route.local {
            Role::Sender => route.sender_tls,
            Role::Recipient => route.recipient_tls,
        };
        (address.ip().is_loopback()
            && address.port() != 0
            && service == route.service
            && guest == local)
            .then_some(Self { address, text })
    }
}

pub(super) struct Package {
    pub id: u64,
    pub bytes: Vec<u8>,
}

fn pins(route: Route) -> [Pin; 5] {
    [
        route.service,
        route.sender_tls,
        route.sender_mls,
        route.recipient_tls,
        route.recipient_mls,
    ]
}

impl Package {
    pub fn encode(&self, route: Route) -> Option<String> {
        let mut data = Vec::with_capacity(168 + self.bytes.len());
        for pin in pins(route) {
            data.extend(pin);
        }
        data.extend(self.id.to_be_bytes());
        data.extend(&self.bytes);
        (route.local == Role::Recipient && self.id > 0 && (1..=8192).contains(&self.bytes.len()))
            .then(|| format!("{PACKAGE}{}", B64.encode(data)))
    }

    pub fn parse(code: &str, snapshot: &Snapshot) -> Option<Self> {
        let data = decode(code, PACKAGE, 12288)?;
        if snapshot.scope.route.local != Role::Sender
            || !(169..=8360).contains(&data.len())
            || data[..160] != pins(snapshot.scope.route).concat()
        {
            return None;
        }
        let id = u64::from_be_bytes(data[160..168].try_into().ok()?);
        (id > snapshot.floor).then(|| Self {
            id,
            bytes: data[168..].to_vec(),
        })
    }
}

pub(super) enum Decision {
    Contact(Call, Text),
    Seal(Package),
    Export(Vec<u8>),
}

#[derive(Clone, Default)]
pub(super) struct Slot(Arc<Mutex<Option<Decision>>>);
impl Slot {
    pub fn put(&self, input: Decision) -> bool {
        let Ok(mut slot) = self.0.try_lock() else {
            return false;
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some(input);
        true
    }
    pub fn take(&self) -> Option<Decision> {
        self.0.try_lock().ok()?.take()
    }
    pub fn wrap(&self, inner: Box<dyn Host>) -> Box<dyn Host> {
        Box::new(Volatile {
            slot: self.clone(),
            inner,
        })
    }
}

struct Volatile {
    slot: Slot,
    inner: Box<dyn Host>,
}
impl Host for Volatile {
    fn retained(&self, profile: &Profile) -> Option<u64> {
        self.inner.retained(profile)
    }
    fn advance(&mut self, profile: &Profile, old: u64, new: u64) -> bool {
        self.inner.advance(profile, old, new)
    }
    fn take_invitation(&mut self, call: Call) -> Option<Text> {
        match self.slot.take() {
            Some(Decision::Contact(expected, text)) if call == expected => Some(text),
            _ => None,
        }
    }
    fn take_package(&mut self) -> Option<(u64, Vec<u8>)> {
        match self.slot.take() {
            Some(Decision::Seal(package)) => Some((package.id, package.bytes)),
            _ => None,
        }
    }
    fn save_package(&mut self, bytes: Vec<u8>) -> bool {
        (1..=8192).contains(&bytes.len()) && self.slot.put(Decision::Export(bytes))
    }
}
