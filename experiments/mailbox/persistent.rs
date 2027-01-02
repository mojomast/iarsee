//! Sequential deliveries on one directed route. The host supplies two unique
//! random keys, exclusive directory access and an independently retained revision.
//! Never restore an old profile or lower the revision to recover an interruption.
//! Local storage and MLS work are blocking, including inside `receive`.
use crate::{
    client::{Failure, Pin, PutStatus, Recipient},
    mls::{self, Envelope, Publication},
    queue::{MAX_ITEM_BYTES, valid_size},
    transport::{Reply, Request, call_at},
};
use iarsee_direct::{Device, fingerprint};
use iarsee_private_store::Store;
use serde::{Deserialize, Serialize};
use std::{fs, net::SocketAddr, path::Path};
use zeroize::{Zeroize, Zeroizing};

mod lifecycle;
use lifecycle::History;
pub use lifecycle::{Action, MAX_RECEIPTS, MAX_RETIRED, PruneReview, Transition, Withdrawal};

// Four full JSON receipts, one locked bundle and the reviewed route.
const LIMIT: usize = 320 * 1024;
const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Role {
    Sender,
    Recipient,
}

/// Public only. Verify both cards and pins with their owners out of band.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub role: Role,
    pub card: String,
    pub pin: Pin,
}

