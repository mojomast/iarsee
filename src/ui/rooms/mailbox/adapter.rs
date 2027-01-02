//! Desktop boundary. The host owns private state, service cards, fresh single-use
//! invitations and exclusive store leases. Never put those in a room action.
pub use irc_mailbox::persistent::{Action as Change, MAX_RECEIPTS as ITEMS, Role};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use tokio::{runtime::Handle, sync::watch};
use zeroize::Zeroizing;

pub type Pin = [u8; 32];
pub type Text = Zeroizing<String>;

/// MLS fingerprints cover the complete credential and signing key. The host
/// must also compare the original ordered Pin values, not just these digests.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub desktop: Pin,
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
            self.desktop,
            self.service,
            self.sender_tls,
            self.recipient_tls,
            self.sender_mls,
            self.recipient_mls,
        ];
        owner == self.desktop
            && pins
                .iter()
                .enumerate()
                .all(|(i, p)| *p != [0; 32] && !pins[..i].contains(p))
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
    Unpublished,
    Ready,
    Interrupted(u64),
    AckPending(u64),
    AckUncertain(u64),
    NoHead,
    Acknowledged,
}

pub enum Contents {
    Send(Option<(u64, Outgoing)>),
    Inbox(Vec<Record>, Receive),
}

pub struct Snapshot {
    pub scope: Scope,
    pub contents: Contents,
    pub floor: u64,
    pub published: bool,
    pub transition: Option<Evidence>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    pub change: Change,
    pub delivery: (u64, Pin),
    pub publication: Option<Pin>,
}

pub fn valid_text(text: &str) -> bool {
    (1..=4096).contains(&text.len()) && !text.trim().is_empty()
}

impl Snapshot {
    fn valid(&self) -> bool {
        if self.scope.version == [0; 32] {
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
                        Receive::Ready | Receive::NoHead | Receive::Acknowledged => true,
                        Receive::Unpublished => rows.is_empty(),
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
    Publish(Scope),
    Transition(Scope, Evidence),
    SealLocally(Scope, Text),
    Once(Scope, Call),
    PrepareRemoval(Scope, usize),
    ConfirmRemoval(Scope, Review),
}

/// Confirmation requires another exact library review under the same lease.
pub struct Review {
    pub scope: Scope,
    pub selected: Vec<Record>,
}

pub enum Event {
    Candidate(Box<Scope>),
    Loaded(Box<Snapshot>),
    Reviewed(Box<Review>),
    Unavailable,
    Changed,
    Uncertain,
    Full,
    NeedsNewSession,
    MissingInput,
    Reconcile,
}

/// Nonblocking dispatch, one final event. Only Once may use the network:
/// one Client operation, one fresh invitation. Never retry or chain an ACK.
/// Persist sealed bytes before put; Stored/AlreadyPending remain Pending.
/// Only read_accepted records may enter Inbox. RecoverHead uses prepare_ack;
/// SendAck consumes the matching Acknowledgement, never an ID alone.
/// Revalidate Scope under lease before each operation. Inspect is local,
/// metadata only; setup requires an independently provisioned unbound store.
pub trait Endpoint: Send {
    fn start(&mut self, intent: Intent, reply: SyncSender<Event>, cancel: Receiver<()>);
    /// Optional dedicated path. Never fall back to a manual Once or its slot.
    fn start_supervised(
        &mut self,
        _approved: &Snapshot,
        _invitation: super::handoff::Invitation,
        _runtime: Handle,
        reply: SyncSender<Event>,
        _stop: watch::Sender<bool>,
    ) {
        let _ = reply.try_send(Event::Unavailable);
    }
    fn reset(&mut self) {}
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
    supervised: Option<watch::Sender<bool>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(stop) = self.supervised.take() {
            stop.send_replace(true);
        }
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
            | Intent::Publish(scope)
            | Intent::Transition(scope, _)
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
            supervised: None,
        }
    }

    /// Explicit confirmation only. The original invitation moves directly to
    /// the leased worker. No message bodies are copied into the supervisor.
    pub(super) fn supervised_receive(
        host: &mut dyn Endpoint,
        approved: &Snapshot,
        invitation: super::handoff::Invitation,
        runtime: Handle,
    ) -> Self {
        let (reply, events) = mpsc::sync_channel(1);
        let stop = watch::channel(false).0;
        if approved.valid() && super::sync::eligible(approved) {
            host.start_supervised(approved, invitation, runtime, reply, stop.clone());
        } else {
            let _ = reply.try_send(Event::Changed);
        }
        Self {
            step: Step::Load(approved.scope),
            events,
            cancel: None,
            supervised: Some(stop),
        }
    }

    pub fn check(&mut self, owner: Pin, current: Option<&Snapshot>) -> Option<Event> {
        if let (Some(stop), Step::Load(scope)) = (&self.supervised, self.step) {
            if *stop.borrow()
                || !scope.route.valid(owner)
                || current.is_some_and(|s| s.scope != scope)
            {
                stop.send_replace(true);
                return Some(Event::Changed);
            }
        }
        let event = match self.events.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => return Some(Event::Uncertain),
        };
        self.cancel = None;
        let supervised = self.supervised.take().is_some();
        let valid = match (&event, self.step) {
            (Event::Candidate(scope), Step::Inspect(_)) => {
                scope.route.valid(owner) && scope.version != [0; 32]
            }
            (Event::Loaded(s), Step::Load(expected)) => {
                s.scope.route == expected.route
                    && s.scope.route.valid(owner)
                    && s.valid()
                    && (!supervised
                        || (s.scope.version != expected.version
                            && matches!(
                                &s.contents,
                                Contents::Inbox(_, Receive::NoHead | Receive::AckUncertain(_))
                            )))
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
        let Contents::Inbox(rows, state) = &snapshot.contents else {
            return false;
        };
        !matches!(state, Receive::Interrupted(_) | Receive::AckPending(_))
            && count > 0
            && count < rows.len()
            && self.selected.len() == count
            && self
                .selected
                .iter()
                .zip(rows)
                .all(|(a, b)| a.id == b.id && a.body == b.body)
    }
}
