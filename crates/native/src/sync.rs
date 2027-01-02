//! One opt-in, in-memory background action per supervisor. Constructing the
//! supervisor, restoring a profile and approving a binding never start I/O.
//! After an explicit wake the driver owns one cancellable future at a time.
//! There is no startup scan, periodic refresh, queue advancement or ACK API.
//!
//! The adapter owns the exclusive lease, independent current authorization,
//! full credentials, fresh single-use invitations and durable reconciliation.
//! Never pass payloads, credentials or invitations through this module.
//! Existing manual room pairing and `exchange::Retry` remain separate; do
//! not nest retry loops or transfer an interrupted flight into this driver.

use std::{future::Future, sync::Arc, time::Duration};
use tokio::{runtime::Handle, sync::watch, task::JoinHandle, time::Instant};

mod driver;
#[cfg(test)]
mod tests;

use driver::Shared;

pub type Pin = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MailboxRole {
    Sender,
    Recipient,
}

/// Ordered public identities only. Mailbox MLS fingerprints must cover the
/// complete credential and signing key. The host must also verify originals.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Room {
        room: Pin,
        local_pin: Pin,
        peer_pin: Pin,
    },
    Mailbox {
        service: Pin,
        sender_tls: Pin,
        recipient_tls: Pin,
        sender_mls: Pin,
        recipient_mls: Pin,
        local: MailboxRole,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    RoomReceive,
    RoomSend { sequence: u64 },
    MailboxPeek,
    MailboxPut { id: u64 },
}

impl Action {
    fn sends(self) -> bool {
        matches!(self, Self::RoomSend { .. } | Self::MailboxPut { .. })
    }
}

/// `owner` is the desktop identity. `version` binds the exact reviewed
/// protected state (including the outbox front or sealed wire); a revision
/// alone cannot distinguish a fork. These values convey no trust by themselves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub owner: Pin,
    pub route: Route,
    pub revision: u64,
    pub version: Pin,
    pub action: Action,
}

impl Binding {
    pub fn valid(&self) -> bool {
        if self.owner == [0; 32] || self.version == [0; 32] || self.revision == 0 {
            return false;
        }
        match self.route {
            Route::Room {
                room,
                local_pin,
                peer_pin,
            } => {
                room != [0; 32]
                    && local_pin != [0; 32]
                    && peer_pin != [0; 32]
                    && local_pin != peer_pin
                    && self.owner == local_pin
                    && matches!(
                        self.action,
                        Action::RoomReceive | Action::RoomSend { sequence: 1.. }
                    )
            }
            Route::Mailbox {
                service,
                sender_tls,
                recipient_tls,
                sender_mls,
                recipient_mls,
                local,
            } => {
                let pins = [
                    self.owner,
                    service,
                    sender_tls,
                    recipient_tls,
                    sender_mls,
                    recipient_mls,
                ];
                pins.iter()
                    .enumerate()
                    .all(|(i, p)| *p != [0; 32] && !pins[..i].contains(p))
                    && matches!(
                        (local, self.action),
                        (MailboxRole::Sender, Action::MailboxPut { id: 1.. })
                            | (MailboxRole::Recipient, Action::MailboxPeek)
                    )
            }
        }
    }
}

pub const MAX_LIFETIME: Duration = Duration::from_secs(600);
pub const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(30);
/// Delays from completion, matching the delivery scheduler's six-start cap.
pub const RETRY_SECONDS: [u64; 5] = [1, 2, 4, 8, 8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid,
    Stale,
    Busy,
    Expired,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Changed,
    Expired,
    TimedOut,
    Exhausted,
    Uncertain,
    Stopped,
    WorkerLost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Disabled,
    Armed,
    Queued,
    Running,
    Backoff,
    Paused,
    Cancelled,
    Finished,
    Attention(Reason),
    Shutdown,
}

/// Safe for display. No route, account, message ID, body or adapter detail.
/// `Finished` describes the task only. It cannot confirm receipt or delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub phase: Phase,
    pub starts: u8,
    /// Sticky for this approval, including after cancellation and shutdown.
    pub may_have_sent: bool,
}

/// Coalescing, event-driven notifications. Read `Supervisor::health` for
/// the initial snapshot. A slow observer cannot block the supervisor.
pub struct Changes(watch::Receiver<Health>);