#[derive(Debug, Eq, PartialEq)]
pub enum State {
    Unbound,
    Ready,
    Published,
    Sealed(u64),
    /// Terminal for this package. Only a reviewed replacement can proceed.
    Opening(u64),
    Accepted(u64),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Delivery {
    Empty,
    Accepted(u64),
    Recovered(u64),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Local(Failure),
    Transport(&'static str),
    Refused,
    UnexpectedReply,
}

impl From<Failure> for Error {
    fn from(value: Failure) -> Self {
        Self::Local(value)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    version: u8,
    role: Role,
    tls: Vec<u8>,
    mls: mls::Identity,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    peer: Binding,
    service: String,
}

impl Route {
    fn validate(&self, local: &Binding) -> Result<(), Failure> {
        let peer = &self.peer;
        if local.role == peer.role
            || self.service.len() > MAX_ITEM_BYTES
            || peer.card.len() > MAX_ITEM_BYTES
        {
            return Err(Failure::Route);
        }
        let (from, to) = match local.role {
            Role::Sender => (local, peer),
            Role::Recipient => (peer, local),
        };
        crate::registration(&from.card, from.pin.clone(), &to.card, to.pin.clone())
            .map_err(|_| Failure::Route)?;
        let service = fingerprint(&self.service).map_err(|_| Failure::Route)?;
        for endpoint in [local, peer] {
            if fingerprint(&endpoint.card).map_err(|_| Failure::Route)? == service {
                return Err(Failure::Route);
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Body(Vec<u8>);

impl Drop for Body {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
enum Phase {
    Unbound,
    Ready,
    Published(Box<Publication>),
    Sealed(Envelope),
    Opening(Box<Publication>, Envelope),
    Accepted(Envelope, Body),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    local: Binding,
    route: Option<Route>,
    phase: Phase,
    // Omission preserves the exact v1 encoding used by `current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history: Option<History>,
}

fn valid(wire: &Envelope) -> bool {
    wire.id != 0 && valid_size(wire)
}

impl Snapshot {
    fn validate(&self, revision: u64) -> Result<(), Failure> {
        if let Some(route) = &self.route {
            route.validate(&self.local)?;
        } else if !matches!(self.phase, Phase::Unbound) {
            return Err(Failure::Route);
        }
        match (self.version, &self.history) {
            (VERSION, None) => (),
            (2, Some(history)) => return history.validate(self, revision),
            _ => return Err(Failure::Invalid),
        }
        match (&self.phase, revision, self.local.role) {
            (Phase::Unbound, 1, _) if self.route.is_none() => Ok(()),
            (Phase::Ready, 2, _) => Ok(()),
            (Phase::Published(bundle), 3, Role::Recipient) => {
                let package = bundle
                    .public(&self.local.pin)
                    .map_err(|_| Failure::Invalid)?;
                if package.len() > MAX_ITEM_BYTES {
                    return Err(Failure::Full);
                }
                Ok(())
            }
            (Phase::Sealed(wire), 3, Role::Sender)
            | (Phase::Opening(_, wire), 4, Role::Recipient)
                if valid(wire) =>
            {
                Ok(())
            }
            (Phase::Accepted(wire, body), 5, Role::Recipient)
                if valid(wire) && (1..=4096).contains(&body.0.len()) =>
            {
                Ok(())
            }
            _ => Err(Failure::Invalid),
        }
    }
}

fn encode(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut buf = Zeroizing::new(vec![0; LIMIT]);
    let mut rest = buf.as_mut_slice();
    serde_json::to_writer(&mut rest, value).map_err(|_| Failure::Full)?;
    let used = LIMIT - rest.len();
    buf.truncate(used);
    Ok(buf)
}

fn read(store: &Store, revision: u64) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let (actual, bytes) = store
        .read()
        .map_err(|_| Failure::Storage)?
        .ok_or(Failure::Invalid)?;
    let bytes = Zeroizing::new(bytes);
    if actual != revision {
        return Err(Failure::Conflict);
    }
    if bytes.len() > LIMIT {
        return Err(Failure::Full);
    }
    Ok(bytes)
}

fn write(store: &mut Store, revision: u64, bytes: &[u8]) -> Result<(), Failure> {
    store.commit(revision, bytes).map_err(|error| match error {
        iarsee_private_store::Error::Conflict { .. } => Failure::Conflict,
        _ => Failure::Storage,
    })?;
    if read(store, revision + 1)?.as_slice() != bytes {
        return Err(Failure::Conflict);
    }
    Ok(())
}

fn check(dir: &Path, identity: &[u8; 32], state: &[u8; 32]) -> Result<(), Failure> {
    if identity == state || *identity == [0; 32] || *state == [0; 32] {
        return Err(Failure::Invalid);
    }
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Err(Failure::Storage);
    }
    Ok(())
}

pub struct Endpoint {
    tls: Device,
    mls: mls::Device,
    store: Store,
    revision: u64,
    snapshot: Snapshot,
    uncertain: bool,
}

/// Dropping the review leaves the endpoint unbound.
#[must_use]
pub struct Review<'a> {
    endpoint: &'a mut Endpoint,
    route: Route,
}

impl Review<'_> {
    pub fn bindings(&self) -> (&Binding, &Binding, &str) {
        (
            self.endpoint.binding(),
            &self.route.peer,
            &self.route.service,
        )
    }

    /// Only after independent verification of the exact displayed values.
    pub fn confirm(self) -> Result<(), Failure> {
        self.endpoint.snapshot.route = Some(self.route);
        self.endpoint.advance(Phase::Ready)
    }
}

impl Endpoint {
    /// Creates revision 1. Refuses partial initialization and existing files.
    pub fn create(
        dir: &Path,
        identity: &[u8; 32],
        state: &[u8; 32],
        role: Role,
        label: &str,
    ) -> Result<Self, Failure> {
        check(dir, identity, state)?;
        let mls = Recipient::generate(label)?.0;
        let tls = Device::generate().map_err(|_| Failure::NeedsNewSession)?;
        let local = Binding {
            role,
            card: tls.card(),
            pin: mls.pin(),
        };
        let id = dir.join("identity.sqlite");
        let data = dir.join("endpoint.sqlite");
        for path in [&id, &data] {
            if path.try_exists().map_err(|_| Failure::Storage)? {
                return Err(Failure::Conflict);
            }
        }
        for path in [&id, &data] {
            let mut options = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|_| Failure::Storage)?;
        }
        let mut secret = Identity {
            version: VERSION,
            role,
            tls: tls.export().to_vec(),
            mls: mls.into_identity(),
        };
        let encoded = encode(&secret);
        secret.tls.zeroize();
        write(
            &mut Store::open(&id, *identity).map_err(|_| Failure::Storage)?,
            0,
            &encoded?,
        )?;
        let initial = Snapshot {
            version: VERSION,
            local,
            route: None,
            phase: Phase::Unbound,
            history: None,
        };
        write(
            &mut Store::open(&data, *state).map_err(|_| Failure::Storage)?,
            0,
            &encode(&initial)?,
        )?;
        Self::open_existing(dir, identity, state, role, None, 1)
    }

    /// `service` must be absent at revision 1 and exactly match thereafter.
    /// A storage error requires independent reconciliation before reuse.
    pub fn open_existing(
        dir: &Path,
        identity: &[u8; 32],
        state: &[u8; 32],
        role: Role,
        service: Option<&str>,
        revision: u64,
    ) -> Result<Self, Failure> {
        check(dir, identity, state)?;
        let open = |name: &str, key| {
            let path = dir.join(name);
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                return Err(Failure::Storage);
            }
            Store::open_existing(&path, key).map_err(|_| Failure::Storage)
        };
        let bytes = read(&open("identity.sqlite", *identity)?, 1)?;
        let mut secret: Identity = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
        let tls = Device::restore(&secret.tls);
        secret.tls.zeroize();
        let tls = tls.map_err(|_| Failure::Invalid)?;
        let mls = mls::Device::restore(secret.mls).map_err(|_| Failure::Invalid)?;
        let store = open("endpoint.sqlite", *state)?;
        let snapshot: Snapshot =
            serde_json::from_slice(&read(&store, revision)?).map_err(|_| Failure::Invalid)?;
        if secret.version != VERSION
            || secret.role != role
            || snapshot.local.role != role
            || snapshot.local.card != tls.card()
            || snapshot.local.pin != mls.pin()
            || snapshot.route.as_ref().map(|r| r.service.as_str()) != service
        {
            return Err(Failure::Route);
        }
        snapshot.validate(revision)?;
        Ok(Self {
            tls,
            mls,
            store,
            snapshot,
            revision,
            uncertain: false,
        })
    }

    pub fn binding(&self) -> &Binding {
        &self.snapshot.local
    }

    /// Check the independently reviewed, ordered route before acting on a
    /// reopened endpoint. Keep the host's exclusive profile lease throughout.
    /// This reauthenticates the current snapshot and never provisions a route.
    pub fn verify_route(
        &self,
        local: &Binding,
        peer: &Binding,
        service: &str,
    ) -> Result<(), Failure> {
        let route = self.route(local.role)?;
        if self.binding() != local || &route.peer != peer || route.service != service {
            return Err(Failure::Route);
        }
        route.validate(local)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn current(&self) -> Result<(), Failure> {
        if self.uncertain {
            return Err(Failure::Storage);
        }
        if read(&self.store, self.revision)? != encode(&self.snapshot)? {
            return Err(Failure::Conflict);
        }
        Ok(())
    }

    pub fn state(&self) -> Result<State, Failure> {
        self.current()?;
        Ok(match &self.snapshot.phase {
            Phase::Unbound => State::Unbound,
            Phase::Ready => State::Ready,
            Phase::Published(_) => State::Published,
            Phase::Sealed(w) => State::Sealed(w.id),
            Phase::Opening(_, w) => State::Opening(w.id),
            Phase::Accepted(w, _) => State::Accepted(w.id),
        })
    }

    fn advance(&mut self, phase: Phase) -> Result<(), Failure> {
        self.snapshot.phase = phase;
        self.commit()
    }

    fn commit(&mut self) -> Result<(), Failure> {
        self.uncertain = true;
        if let Some(history) = &mut self.snapshot.history {
            history.revision = self.revision + 1;
        }
        self.snapshot.validate(self.revision + 1)?;
        write(&mut self.store, self.revision, &encode(&self.snapshot)?)?;
        self.revision += 1;
        self.uncertain = false;
        Ok(())
    }

    pub fn review(&mut self, peer: Binding, service: &str) -> Result<Review<'_>, Failure> {
        if self.state()? != State::Unbound {
            return Err(Failure::Conflict);
        }
        if service.len() > MAX_ITEM_BYTES {
            return Err(Failure::Full);
        }
        let route = Route {
            peer,
            service: service.into(),
        };
        route.validate(self.binding())?;
        Ok(Review {
            endpoint: self,
            route,
        })
    }

    fn route(&self, role: Role) -> Result<&Route, Failure> {
        self.current()?;
        if role != self.binding().role {
            return Err(Failure::Route);
        }
        self.snapshot.route.as_ref().ok_or(Failure::Route)
    }

    /// Re-export only the same public package until opening starts.
    pub fn publish(&mut self) -> Result<Vec<u8>, Failure> {
        self.route(Role::Recipient)?;
        if matches!(self.snapshot.phase, Phase::Ready) {
            let bundle = self
                .mls
                .publication()
                .map_err(|_| Failure::NeedsNewSession)?;
            self.advance(Phase::Published(Box::new(bundle)))?;
        }
        let Phase::Published(bundle) = &self.snapshot.phase else {
            return Err(Failure::Conflict);
        };
        bundle
            .public(&self.binding().pin)
            .map_err(|_| Failure::Invalid)
    }

    pub fn seal(&mut self, package: &[u8], id: u64, body: &[u8]) -> Result<(), Failure> {
        let recipient = self.route(Role::Sender)?.peer.pin.clone();
        if !matches!(self.snapshot.phase, Phase::Ready) {
            return Err(Failure::Conflict);
        }
        if id == 0
            || !(1..=4096).contains(&body.len())
            || !(1..=MAX_ITEM_BYTES).contains(&package.len())
        {
            return Err(Failure::Invalid);
        }
        if let Some(history) = &self.snapshot.history {
            if id <= history.floor {
                return Err(Failure::Conflict);
            }
            if history.retired.len() >= MAX_RETIRED {
                return Err(Failure::Full);
            }
            let reference = self
                .mls
                .package_reference(&recipient, package)
                .map_err(|error| match error {
                    mls::Error::WrongRecipient => Failure::Route,
                    _ => Failure::Invalid,
                })?;
            if history.retired.contains(&reference) {
                return Err(Failure::Conflict);
            }
        }
        let wire =
            self.mls
                .seal_once(&recipient, package, id, body)
                .map_err(|error| match error {
                    mls::Error::WrongRecipient => Failure::Route,
                    mls::Error::LocalMls => Failure::NeedsNewSession,
                    _ => Failure::Invalid,
                })?;
        if !valid(&wire) {
            return Err(Failure::Full);
        }
        self.advance(Phase::Sealed(wire))
    }

    fn sealed(&self) -> Result<(&str, &Envelope), Failure> {
        let route = self.route(Role::Sender)?;
        let Phase::Sealed(wire) = &self.snapshot.phase else {
            return Err(Failure::Conflict);
        };
        Ok((&route.service, wire))
    }

    /// Each retry uses the stored ciphertext and a fresh invitation.
    pub async fn put(&self, invite: &str) -> Result<PutStatus, Error> {
        self.submit(invite, None).await
    }

    /// Submit stored ciphertext once to the independently reviewed socket.
    pub async fn put_at(&self, invite: &str, reviewed: SocketAddr) -> Result<PutStatus, Error> {
        self.submit(invite, Some(reviewed)).await
    }

    async fn submit(&self, invite: &str, reviewed: Option<SocketAddr>) -> Result<PutStatus, Error> {
        let (service, wire) = self.sealed()?;
        match call_at(
            &self.tls,
            service,
            invite,
            Request::Put(wire.clone()),
            reviewed,
        )
        .await
        .map_err(Error::Transport)?
        {
            Reply::Stored => Ok(PutStatus::Stored),
            Reply::AlreadyPending => Ok(PutStatus::AlreadyPending),
            Reply::Rejected => Err(Error::Refused),
            _ => Err(Error::UnexpectedReply),
        }
    }

    fn begin_open(&mut self, head: Envelope) -> Result<(), Failure> {
        self.route(Role::Recipient)?;
        if !valid(&head) {
            return Err(Failure::Invalid);
        }
        let publication = match &self.snapshot.phase {
            Phase::Published(bundle) => bundle,
            Phase::Opening(..) => return Err(Failure::NeedsNewSession),
            _ => return Err(Failure::Conflict),
        };
        if let Some(history) = &self.snapshot.history {
            if head.id <= history.floor {
                return Err(Failure::Conflict);
            }
            if history.records.len() >= MAX_RECEIPTS {
                return Err(Failure::Full);
            }
            // Even a relabelled old Welcome must not burn the new package.
            // This checks routing only; authentication still requires MLS.
            if head.package_reference().map_err(|_| Failure::Invalid)?
                != publication.reference().map_err(|_| Failure::Invalid)?
            {
                return Err(Failure::Conflict);
            }
        }
        let Phase::Published(bundle) = std::mem::replace(&mut self.snapshot.phase, Phase::Unbound)
        else {
            unreachable!()
        };
        // Only this CAS winner can install the bundle. No recovery path from
        // Opening, even if the process died before entering OpenMLS.
        self.advance(Phase::Opening(bundle, head))
    }

    fn accept(&mut self, head: Envelope) -> Result<Delivery, Failure> {
        if matches!(
            self.snapshot.phase,
            Phase::Accepted(..) | Phase::Published(_)
        ) && self.snapshot.latest().is_some_and(|wire| wire == &head)
        {
            return Ok(Delivery::Recovered(self.confirm_head(&head)?.1));
        }
        self.begin_open(head)?;
        let sender = self.route(Role::Recipient)?.peer.pin.clone();
        let Phase::Opening(bundle, wire) = &self.snapshot.phase else {
            unreachable!()
        };
        let body = Body(
            self.mls
                .open_once(bundle, &sender, wire)
                .map_err(|_| Failure::NeedsNewSession)?,
        );
        if !(1..=4096).contains(&body.0.len()) {
            return Err(Failure::NeedsNewSession);
        }
        let id = wire.id;
        // Single encrypted replacement removes the locked bundle and stores
        // both the authenticated plaintext and the full replay evidence.
        self.advance(Phase::Accepted(wire.clone(), body))?;
        Ok(Delivery::Accepted(id))
    }

    async fn peek(
        &self,
        invite: &str,
        reviewed: Option<SocketAddr>,
    ) -> Result<Option<Envelope>, Error> {
        let route = self.route(Role::Recipient)?;
        match self.snapshot.phase {
            Phase::Published(_) | Phase::Accepted(..) => (),
            Phase::Opening(..) => return Err(Failure::NeedsNewSession.into()),
            _ => return Err(Failure::Conflict.into()),
        }
        match call_at(&self.tls, &route.service, invite, Request::Peek, reviewed)
            .await
            .map_err(Error::Transport)?
        {
            Reply::Head(None) => Ok(None),
            Reply::Head(Some(w)) if valid(&w) => Ok(Some(w)),
            Reply::Rejected => Err(Error::Refused),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub async fn receive(&mut self, invite: &str) -> Result<Delivery, Error> {
        self.retrieve(invite, None).await
    }

    /// Inspect one head; never acknowledge as part of retrieval.
    pub async fn receive_at(
        &mut self,
        invite: &str,
        reviewed: SocketAddr,
    ) -> Result<Delivery, Error> {
        self.retrieve(invite, Some(reviewed)).await
    }

    async fn retrieve(
        &mut self,
        invite: &str,
        reviewed: Option<SocketAddr>,
    ) -> Result<Delivery, Error> {
        match self.peek(invite, reviewed).await? {
            None => Ok(Delivery::Empty),
            Some(head) => Ok(self.accept(head)?),
        }
    }

    pub fn read_accepted(&self, id: u64) -> Result<Zeroizing<Vec<u8>>, Failure> {
        self.route(Role::Recipient)?;
        match &self.snapshot.phase {
            Phase::Accepted(w, body) if w.id == id => Ok(Zeroizing::new(body.0.clone())),
            _ => self
                .snapshot
                .older()
                .iter()
                .find(|r| r.wire.id == id)
                .map(|r| Zeroizing::new(r.body.0.clone()))
                .ok_or(Failure::Unknown),
        }
    }

    /// Recheck the entire current service head before sending an ACK.
    /// No ID or delivery status supplied by the host can authorize deletion.
    pub async fn prepare_ack(
        &self,
        peek_invite: &str,
    ) -> Result<Option<Acknowledgement<'_>>, Error> {
        self.review_ack(peek_invite, None).await
    }

    pub async fn prepare_ack_at(
        &self,
        peek_invite: &str,
        reviewed: SocketAddr,
    ) -> Result<Option<Acknowledgement<'_>>, Error> {
        self.review_ack(peek_invite, Some(reviewed)).await
    }

    async fn review_ack(
        &self,
        peek_invite: &str,
        reviewed: Option<SocketAddr>,
    ) -> Result<Option<Acknowledgement<'_>>, Error> {
        if self.snapshot.latest().is_none() || matches!(self.state()?, State::Opening(_)) {
            return Err(Failure::Conflict.into());
        }
        self.peek(peek_invite, reviewed)
            .await?
            .map(|head| self.confirm_head(&head))
            .transpose()
            .map_err(Error::Local)
    }

    fn confirm_head(&self, head: &Envelope) -> Result<Acknowledgement<'_>, Failure> {
        self.route(Role::Recipient)?;
        match self.snapshot.latest() {
            Some(wire) if wire == head && !matches!(self.snapshot.phase, Phase::Opening(..)) => {
                Ok(Acknowledgement(self, wire.id))
            }
            _ => Err(Failure::Conflict),
        }
    }
}

#[must_use]
pub struct Acknowledgement<'a>(&'a Endpoint, u64);

impl Acknowledgement<'_> {
    pub async fn send(self, invite: &str) -> Result<(), Error> {
        self.dispatch(invite, None).await
    }

    /// Requires a separate invitation and address review from the earlier peek.
    pub async fn send_at(self, invite: &str, reviewed: SocketAddr) -> Result<(), Error> {
        self.dispatch(invite, Some(reviewed)).await
    }

    async fn dispatch(self, invite: &str, reviewed: Option<SocketAddr>) -> Result<(), Error> {
        let route = self.0.route(Role::Recipient)?;
        match call_at(
            &self.0.tls,
            &route.service,
            invite,
            Request::Ack(self.1),
            reviewed,
        )
        .await
        .map_err(Error::Transport)?
        {
            Reply::Acknowledged => Ok(()),
            Reply::Rejected => Err(Error::Refused),
            _ => Err(Error::UnexpectedReply),
        }
    }
}

#[cfg(test)]
mod tests;
