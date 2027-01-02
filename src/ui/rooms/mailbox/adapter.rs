//! Desktop boundary. The host owns private state, service cards, fresh single-use
//! invitations and exclusive store leases. Never put those in a room action.
use std::{
    net::SocketAddr,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
};
use zeroize::Zeroizing;

pub type Pin = [u8; 32];
pub type Text = Zeroizing<String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Sender,
    Recipient,
}

/// MLS fingerprints cover the complete credential and signing key. The host
/// must also compare the original ordered Pin values, not just these digests.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub address: SocketAddr,
    pub service: Pin,
    pub sender_tls: Pin,
    pub recipient_tls: Pin,
    pub sender_mls: Pin,
    pub recipient_mls: Pin,
    pub local: Role,
}

impl Route {
    pub fn valid(self, owner: Pin) -> bool {
        let pins = [
            self.service,
            self.sender_tls,
            self.recipient_tls,
            self.sender_mls,
            self.recipient_mls,
        ];
        self.address.ip().is_loopback()
            && self.address.port() != 0
            && pins
                .iter()
                .enumerate()
                .all(|(i, p)| *p != [0; 32] && !pins[..i].contains(p))
            && owner
                == match self.local {
                    Role::Sender => self.sender_tls,
                    Role::Recipient => self.recipient_tls,
                }
    }
}

/// Host-issued snapshot identity includes the complete protected state and
/// revision, including any sealed wire or recovery marker.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub route: Route,
    pub version: Pin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Outgoing {
    Queued,
    Pending,
    Uncertain,
}

pub struct Record {
    pub id: u64,
    pub body: Text,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Receive {
    Ready,
    Interrupted(u64),
    AckPending(u64),
    AckUncertain(u64),
    NeedsNewSession,
}

pub enum Contents {
    Send(Option<(u64, Outgoing)>),
    Inbox(Vec<Record>, Receive),
}

pub struct Snapshot {
    pub scope: Scope,
    pub contents: Contents,
    pub bytes: usize,
}

pub const ITEMS: usize = 4;
pub const BYTES: usize = 16384;

pub fn valid_text(text: &str) -> bool {
    (1..=4096).contains(&text.len()) && !text.trim().is_empty()
}

impl Snapshot {
    fn valid(&self) -> bool {
        if self.bytes > BYTES || self.scope.version == [0; 32] {
            return false;
        }
        match (&self.contents, self.scope.route.local) {
            (Contents::Send(head), Role::Sender) => !matches!(head, Some((0, _))),
            (Contents::Inbox(rows, state), Role::Recipient) => {
                let newest = rows.last().map_or(0, |r| r.id);
                rows.len() <= ITEMS
                    && rows
                        .iter()
                        .all(|r| r.id > 0 && (1..=4096).contains(&r.body.len()))
                    && rows.windows(2).all(|pair| pair[0].id < pair[1].id)
                    && match *state {
                        Receive::Ready | Receive::NeedsNewSession => true,
                        Receive::Interrupted(id) => id > newest && rows.len() < ITEMS,
                        Receive::AckPending(id) | Receive::AckUncertain(id) => {
                            id > 0 && id == newest
                        }
                    }
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Call {
    Put(u64),
    RetrySameWire(u64),
    PeekAndAccept,
    RecoverHead(u64),
    SendAck(u64),
}

pub enum Intent {
    Inspect { owner: Pin, setup: bool },
    Provision(Scope),
    Reopen(Scope),
    SealLocally(Scope, Text),
    Once(Scope, Call),
    PrepareRemoval(Scope, usize),
    ConfirmRemoval(Scope, Review),
}

/// Worker holds RemovalReview and the store lease. Dropping the approval
/// channel without confirming releases both without modifying the inbox.
pub struct Review {
    pub scope: Scope,
    pub selected: Vec<Record>,
    pub approval: SyncSender<Scope>,
}

pub enum Event {
    Candidate(Scope),
    Loaded(Snapshot),
    Reviewed(Review),
    Unavailable,
    Changed,
    Uncertain,
    Full,
    NeedsNewSession,
}

/// Nonblocking dispatch, one final event. Only Once may use the network:
/// one Client operation, one fresh invitation. Never retry or chain an ACK.
/// Persist sealed bytes before put; Stored/AlreadyPending remain Pending.
/// Only read_accepted records may enter Inbox. RecoverHead uses Pending::recover;
/// SendAck consumes the matching Acknowledgement, never an ID alone.
/// Revalidate Scope under lease before each operation. Inspect is local,
/// metadata only; setup requires an absent store, reopen requires an existing
/// one. Monitor cancellation (including channel disconnect) before I/O and
/// preserve uncertainty across interruption. ConfirmRemoval must transfer
/// approval to the original worker and report its verified readback.
pub trait Endpoint {
    fn start(&mut self, intent: Intent, reply: SyncSender<Event>, cancel: Receiver<()>);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Inspect(bool),
    Load(Scope),
    Review(Scope, usize),
}

pub struct Pending {
    pub step: Step,
    events: Receiver<Event>,
    cancel: Option<SyncSender<()>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.try_send(());
        }
    }
}

impl Pending {
    pub fn start(host: &mut dyn Endpoint, intent: Intent) -> Self {
        let step = match &intent {
            Intent::Inspect { setup, .. } => Step::Inspect(*setup),
            Intent::PrepareRemoval(scope, count) => Step::Review(*scope, *count),
            Intent::Provision(scope)
            | Intent::Reopen(scope)
            | Intent::SealLocally(scope, _)
            | Intent::Once(scope, _)
            | Intent::ConfirmRemoval(scope, _) => Step::Load(*scope),
        };
        let (reply, events) = mpsc::sync_channel(1);
        let (cancel, stop) = mpsc::sync_channel(1);
        host.start(intent, reply, stop);
        Self {
            step,
            events,
            cancel: Some(cancel),
        }
    }

    pub fn check(&mut self, owner: Pin, current: Option<&Snapshot>) -> Option<Event> {
        let event = match self.events.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => return Some(Event::Uncertain),
        };
        // After a final reply, a prepared removal is owned solely by its
        // approval channel. The worker must stop watching request cancellation.
        self.cancel = None;
        let valid = match (&event, self.step) {
            (Event::Candidate(scope), Step::Inspect(_)) => {
                scope.route.valid(owner) && scope.version != [0; 32]
            }
            (Event::Loaded(s), Step::Load(expected)) => {
                s.scope.route == expected.route && s.scope.route.valid(owner) && s.valid()
            }
            (Event::Reviewed(review), Step::Review(scope, count)) => {
                scope.route.valid(owner)
                    && review.scope == scope
                    && current.is_some_and(|s| s.scope == scope && review.matches_prefix(s, count))
            }
            (Event::Candidate(_) | Event::Loaded(_) | Event::Reviewed(_), _) => false,
            _ => true,
        };
        Some(if valid { event } else { Event::Changed })
    }
}

impl Review {
    fn matches_prefix(&self, snapshot: &Snapshot, count: usize) -> bool {
        let Contents::Inbox(rows, Receive::Ready) = &snapshot.contents else {
            return false;
        };
        count > 0
            && count < rows.len()
            && self.selected.len() == count
            && self
                .selected
                .iter()
                .zip(rows)
                .all(|(a, b)| a.id == b.id && a.body == b.body)
    }
}