impl Changes {
    pub async fn changed(&mut self) -> Option<Health> {
        self.0.changed().await.ok()?;
        Some(*self.0.borrow_and_update())
    }
}

/// Non-serializable event token. A replacement always has a fresh identity,
/// even when every field of its binding is identical.
#[derive(Clone)]
pub struct Approval(Arc<Binding>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The adapter finished its one operation. Never an ACK.
    Finished,
    /// A known transient failure, with no offer, submission or durable change.
    /// A send that crossed `Attempt::authorize` cannot retry even with this result.
    Transient,
    /// Uncertain submission, interrupted commit or any unclear outcome.
    Ambiguous,
    /// Permanent, authentication, policy or storage error.
    Stop,
}

/// Inject a cancellation-safe async operation, or pass a `FnMut(Attempt)`
/// returning a Send future. Never block the runtime or detach child work.
/// On cancellation the future is dropped; the adapter must revoke lower
/// layers and keep any unfinished storage work isolated under its lease.
pub trait Dispatch: Send + 'static {
    fn dispatch(&mut self, attempt: Attempt) -> impl Future<Output = Outcome> + Send;
}

impl<F, Fut> Dispatch for F
where
    F: FnMut(Attempt) -> Fut + Send + 'static,
    Fut: Future<Output = Outcome> + Send,
{
    fn dispatch(&mut self, attempt: Attempt) -> impl Future<Output = Outcome> + Send {
        self(attempt)
    }
}

/// A single attempt. Use `binding` for lookup only. Reacquire the lease,
/// recheck the original identities, protected version, revision, action and
/// current permission, then call `authorize` immediately before contact.
pub struct Attempt {
    shared: Arc<Shared>,
    approval: Approval,
    number: u8,
    deadline: Instant,
}

impl Attempt {
    pub fn binding(&self) -> Binding {
        *self.approval.0
    }
    pub fn number(&self) -> u8 {
        self.number
    }
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// One-use gate for exactly this operation. Never echo `binding()` as
    /// evidence. If verification is unavailable return `Outcome::Stop`.
    /// For sends this conservatively marks a possible offer before any I/O.
    pub fn authorize(&self, independently_current: Binding) -> Result<(), Refusal> {
        self.shared.authorize(self, independently_current)
    }

    /// Check again after awaits and before applying any local completion.
    /// A successful check cannot recall bytes or serialize external writes.
    pub fn is_current(&self) -> bool {
        self.shared.current(self)
    }
}

/// Single owner. Keep one per independently leased action lane. Drop revokes
/// synchronously; use `shutdown` to also wait for the driver to leave.
pub struct Supervisor {
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Supervisor {
    pub fn new(runtime: &Handle, dispatch: impl Dispatch) -> Self {
        let shared = Arc::new(Shared::new());
        let task = runtime.spawn(driver::run(shared.clone(), dispatch));
        Self { shared, task }
    }

    pub fn health(&self) -> Health {
        self.shared.health()
    }
    pub fn subscribe(&self) -> Changes {
        self.shared.subscribe()
    }

    /// Explicit, time-limited user opt-in for one action. Does not wake it.
    /// Cancel an existing live approval before replacing it. Reconcile any
    /// previous uncertain submission independently before new approval.
    pub fn approve(&mut self, binding: Binding, lifetime: Duration) -> Result<Approval, Refusal> {
        self.shared.approve(binding, lifetime)
    }

    /// One explicit post-approval event with a fresh host observation. A
    /// duplicate cannot shorten backoff, extend consent or queue another run.
    pub fn wake(&mut self, approval: &Approval, current: Binding) -> Result<(), Refusal> {
        self.shared.wake(approval, current)
    }

    /// Invalidate the event token and drop pending work. Resume requires
    /// a fresh `approve` and `wake`, including after a profile switch.
    pub fn pause(&mut self) {
        self.shared.stop(Phase::Paused);
    }
    pub fn cancel(&mut self) {
        self.shared.stop(Phase::Cancelled);
    }
    pub fn stop(&mut self) {
        self.shared.stop(Phase::Shutdown);
    }

    pub async fn shutdown(mut self) {
        self.stop();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
        self.task.abort();
    }
}
