//! Manual, one-shot text delivery over a fresh mutually authenticated channel.
//!
//! Provision the same stable conversation ID and mirrored device pins on both
//! sides independently of the invitation. Each attempt needs a fresh review
//! unless explicitly started under a bounded [`Retry`] for the same front.
//! Cancellation closes the network path; a local commit may still finish.
//!
//! Keep [`Retry::revoker`] in the UI while a blocking worker runs
//! [`Retry::prepare_host`] with an owned [`HostContext`]. Observe the
//! prepared attempt before explicitly calling [`PreparedHost::host`].
//! After joining, inspect [`Observation::host_failure`]
//! for display and use [`Retry::finish_host`] under the reopened lease.
//! Only a new explicit start with a fresh invitation may use a waiting retry.

use super::{IO_LIMIT, Service, display_invite, display_pin, write};
use iarsee_delivery::schedule::{Flight, Outcome, Schedule, State};
use iarsee_delivery::{Attempt, Binding, Checkpoint, Delivery, Error, InboundStatus, Outgoing};
use iarsee_direct::{Device, Host, fingerprint, inspect};
use iarsee_room_core::printable;
use std::{
    fs::File,
    net::Ipv4Addr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{oneshot, watch},
    task::spawn_blocking,
    time::timeout,
};
use zeroize::Zeroizing;

const TOTAL: Duration = Duration::from_secs(160);
const MAX_TEXT: usize = 4096;
const PINS: &str = "The devices do not match this conversation.";
const STALE: &str = "Review the protected conversation again.";
const STORE: &str = "Could not read or update protected delivery.";
const HISTORY: &str =
    "The outbox histories disagree. Stop retrying and compare the saved messages with your peer.";
const RECEIPT: &str = "The peer acknowledged the message, but saving the receipt was not confirmed. Check the original queue entry before retrying.";
const INVALID: &str = "Invalid or incompatible text exchange.";
const STOPPED: &str = "Text exchange interrupted. Check delivery before trying again.";

/// A single authorized attempt. No draft or message body is retained at review.
pub struct Exchange {
    device: Device,
    review: Review,
    store: Leased,
    progress: watch::Sender<Progress>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// The peer's exact ACK was committed locally.
    pub sent: bool,
    /// A new incoming text was committed.
    pub received: bool,
    /// A retained incoming text was acknowledged again without a second copy.
    pub duplicate: bool,
}

/// Terminal evidence, never permission to connect or send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostFailure {
    /// Connection lost before the next frame after sending the reviewed offer.
    /// Delivery is uncertain. The schedule must still reconcile the store.
    TransportInterrupted,
    /// The exact ACK arrived but local receipt commit was not confirmed.
    PeerAcknowledged,
    /// Includes permission, protocol, storage, deadline and ambiguous failures.
    Stop,
}

// Keep observed effects outside the timed future. A cancelled blocking write
// may still finish, so only report a save after the worker confirms it.
#[derive(Default, Clone, Copy)]
struct Progress {
    listening: bool,
    offered: bool,
    incoming: Option<InboundStatus>,
    matching_receipt: bool,
    transport_lost: bool,
    host_failure: Option<HostFailure>,
}

/// Read-only, per-attempt evidence for a caller abandoning the exchange.
/// Contains no message, device or conversation identifiers.
pub struct Observation(watch::Receiver<Progress>);

impl Observation {
    /// The one-use listener is still waiting for a peer. A stopped task
    /// closes its progress channel even if accept was cancelled mid-flight.
    pub fn listening(&self) -> bool {
        self.0.has_changed().is_ok() && self.0.borrow().listening
    }

    /// Only populated on an error returned by a scheduled host. Missing
    /// evidence (including an aborted task) must never enable a retry.
    pub fn host_failure(&self) -> Option<HostFailure> {
        self.0.borrow().host_failure
    }

    /// An ACK is evidence of peer acceptance, even while the local receipt
    /// commit is pending. Prefer a completed exchange result when available.
    pub fn interrupted(&self) -> Option<String> {
        let progress = *self.0.borrow();
        (progress.matching_receipt || progress.incoming.is_some())
            .then(|| progress.failure(STOPPED.into()))
    }
}

impl Progress {
    fn finish_host_error(&mut self, permitted: bool) {
        self.host_failure = Some(if self.matching_receipt {
            HostFailure::PeerAcknowledged
        } else if permitted && self.offered && self.transport_lost {
            HostFailure::TransportInterrupted
        } else {
            HostFailure::Stop
        });
    }

    fn failure(&self, mut reason: String) -> String {
        if self.matching_receipt {
            reason = RECEIPT.into();
        } else if self.offered {
            reason.push_str(" Outgoing delivery is unconfirmed. The message may have arrived.");
        }
        match self.incoming {
            Some(InboundStatus::Accepted) => reason.push_str(" Incoming message saved."),
            Some(InboundStatus::Duplicate) => {
                reason.push_str(" Incoming message already received. No new copy was saved.");
            }
            None => {}
        }
        reason
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Review {
    binding: Binding,
    revision: u64,
    digest: [u8; 32],
    front: Option<(u64, Attempt)>,
}

impl Review {
    fn new(state: &Checkpoint, send_front: bool) -> Result<Self, String> {
        let front = if send_front {
            let item = state.pending.first().ok_or("No text is queued.")?;
            check_text(item.body.as_bytes())?;
            Some((item.sequence, item.attempt))
        } else {
            None
        };
        Ok(Self {
            binding: state.binding,
            revision: state.revision,
            digest: state.content_digest().map_err(|_| STORE)?,
            front,
        })
    }

    fn check(self, delivery: &Delivery) -> Result<(), String> {
        let current = delivery.checkpoint().map_err(|_| STORE)?;
        if Self::new(&current, self.front.is_some())? != self {
            return Err(STALE.into());
        }
        Ok(())
    }
}

/// In-memory permission for one reviewed front. Never starts a timer, opens a
/// connection or advances to another item. Drop or revoke to stop the attempt.
/// Call the synchronous storage operations off the async executor, under the
/// conversation's exclusive lease. Do not replace a live retry with another.
pub struct Retry {
    origin: Instant,
    lifetime: Duration,
    stop: Arc<watch::Sender<bool>>,
    shared: Arc<Mutex<Approval>>,
}

/// Keep this guard in the UI for the entire opt-in. Revoke on any change
/// of identity, review, visibility or room. Dropping it also cancels.
/// It cannot keep a dropped [`Retry`] alive or authorize another attempt.
#[must_use]
pub struct RetryRevoker(Weak<watch::Sender<bool>>);

impl RetryRevoker {
    pub fn revoke(&self) {
        if let Some(stop) = self.0.upgrade() {
            stop.send_replace(true);
        }
    }
}

impl Drop for RetryRevoker {
    fn drop(&mut self) {
        self.revoke();
    }
}

fn offline_device(service: &Service, binding: Binding) -> Result<&Device, String> {
    if service.session.is_some() {
        return Err("Leave the current room first.".into());
    }
    let device = service.device.as_ref().ok_or(super::UNAVAILABLE)?;
    if binding.local_pin != device.fingerprint() || binding.peer_pin == binding.local_pin {
        return Err(PINS.into());
    }
    Ok(device)
}

/// One storage preparation, with no device key or transport capability.
pub struct HostContext(Binding);

impl HostContext {
    /// Supply the independently compared conversation ID and both pins.
    pub fn capture(service: &Service, verified: Binding) -> Result<Self, String> {
        offline_device(service, verified)?;
        Ok(Self(verified))
    }

    pub fn review_card(&self, card: &str) -> Result<String, String> {
        check_card(self.0, card)
    }
}

/// A counted flight. Dropping this releases its lease without hosting.
/// Join the worker and call [`Retry::finish_host`] even when discarded.
#[must_use]
pub struct PreparedHost {
    review: Review,
    store: Leased,
    progress: watch::Sender<Progress>,
}

impl PreparedHost {
    pub fn observe(&self) -> Observation {
        Observation(self.progress.subscribe())
    }

    fn into_exchange(self, device: &Device) -> Exchange {
        Exchange {
            device: device.clone(),
            review: self.review,
            store: self.store,
            progress: self.progress,
        }
    }

    /// Call on explicit confirmation with the current verified binding.
    /// Only polling the returned owned future can start this host.
    pub fn host(
        self,
        service: &Service,
        verified: Binding,
        ip: Ipv4Addr,
        card: String,
        invitation: oneshot::Sender<String>,
    ) -> Result<impl Future<Output = Result<Report, String>> + Send + 'static + use<>, String> {
        if verified != self.review.binding {
            return Err(STALE.into());
        }
        let device = offline_device(service, verified)?;
        self.store.check()?;
        Ok(self.into_exchange(device).host(ip, card, invitation))
    }
}

struct Approval {
    schedule: Schedule,
    active: Option<(Flight, Review, Observation)>,
}

#[derive(Clone)]
struct Permit {
    origin: Instant,
    lifetime: Duration,
    stop: watch::Receiver<bool>,
    shared: Arc<Mutex<Approval>>,
}

impl Retry {
    /// Supply the independently verified room and both role-specific pins.
    pub fn opt_in(
        verified: Binding,
        reviewed: Checkpoint,
        lifetime: Duration,
    ) -> Result<Self, String> {
        let origin = Instant::now();
        Review::new(&reviewed, true)?;
        let schedule =
            Schedule::opt_in(verified, reviewed, Duration::ZERO, lifetime).map_err(|_| STALE)?;
        Ok(Self {
            origin,
            lifetime,
            stop: Arc::new(watch::channel(false).0),
            shared: Arc::new(Mutex::new(Approval {
                schedule,
                active: None,
            })),
        })
    }

    /// Clock used by the schedule, including its next wake.
    pub fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }

    /// Nonblocking, including while a submission commit is in progress.
    pub fn revoke(&mut self) {
        self.stop.send_replace(true);
    }

    /// Obtain once before moving this retry into a blocking worker.
    pub fn revoker(&self) -> RetryRevoker {
        RetryRevoker(Arc::downgrade(&self.stop))
    }

    // Never wait on a blocking worker's mutex. Every holder of the leased
    // store keeps a strong reference, even after timeout or task cancellation.
    fn idle(&mut self) -> Result<&mut Approval, String> {
        let approval = Arc::get_mut(&mut self.shared)
            .ok_or("Wait for the protected exchange and storage worker to finish.")?
            .get_mut()
            .map_err(|_| STORE)?;
        if *self.stop.borrow() {
            approval.schedule.revoke();
        }
        approval.schedule.advance(self.origin.elapsed());
        Ok(approval)
    }

    /// Inspect state and cumulative evidence between attempts.
    pub fn schedule(&mut self) -> Result<&Schedule, String> {
        Ok(&self.idle()?.schedule)
    }

    /// Check the current leased store against the original approval. Only
    /// `Some` permits the caller to explicitly host or join a fresh invitation.
    pub fn begin(
        &mut self,
        service: &Service,
        delivery: Delivery,
        lease: impl Into<Lease>,
        verified: Binding,
    ) -> Result<Option<Exchange>, String> {
        let device = offline_device(service, verified)?;
        Ok(self
            .prepare_host(HostContext(verified), delivery, lease)?
            .map(|prepared| prepared.into_exchange(device)))
    }

    /// Move the context, retry and exclusively leased queue to a blocking
    /// worker after an explicit start. Return both the retry and result to
    /// the caller. This reads the checkpoint but never submits or listens.
    pub fn prepare_host(
        &mut self,
        context: HostContext,
        delivery: Delivery,
        lease: impl Into<Lease>,
    ) -> Result<Option<PreparedHost>, String> {
        let origin = self.origin;
        let stop = self.stop.subscribe();
        let approval = self.idle()?;
        if !matches!(approval.schedule.state(), State::Waiting { due } if origin.elapsed() >= due) {
            return Ok(None);
        }
        let current = delivery.checkpoint().map_err(|_| STORE)?;
        if *stop.borrow() {
            approval.schedule.revoke();
            return Ok(None);
        }
        let review = Review::new(&current, true)?;
        let Some(flight) = approval
            .schedule
            .begin(origin.elapsed(), context.0, &delivery)
            .map_err(|_| STORE)?
        else {
            return Ok(None);
        };
        // Reconciliation can block. A revoked or expired flight must not
        // escape to the UI as ready work, even if its start was counted.
        if *stop.borrow() {
            approval.schedule.revoke();
        }
        approval.schedule.advance(origin.elapsed());
        if approval.schedule.state() != State::InFlight {
            approval
                .schedule
                .finish(flight, origin.elapsed(), Outcome::Stop, &delivery)
                .map_err(|_| STORE)?;
            return Ok(None);
        }
        let (progress, rx) = watch::channel(Progress::default());
        approval.active = Some((flight, review, Observation(rx)));
        let permit = Permit {
            origin,
            // Bound the entire attempt, including time held before host/join.
            lifetime: self.lifetime.min(origin.elapsed().saturating_add(TOTAL)),
            stop,
            shared: self.shared.clone(),
        };
        Ok(Some(PreparedHost {
            review,
            store: Leased {
                delivery,
                _lease: lease.into(),
                permit: Some(permit),
            },
            progress,
        }))
    }

    /// After joining (even on cancellation), reacquire the same lease and
    /// reopen the original delivery store. Pass `true` only for a known
    /// transient interruption or lost ACK. Stop on ambiguous, protocol or
    /// storage failures. An observed ACK always overrides this choice.
    pub fn finish(&mut self, delivery: &Delivery, transient: bool) -> Result<(), String> {
        self.complete(delivery, |_| transient)
    }

    /// Like [`Self::finish`], but uses only the active flight's own terminal
    /// host evidence. Join first, including on cancellation, then reacquire
    /// the original lease and call off the executor. No string classification.
    pub fn finish_host(&mut self, delivery: &Delivery) -> Result<(), String> {
        self.complete(delivery, |p| {
            p.host_failure == Some(HostFailure::TransportInterrupted)
        })
    }

    fn complete(
        &mut self,
        delivery: &Delivery,
        transient: impl FnOnce(Progress) -> bool,
    ) -> Result<(), String> {
        let origin = self.origin;
        let approval = self.idle()?;
        let (flight, review, observation) = approval.active.take().ok_or(STALE)?;
        let progress = *observation.0.borrow();
        let outcome = if progress.matching_receipt {
            Outcome::PeerAcknowledged {
                binding: review.binding,
                sequence: review.front.expect("scheduled front").0,
            }
        } else if transient(progress) {
            Outcome::Retryable
        } else {
            Outcome::Stop
        };
        approval
            .schedule
            .finish(flight, origin.elapsed(), outcome, delivery)
            .map_err(|_| STORE.into())
    }
}

impl Permit {
    fn check(&self) -> Result<(), String> {
        if self.stop.has_changed().is_err()
            || *self.stop.borrow()
            || self.origin.elapsed() >= self.lifetime
        {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    fn prepare(&self, review: Review, db: &mut Delivery) -> Result<Outgoing, String> {
        let mut approval = self.shared.lock().map_err(|_| STORE)?;
        let Approval { schedule, active } = &mut *approval;
        let (flight, expected, _) = active.as_ref().ok_or(STALE)?;
        if review != *expected {
            return Err(STALE.into());
        }
        self.check()?;
        schedule
            .offer(flight, self.origin.elapsed(), review.binding, db)
            .map_err(|_| STALE)?
            .ok_or_else(|| STALE.into())
    }
}

/// Owns a marker file already locked by the host. Release explicitly so that
/// a descriptor inherited during concurrent process creation cannot extend
/// a completed operation's exclusive lock until the child execs.
pub struct Lease(File);

impl From<File> for Lease {
    fn from(file: File) -> Self {
        Self(file)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

// Always move the delivery handle and its caller-held exclusive lease together.
// A detached blocking operation can finish locally but never owns the channel.
struct Leased {
    delivery: Delivery,
    _lease: Lease,
    permit: Option<Permit>,
}

impl Leased {
    fn check(&self) -> Result<(), String> {
        self.permit.as_ref().map_or(Ok(()), Permit::check)
    }

    async fn prepare(self, review: Review) -> Result<(Self, Option<Outgoing>), String> {
        let permit = self.permit.clone();
        let started = Instant::now();
        let (store, item) = self
            .apply(move |db| match (permit, review.front) {
                (Some(permit), _) => permit.prepare(review, db).map(Some),
                (None, Some((sequence, attempt))) => db
                    .prepare_reviewed_front(review.revision, sequence, attempt, review.digest)
                    .map(Some)
                    .map_err(|_| STALE.into()),
                (None, None) => review.check(db).map(|()| None),
            })
            .await?;
        // A ready worker can win a timeout poll even after the deadline.
        // A late intent commit may stand, but must never release the body.
        if store.permit.is_some() && started.elapsed() >= IO_LIMIT {
            return Err(STOPPED.into());
        }
        store.check()?;
        Ok((store, item))
    }

    async fn apply<T: Send + 'static>(
        mut self,
        operation: impl FnOnce(&mut Delivery) -> Result<T, String> + Send + 'static,
    ) -> Result<(Self, T), String> {
        // A queued blocking worker can outlive the future waiting for it.
        // Never start a scheduled effect after its waiter or deadline is gone.
        let waiter = self.permit.as_ref().map(|_| oneshot::channel::<()>());
        let (guard, _waiting) = waiter.unzip();
        let deadline = Instant::now() + IO_LIMIT;
        let worker = spawn_blocking(move || {
            if guard.is_some_and(|tx| tx.is_closed() || Instant::now() >= deadline) {
                return Err(STOPPED.into());
            }
            self.check()?;
            let value = operation(&mut self.delivery)?;
            Ok((self, value))
        });
        timeout(IO_LIMIT, worker)
            .await
            .map_err(|_| STOPPED)?
            .map_err(|_| STORE)?
    }
}

async fn run(
    permit: Option<Permit>,
    work: impl Future<Output = Result<Report, String>>,
) -> Result<Report, String> {
    let Some(mut permit) = permit else {
        return timeout(TOTAL, work)
            .await
            .unwrap_or_else(|_| Err(STOPPED.into()));
    };
    permit.check()?;
    let remaining = permit.lifetime.saturating_sub(permit.origin.elapsed());
    tokio::select! {
        biased;
        _ = permit.stop.changed() => Err(STOPPED.into()),
        _ = tokio::time::sleep(remaining) => Err(STOPPED.into()),
        result = work => result,
    }
}

fn check_card(binding: Binding, card: &str) -> Result<String, String> {
    let peer = fingerprint(card).map_err(|_| PINS)?;
    if peer != binding.peer_pin {
        return Err(PINS.into());
    }
    Ok(display_pin(peer))
}

impl Exchange {
    /// Capture an offline identity and the caller's review without opening or
    /// reading storage. The caller supplies an already acquired exclusive lease.
    pub fn new(
        service: &Service,
        delivery: Delivery,
        lease: impl Into<Lease>,
        reviewed: &Checkpoint,
        send_front: bool,
    ) -> Result<Self, String> {
        let device = offline_device(service, reviewed.binding)?.clone();
        Ok(Self {
            device,
            review: Review::new(reviewed, send_front)?,
            progress: watch::channel(Progress::default()).0,
            store: Leased {
                delivery,
                _lease: lease.into(),
                permit: None,
            },
        })
    }

    pub fn observe(&self) -> Observation {
        Observation(self.progress.subscribe())
    }

    pub fn review_card(&self, card: &str) -> Result<String, String> {
        check_card(self.review.binding, card)
    }

    pub fn review_invite(&self, invite: &str) -> Result<String, String> {
        let (address, host, guest) =
            inspect(invite).map_err(|_| "Invalid or expired invitation.")?;
        let binding = self.review.binding;
        if (host, guest) != (binding.peer_pin, binding.local_pin) {
            return Err(PINS.into());
        }
        Ok(display_invite(address, host))
    }

    pub async fn host(
        self,
        ip: Ipv4Addr,
        card: String,
        invitation: oneshot::Sender<String>,
    ) -> Result<Report, String> {
        let permit = self.store.permit.clone();
        self.review_card(&card).inspect_err(|_| {
            if permit.is_some() {
                self.progress.send_modify(|p| p.finish_host_error(false));
            }
        })?;
        let progress = self.progress;
        let result = run(permit.clone(), async {
            let review = self.review;
            let (store, ()) = self.store.apply(move |db| review.check(db)).await?;
            store.check()?;
            let host = Host::bind(&self.device, ip, &card)
                .await
                .map_err(|_| STOPPED)?;
            store.check()?;
            progress.send_modify(|p| p.listening = true);
            invitation.send(host.invitation()).map_err(|_| STOPPED)?;
            store.check()?;
            // Direct bounds both accept and TLS by the invitation's 120 s deadline.
            let channel = host.accept().await.map_err(|_| STOPPED)?;
            progress.send_modify(|p| p.listening = false);
            transfer(channel, true, review, store, &progress).await
        })
        .await;
        result.map_err(|reason| {
            if let Some(permit) = permit {
                progress.send_modify(|p| p.finish_host_error(permit.check().is_ok()));
            }
            progress.borrow().failure(reason)
        })
    }

    pub async fn join(self, invite: String) -> Result<Report, String> {
        self.review_invite(&invite)?;
        let progress = self.progress;
        run(self.store.permit.clone(), async {
            let review = self.review;
            let (store, ()) = self.store.apply(move |db| review.check(db)).await?;
            store.check()?;
            let channel = timeout(IO_LIMIT, iarsee_direct::join(&self.device, &invite))
                .await
                .map_err(|_| STOPPED)?
                .map_err(|_| STOPPED)?;
            transfer(channel, false, review, store, &progress).await
        })
        .await
        .map_err(|reason| progress.borrow().failure(reason))
    }
}

fn check_text(body: &[u8]) -> Result<(), String> {
    if std::str::from_utf8(body).is_ok_and(|s| printable(s, MAX_TEXT)) {
        Ok(())
    } else {
        Err("Use 1–4096 printable UTF-8 bytes for protected text.".into())
    }
}

// First four bytes exceed the maximum ordinary room frame length. Check the
// opposite role and version before disclosing even the stable conversation ID.
const HOST: &[u8; 13] = b"IARSEE-TEXT\x01H";
const GUEST: &[u8; 13] = b"IARSEE-TEXT\x01G";

async fn confirm(
    io: &mut (impl AsyncRead + AsyncWrite + Unpin),
    host: bool,
    room: [u8; 32],
) -> Result<(), String> {
    let (ours, theirs) = if host { (HOST, GUEST) } else { (GUEST, HOST) };
    timeout(IO_LIMIT, async {
        io.write_all(ours).await.map_err(|_| STOPPED)?;
        io.flush().await.map_err(|_| STOPPED)?;
        let mut marker = [0; HOST.len()];
        io.read_exact(&mut marker).await.map_err(|_| STOPPED)?;
        if &marker != theirs {
            return Err(INVALID.into());
        }
        io.write_all(&room).await.map_err(|_| STOPPED)?;
        io.flush().await.map_err(|_| STOPPED)?;
        let mut remote = [0; 32];
        io.read_exact(&mut remote).await.map_err(|_| STOPPED)?;
        if remote != room {
            return Err("The conversation IDs do not match.".into());
        }
        Ok(())
    })
    .await
    .map_err(|_| STOPPED)?
}

// After confirmation, each direction has one length-prefixed offer ("-" or
// "T" + big-endian sequence + text) and, only for text, one "A" + sequence.
const HEADER: usize = 1 + size_of::<u64>();

async fn read_frame(
    io: &mut (impl AsyncRead + Unpin),
    limit: usize,
    progress: Option<&watch::Sender<Progress>>,
) -> Result<Zeroizing<Vec<u8>>, String> {
    timeout(IO_LIMIT, async {
        // Only classify a break at a frame boundary. A truncated header or
        // payload might be malformed; timeouts and TLS errors are ambiguous.
        use std::io::ErrorKind;
        let mut header = [0; 4];
        header[0] = io.read_u8().await.map_err(|error| {
            if matches!(
                error.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
            ) && let Some(progress) = progress
            {
                progress.send_modify(|p| p.transport_lost = true);
            }
            STOPPED
        })?;
        io.read_exact(&mut header[1..]).await.map_err(|_| STOPPED)?;
        let len = u32::from_be_bytes(header) as usize;
        if !(1..=limit).contains(&len) {
            return Err(INVALID.into());
        }
        let mut bytes = Zeroizing::new(vec![0; len]);
        io.read_exact(&mut bytes).await.map_err(|_| STOPPED)?;
        Ok(bytes)
    })
    .await
    .map_err(|_| STOPPED)?
}

async fn offer(io: &mut (impl AsyncWrite + Unpin), item: Option<Outgoing>) -> Result<(), String> {
    let Some(item) = item else {
        return write(io, b"-").await.map_err(|_| STOPPED.into());
    };
    let body = item.body.as_bytes();
    check_text(body)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(HEADER + body.len()));
    bytes.push(b'T');
    bytes.extend_from_slice(&item.sequence.to_be_bytes());
    bytes.extend_from_slice(body);
    write(io, &bytes).await.map_err(|_| STOPPED.into())
}

fn ack(sequence: u64) -> [u8; HEADER] {
    let mut bytes = [b'A'; HEADER];
    bytes[1..].copy_from_slice(&sequence.to_be_bytes());
    bytes
}

async fn transfer(
    mut io: impl AsyncRead + AsyncWrite + Unpin,
    host: bool,
    review: Review,
    store: Leased,
    progress: &watch::Sender<Progress>,
) -> Result<Report, String> {
    store.check()?;
    confirm(&mut io, host, review.binding.room).await?;
    // Both sides prepare before either applies incoming data: a receive could
    // otherwise invalidate the reviewed revision of the local outbox.
    let (mut store, item) = store.prepare(review).await?;
    progress.send_modify(|p| p.offered = item.is_some());
    offer(&mut io, item).await?;

    let evidence = (host && store.permit.is_some()).then_some(progress);
    let incoming = read_frame(&mut io, HEADER + MAX_TEXT, evidence).await?;
    if incoming.as_slice() != b"-" {
        if incoming.len() <= HEADER || incoming[0] != b'T' {
            return Err(INVALID.into());
        }
        let sequence = u64::from_be_bytes(incoming[1..HEADER].try_into().map_err(|_| INVALID)?);
        check_text(&incoming[HEADER..])?;
        let status;
        (store, status) = store
            .apply(move |db| {
                db.receive(sequence, &incoming[HEADER..])
                    .map_err(|error| match error {
                        Error::SequenceConflict
                        | Error::SequenceGap { .. }
                        | Error::ReplayExpired => HISTORY.into(),
                        Error::InvalidSequence => INVALID.into(),
                        _ => STORE.into(),
                    })
            })
            .await?;
        progress.send_modify(|p| p.incoming = Some(status));
        store.check()?;
        write(&mut io, &ack(sequence))
            .await
            .map_err(|_| "Could not send a receipt.")?;
    }
    if let Some((sequence, _)) = review.front {
        if read_frame(&mut io, HEADER, evidence).await?.as_slice() != ack(sequence) {
            return Err(INVALID.into());
        }
        progress.send_modify(|p| p.matching_receipt = true);
        store
            .apply(move |db| db.acknowledge(sequence).map_err(|_| STORE.into()))
            .await?;
    }
    let incoming = progress.borrow().incoming;
    Ok(Report {
        sent: review.front.is_some(),
        received: incoming == Some(InboundStatus::Accepted),
        duplicate: incoming == Some(InboundStatus::Duplicate),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_private_store::Store;
    use tempfile::{TempDir, tempdir_in};
    use tokio::io::{DuplexStream, duplex};

    const BINDING: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };

    async fn frame(
        io: &mut (impl AsyncRead + Unpin),
        limit: usize,
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        read_frame(io, limit, None).await
    }

    fn open(dir: &TempDir) -> Leased {
        open_bound(dir, BINDING)
    }

    fn open_bound(dir: &TempDir, binding: Binding) -> Leased {
        let db = Store::open(&dir.path().join("texts.sqlite"), [4; 32]).unwrap();
        let lease = File::create(dir.path().join("lease")).unwrap();
        lease.try_lock().unwrap();
        Leased {
            delivery: Delivery::open(db, binding, true).unwrap(),
            _lease: lease.into(),
            permit: None,
        }
    }

    type Transfer = tokio::task::JoinHandle<Result<Report, String>>;

    #[tokio::test]
    async fn ui_can_cancel_while_the_worker_owns_retry() {
        let service = Service::new(&tokio::runtime::Handle::current());
        let binding = Binding {
            local_pin: service.device_pin().unwrap(),
            ..BINDING
        };
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut store = open_bound(&dir, binding);
        store.delivery.enqueue(1, [5; 16], b"front", false).unwrap();
        let mut retry =
            Retry::opt_in(binding, store.delivery.checkpoint().unwrap(), TOTAL).unwrap();
        let guard = retry.revoker();
        let context = HostContext::capture(&service, binding).unwrap();
        let (resume, wait) = oneshot::channel();
        let worker = spawn_blocking(move || {
            wait.blocking_recv().unwrap();
            let prepared = retry
                .prepare_host(context, store.delivery, store._lease)
                .unwrap();
            (retry, prepared)
        });
        guard.revoke();
        resume.send(()).unwrap();
        let (mut retry, prepared) = worker.await.unwrap();
        assert!(prepared.is_none());
        let schedule = retry.schedule().unwrap();
        assert_eq!(schedule.state(), State::Cancelled);
        assert_eq!(schedule.evidence().starts, 0);
    }

    #[tokio::test]
    async fn prepared_host_requires_current_scope_and_never_starts_itself() {
        let runtime = tokio::runtime::Handle::current();
        let service = Service::new(&runtime);
        let peer = Service::new(&runtime);
        let binding = Binding {
            local_pin: service.device_pin().unwrap(),
            peer_pin: peer.device_pin().unwrap(),
            ..BINDING
        };
        assert!(HostContext::capture(&peer, binding).is_err());
        let changed = Binding {
            room: [9; 32],
            ..binding
        };
        for (current, verified, cancel) in [
            (&service, binding, false),
            (&peer, binding, false),
            (&service, changed, false),
            (&service, binding, true),
        ] {
            let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let mut store = open_bound(&dir, binding);
            store
                .delivery
                .enqueue(1, [5; 16], b"original", false)
                .unwrap();
            let mut retry =
                Retry::opt_in(binding, store.delivery.checkpoint().unwrap(), TOTAL).unwrap();
            let guard = retry.revoker();
            let context = HostContext::capture(&service, binding).unwrap();
            let card = peer.card().unwrap();
            context.review_card(&card).unwrap();
            assert!(context.review_card(&service.card().unwrap()).is_err());
            let (mut retry, host) = spawn_blocking(move || {
                let prepared = retry
                    .prepare_host(context, store.delivery, store._lease)
                    .unwrap()
                    .unwrap();
                (retry, prepared)
            })
            .await
            .unwrap();
            let observation = host.observe();
            let (tx, mut rx) = oneshot::channel();
            let _guard = (!cancel).then_some(guard);
            let start = host.host(current, verified, Ipv4Addr::LOCALHOST, card, tx);
            assert_eq!(
                start.is_ok(),
                !cancel && verified == binding && current.device_pin() == Some(binding.local_pin)
            );
            // Even a valid confirmation only constructs an unpolled future.
            drop(start);
            assert!(matches!(
                rx.try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            ));
            assert_eq!(observation.host_failure(), None);
            let reopened = open_bound(&dir, binding);
            retry.finish_host(&reopened.delivery).unwrap();
            let schedule = retry.schedule().unwrap();
            assert_eq!(schedule.evidence().starts, 1);
            assert!(!schedule.evidence().offered);
            assert_eq!(
                schedule.state(),
                if cancel {
                    State::Cancelled
                } else {
                    State::Attention(iarsee_delivery::schedule::Reason::Stopped)
                }
            );
            assert_eq!(reopened.delivery.checkpoint().unwrap().submitted_through, 0);
        }
    }

    #[tokio::test]
    async fn only_boundary_disconnect_is_transport_evidence() {
        for (bytes, expected) in [
            (&[][..], HostFailure::TransportInterrupted),
            (&[0][..], HostFailure::Stop),
            (&[0, 0, 0, 0][..], HostFailure::Stop),
            (&[0, 0, 0, 9, b'A'][..], HostFailure::Stop),
        ] {
            let (tx, rx) = watch::channel(Progress {
                offered: true,
                ..Progress::default()
            });
            let observation = Observation(rx);
            let mut input = bytes;
            assert!(read_frame(&mut input, HEADER, Some(&tx)).await.is_err());
            assert_eq!(observation.host_failure(), None);
            tx.send_modify(|p| p.finish_host_error(true));
            assert_eq!(observation.host_failure(), Some(expected));
        }
    }

    #[test]
    fn scheduled_host_completion_uses_its_own_terminal_evidence() {
        use iarsee_delivery::schedule::Reason;
        for (lost, permitted, ack, terminal, expected) in [
            (
                true,
                true,
                false,
                true,
                Some(HostFailure::TransportInterrupted),
            ),
            (true, false, false, true, Some(HostFailure::Stop)),
            (false, true, false, true, Some(HostFailure::Stop)),
            (true, true, false, false, None),
            (true, true, true, true, Some(HostFailure::PeerAcknowledged)),
        ] {
            let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let mut store = open(&dir);
            let db = &mut store.delivery;
            db.enqueue(1, [5; 16], b"original", false).unwrap();
            let state = db.checkpoint().unwrap();
            let review = Review::new(&state, true).unwrap();
            let mut retry = Retry::opt_in(BINDING, state, TOTAL).unwrap();
            let origin = retry.origin;
            let approval = retry.idle().unwrap();
            let now = origin.elapsed();
            let flight = approval.schedule.begin(now, BINDING, db).unwrap().unwrap();
            approval
                .schedule
                .offer(&flight, now, BINDING, db)
                .unwrap()
                .unwrap();
            let (tx, rx) = watch::channel(Progress {
                offered: true,
                matching_receipt: ack,
                transport_lost: lost,
                ..Progress::default()
            });
            approval.active = Some((flight, review, Observation(rx)));
            if terminal {
                tx.send_modify(|p| p.finish_host_error(permitted));
            }
            assert_eq!(tx.borrow().host_failure, expected);
            retry.finish_host(db).unwrap();
            let schedule = retry.schedule().unwrap();
            match expected {
                Some(HostFailure::TransportInterrupted) => {
                    assert!(matches!(schedule.state(), State::Waiting { .. }))
                }
                Some(HostFailure::PeerAcknowledged) => {
                    assert_eq!(
                        schedule.state(),
                        State::Attention(Reason::ReceiptUnconfirmed)
                    );
                    assert!(schedule.evidence().peer_acknowledged);
                }
                _ => assert_eq!(schedule.state(), State::Attention(Reason::Stopped)),
            }
            assert!(retry.finish_host(db).is_err());
        }
    }

    fn start(store: Leased, send: bool) -> (Transfer, DuplexStream) {
        let (task, peer, _) = start_observed(store, send);
        (task, peer)
    }

    fn start_observed(store: Leased, send: bool) -> (Transfer, DuplexStream, Observation) {
        let review = Review::new(&store.delivery.checkpoint().unwrap(), send).unwrap();
        let (local, peer) = duplex(8192);
        let (progress, rx) = watch::channel(Progress::default());
        let task = tokio::spawn(async move {
            transfer(local, true, review, store, &progress)
                .await
                .map_err(|reason| progress.borrow().failure(reason))
        });
        (task, peer, Observation(rx))
    }

    #[tokio::test]
    async fn a_different_history_cannot_offer_text_even_with_identical_front_ids() {
        let first = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut original = open(&first);
        original
            .delivery
            .enqueue(1, [5; 16], b"reviewed", false)
            .unwrap();
        let state = original.delivery.checkpoint().unwrap();
        for send in [false, true] {
            let second = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let mut other = open(&second);
            other
                .delivery
                .enqueue(1, [5; 16], b"changed", false)
                .unwrap();
            let review = Review::new(&state, send).unwrap();
            assert_eq!(review.check(&other.delivery).unwrap_err(), STALE);
            // Also exercise replacement after the pre-connection check.
            let (local, mut peer) = duplex(8192);
            let (progress, _) = watch::channel(Progress::default());
            let (result, confirmed) = tokio::join!(
                transfer(local, true, review, other, &progress),
                confirm(&mut peer, false, BINDING.room)
            );
            confirmed.unwrap();
            assert_eq!(result.unwrap_err(), STALE);
            assert!(!progress.borrow().offered);
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            let after = open(&second).delivery.checkpoint().unwrap();
            assert_eq!(after.revision, state.revision);
            assert_eq!(after.submitted_through, 0);
        }
    }

    #[test]
    fn deadline_reports_only_observed_effects_in_each_direction() {
        let mut progress = Progress::default();
        assert_eq!(progress.failure(STOPPED.into()), STOPPED);
        progress.offered = true;
        assert!(
            progress
                .failure(STOPPED.into())
                .contains("may have arrived")
        );
        progress.matching_receipt = true;
        assert_eq!(progress.failure(STOPPED.into()), RECEIPT);
        progress.incoming = Some(InboundStatus::Accepted);
        assert_eq!(
            progress.failure(STOPPED.into()),
            format!("{RECEIPT} Incoming message saved.")
        );
        progress.incoming = Some(InboundStatus::Duplicate);
        assert_eq!(
            progress.failure(STOPPED.into()),
            format!("{RECEIPT} Incoming message already received. No new copy was saved.")
        );
    }

    fn text(seq: u64, body: &[u8]) -> Vec<u8> {
        [b"T".as_slice(), &seq.to_be_bytes(), body].concat()
    }

    #[test]
    fn cancel_after_ack_preserves_peer_evidence_while_receipt_commit_is_pending() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            for deny_commit in [false, true] {
                let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
                let mut store = open(&dir);
                store.delivery.enqueue(1, [5; 16], b"sent", false).unwrap();
                let (task, mut peer, mut observation) = start_observed(store, true);
                confirm(&mut peer, false, BINDING.room).await.unwrap();
                assert_eq!(
                    frame(&mut peer, HEADER + MAX_TEXT)
                        .await
                        .unwrap()
                        .as_slice(),
                    text(1, b"sent")
                );
                assert!(observation.interrupted().is_none());
                write(&mut peer, &text(1, b"reply")).await.unwrap();
                assert_eq!(frame(&mut peer, HEADER).await.unwrap().as_slice(), ack(1));
                let partial = observation.interrupted().unwrap();
                assert!(
                    partial.contains("Incoming message saved")
                        && partial.contains("may have arrived")
                );

                // Occupy the only blocking worker before the ACK arrives.
                // A directory at SQLite's journal path prevents the next write.
                let journal = dir.path().join("texts.sqlite-journal");
                if deny_commit {
                    std::fs::create_dir(&journal).unwrap();
                }
                let (resume, pause) = oneshot::channel::<()>();
                let blocker = spawn_blocking(move || pause.blocking_recv());
                write(&mut peer, &ack(1)).await.unwrap();
                timeout(IO_LIMIT, observation.0.wait_for(|p| p.matching_receipt))
                    .await
                    .unwrap()
                    .unwrap();
                assert!(!task.is_finished());
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                let notice = observation.interrupted().unwrap();
                assert_eq!(notice, format!("{RECEIPT} Incoming message saved."));
                resume.send(()).unwrap();
                blocker.await.unwrap().unwrap();
                // A fence behind the detached commit on this one-worker pool.
                spawn_blocking(|| ()).await.unwrap();
                if deny_commit {
                    std::fs::remove_dir(journal).unwrap();
                }
                let state = open(&dir).delivery.checkpoint().unwrap();
                assert_eq!(state.acknowledged_through, u64::from(!deny_commit));
                assert_eq!(state.pending.len(), usize::from(deny_commit));
                assert_eq!(state.inbound_replay.len(), 1);
                assert_eq!(observation.interrupted().unwrap(), notice);
            }
        });
    }

    #[tokio::test]
    async fn wrong_protocol_or_id_never_prepares_or_offers_text() {
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut store = open(&dir);
        store
            .delivery
            .enqueue(1, [5; 16], b"queued", false)
            .unwrap();
        drop(store);
        for marker in [HOST, b"IARSEE-TEXT\x02G", GUEST] {
            let (task, mut peer) = start(open(&dir), true);
            peer.write_all(marker).await.unwrap();
            if marker == GUEST {
                peer.write_all(&[9; 32]).await.unwrap();
            }
            assert!(task.await.unwrap().is_err());
            let mut reply = Vec::new();
            peer.read_to_end(&mut reply).await.unwrap();
            let mut expected = HOST.to_vec();
            if marker == GUEST {
                expected.extend_from_slice(&BINDING.room);
            }
            assert_eq!(reply, expected);
            let state = open(&dir).delivery.checkpoint().unwrap();
            assert_eq!(state.submitted_through, 0);
        }
    }

    #[tokio::test]
    async fn malformed_or_rejected_input_gets_no_ack() {
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut store = open(&dir);
        store.delivery.receive(1, b"original").unwrap();
        let revision = store.delivery.checkpoint().unwrap().revision;
        drop(store);
        for bad in [
            vec![],
            b"--".to_vec(),
            ack(1).to_vec(),
            text(1, b"conflict"),
            text(3, b"gap"),
            text(2, b""),
            text(2, b"\xff"),
            text(2, b"hidden\nline"),
            text(2, &[b'x'; MAX_TEXT + 1]),
        ] {
            let (task, mut peer) = start(open(&dir), false);
            confirm(&mut peer, false, BINDING.room).await.unwrap();
            assert_eq!(frame(&mut peer, 1).await.unwrap().as_slice(), b"-");
            write(&mut peer, &bad).await.unwrap();
            let error = task.await.unwrap().unwrap_err();
            if bad == text(1, b"conflict") || bad == text(3, b"gap") {
                assert_eq!(error, HISTORY);
            }
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            assert_eq!(open(&dir).delivery.checkpoint().unwrap().revision, revision);
        }
    }

    #[tokio::test]
    async fn failed_receipt_send_distinguishes_a_new_save_from_a_replay() {
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let before = open(&dir).delivery.checkpoint().unwrap().revision;
        for outcome in [
            "Incoming message saved.",
            "Incoming message already received. No new copy was saved.",
        ] {
            let (task, mut peer) = start(open(&dir), false);
            confirm(&mut peer, false, BINDING.room).await.unwrap();
            assert_eq!(frame(&mut peer, 1).await.unwrap().as_slice(), b"-");
            write(&mut peer, &text(1, b"incoming")).await.unwrap();
            drop(peer);
            assert_eq!(
                task.await.unwrap().unwrap_err(),
                format!("Could not send a receipt. {outcome}")
            );
            let state = open(&dir).delivery.checkpoint().unwrap();
            assert_eq!(state.revision, before + 1);
            assert_eq!(state.inbound_replay.len(), 1);
        }
    }

    #[tokio::test]
    async fn abrupt_exit_after_receive_before_ack_retries_exactly_once() {
        use std::{
            io,
            path::Path,
            pin::Pin,
            process::{Command, exit},
            task::{Context, Poll},
        };
        const CHILD: &str = "IARSEE_TEST_RECEIVE_EXIT";
        const TEST: &str =
            "exchange::tests::abrupt_exit_after_receive_before_ack_retries_exactly_once";
        const EXIT: i32 = 73;

        // Fail at the receiver's very first write after durable acceptance.
        // The sender must never see even the length prefix of that ACK.
        struct ExitBeforeAck(
            tokio::io::WriteHalf<DuplexStream>,
            Option<watch::Receiver<Progress>>,
        );
        impl AsyncWrite for ExitBeforeAck {
            fn poll_write(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                bytes: &[u8],
            ) -> Poll<io::Result<usize>> {
                if self
                    .1
                    .as_ref()
                    .is_some_and(|rx| rx.borrow().incoming == Some(InboundStatus::Accepted))
                {
                    exit(EXIT);
                }
                Pin::new(&mut self.0).poll_write(cx, bytes)
            }
            fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                Pin::new(&mut self.0).poll_flush(cx)
            }
            fn poll_shutdown(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<io::Result<()>> {
                Pin::new(&mut self.0).poll_shutdown(cx)
            }
        }

        fn stores(root: &Path, create: bool) -> [Leased; 2] {
            let peer = Binding {
                local_pin: BINDING.peer_pin,
                peer_pin: BINDING.local_pin,
                ..BINDING
            };
            [("a", BINDING, [4; 32]), ("b", peer, [7; 32])].map(|(name, binding, key)| {
                let lease = File::options()
                    .read(true)
                    .write(true)
                    .create_new(create)
                    .open(root.join(format!("{name}.lock")))
                    .unwrap();
                lease.try_lock().unwrap();
                let path = root.join(format!("{name}.sqlite"));
                let db = if create {
                    Store::open(&path, key)
                } else {
                    Store::open_existing(&path, key)
                }
                .unwrap();
                Leased {
                    delivery: Delivery::open(db, binding, create).unwrap(),
                    _lease: lease.into(),
                    permit: None,
                }
            })
        }

        let child = std::env::var_os(CHILD);
        let directory;
        let root = if let Some(ref path) = child {
            assert!(std::env::args_os().skip(1).eq(["--exact", TEST]));
            Path::new(path)
        } else {
            directory = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            let root = directory.path();
            {
                let [mut a, _b] = stores(root, true);
                a.delivery.enqueue(1, [5; 16], b"first", false).unwrap();
                a.delivery.enqueue(2, [6; 16], b"later", false).unwrap();
            }
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST])
                .env(CHILD, root)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(EXIT));
            root
        };

        let [a, b] = stores(root, false);
        let sender = a.delivery.checkpoint().unwrap();
        let receiver = b.delivery.checkpoint().unwrap();
        if child.is_none() {
            assert_eq!(
                (sender.submitted_through, sender.acknowledged_through),
                (1, 0)
            );
            assert_eq!(sender.pending.len(), 2);
            for (item, (seq, attempt, body)) in sender
                .pending
                .iter()
                .zip([(1, [5; 16], b"first"), (2, [6; 16], b"later")])
            {
                assert_eq!((item.sequence, item.attempt), (seq, attempt));
                assert_eq!(item.body.as_bytes(), body);
            }
            assert_eq!(receiver.inbound_through, 1);
            assert_eq!(receiver.inbound_replay.len(), 1);
            assert_eq!(receiver.inbound_replay[0].body.as_bytes(), b"first");
        }
        let (left, right) = duplex(8192);
        let (progress, rx) = watch::channel(Progress::default());
        let (read, write) = tokio::io::split(right);
        let right = tokio::io::join(read, ExitBeforeAck(write, child.is_some().then_some(rx)));
        let outgoing = watch::channel(Progress::default()).0;
        let (sent, received) = tokio::join!(
            transfer(
                left,
                true,
                Review::new(&sender, true).unwrap(),
                a,
                &outgoing
            ),
            transfer(
                right,
                false,
                Review::new(&receiver, false).unwrap(),
                b,
                &progress
            )
        );
        assert!(child.is_none(), "child did not stop before ACK");
        assert!(sent.unwrap().sent);
        let report = received.unwrap();
        assert!(report.duplicate && !report.received && !report.sent);
        let [a, b] = stores(root, false);
        let after = a.delivery.checkpoint().unwrap();
        assert_eq!(
            (after.submitted_through, after.acknowledged_through),
            (1, 1)
        );
        assert_eq!(after.revision, sender.revision + 1);
        assert_eq!(after.pending.len(), 1);
        assert_eq!(after.pending[0].sequence, 2);
        assert_eq!(after.pending[0].attempt, [6; 16]);
        assert_eq!(after.pending[0].body.as_bytes(), b"later");
        let unchanged = b.delivery.checkpoint().unwrap();
        assert_eq!(unchanged.revision, receiver.revision);
        assert_eq!(
            unchanged.content_digest().unwrap(),
            receiver.content_digest().unwrap()
        );
    }

    #[tokio::test]
    async fn lost_or_wrong_ack_keeps_original_submission_for_explicit_retry() {
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut store = open(&dir);
        store.delivery.enqueue(1, [5; 16], b"sent", false).unwrap();
        store.delivery.enqueue(2, [6; 16], b"later", false).unwrap();
        drop(store);
        for reply in [None, Some(ack(2)), Some(ack(1))] {
            let (task, mut peer) = start(open(&dir), true);
            confirm(&mut peer, false, BINDING.room).await.unwrap();
            let offered = frame(&mut peer, HEADER + MAX_TEXT).await.unwrap();
            assert_eq!(offered.as_slice(), text(1, b"sent"));
            write(&mut peer, &text(1, b"incoming")).await.unwrap();
            assert_eq!(frame(&mut peer, HEADER).await.unwrap().as_slice(), ack(1));
            if let Some(bytes) = reply {
                write(&mut peer, &bytes).await.unwrap();
            }
            drop(peer);
            let result = task.await.unwrap();
            let state = open(&dir).delivery.checkpoint().unwrap();
            assert_eq!(state.inbound_replay.len(), 1);
            assert_eq!(state.submitted_through, 1);
            if reply == Some(ack(1)) {
                let report = result.unwrap();
                assert!(report.sent && report.duplicate && !report.received);
                assert_eq!(state.pending[0].sequence, 2);
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("may have arrived"));
                // Only the first exchange committed the inbound message.
                assert_eq!(error.contains("Incoming message saved"), reply.is_none());
                assert_eq!(error.contains("already received"), reply.is_some());
                assert_eq!(state.acknowledged_through, 0);
                assert_eq!(state.pending[0].attempt, [5; 16]);
            }
        }
    }

    #[tokio::test]
    async fn cancelling_during_confirmation_closes_tls_without_submission() {
        let service = Service::new(&tokio::runtime::Handle::current());
        let guest = Device::generate().unwrap();
        let binding = Binding {
            local_pin: service.device_pin().unwrap(),
            peer_pin: guest.fingerprint(),
            ..BINDING
        };
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let path = dir.path().join("texts.sqlite");
        let mut db = Delivery::open(Store::open(&path, [4; 32]).unwrap(), binding, true).unwrap();
        db.enqueue(1, [5; 16], b"queued", false).unwrap();
        let state = db.checkpoint().unwrap();
        let lease = tempfile::tempfile_in(dir.path()).unwrap();
        lease.try_lock().unwrap();
        let exchange = Exchange::new(&service, db, lease, &state, true).unwrap();
        let (tx, rx) = oneshot::channel();
        let host = tokio::spawn(exchange.host(Ipv4Addr::LOCALHOST, guest.card(), tx));
        timeout(IO_LIMIT, async {
            let mut peer = iarsee_direct::join(&guest, &rx.await.unwrap())
                .await
                .unwrap();
            let mut marker = [0; HOST.len()];
            peer.read_exact(&mut marker).await.unwrap();
            assert_eq!(&marker, HOST);
            host.abort();
            assert!(host.await.unwrap_err().is_cancelled());
            assert!(matches!(peer.read(&mut [0]).await, Ok(0) | Err(_)));
        })
        .await
        .unwrap();
        let db = Store::open_existing(&path, [4; 32]).unwrap();
        let reopened = Delivery::open(db, binding, false).unwrap();
        assert_eq!(reopened.checkpoint().unwrap().revision, state.revision);
    }

    #[test]
    fn queued_preparation_checks_revocation_expiry_and_waiter_at_execution() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let service = Service::new(&tokio::runtime::Handle::current());
            let binding = Binding {
                local_pin: service.device_pin().unwrap(),
                ..BINDING
            };
            for stop in [
                State::Cancelled,
                State::Expired,
                State::Attention(iarsee_delivery::schedule::Reason::Stopped),
            ] {
                let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
                let path = dir.path().join("texts.sqlite");
                let mut db =
                    Delivery::open(Store::open(&path, [4; 32]).unwrap(), binding, true).unwrap();
                db.enqueue(1, [5; 16], b"queued", false).unwrap();
                let lease = File::create(dir.path().join("lease")).unwrap();
                lease.try_lock().unwrap();
                let lifetime = if stop == State::Expired {
                    Duration::from_secs(1)
                } else {
                    TOTAL
                };
                let mut retry = Retry::opt_in(binding, db.checkpoint().unwrap(), lifetime).unwrap();
                let exchange = retry.begin(&service, db, lease, binding).unwrap().unwrap();
                let (resume, wait) = oneshot::channel::<()>();
                let blocker = spawn_blocking(move || wait.blocking_recv());
                let mut work = Box::pin(exchange.store.prepare(exchange.review));
                // Poll once to enqueue behind the only worker.
                tokio::select! {
                    biased;
                    _ = &mut work => panic!("worker was not blocked"),
                    _ = std::future::ready(()) => {}
                }
                let waiting = match stop {
                    State::Cancelled => {
                        retry.revoke();
                        Some(work)
                    }
                    State::Expired => {
                        tokio::time::sleep(lifetime).await;
                        Some(work)
                    }
                    _ => {
                        drop(work);
                        None
                    }
                };
                assert!(retry.schedule().is_err());
                resume.send(()).unwrap();
                blocker.await.unwrap().unwrap();
                if let Some(work) = waiting {
                    assert!(work.await.is_err());
                }
                spawn_blocking(|| ()).await.unwrap();
                let lease = File::open(dir.path().join("lease")).unwrap();
                lease.try_lock().unwrap();
                let db = Delivery::open(
                    Store::open_existing(&path, [4; 32]).unwrap(),
                    binding,
                    false,
                )
                .unwrap();
                retry.finish(&db, false).unwrap();
                let schedule = retry.schedule().unwrap();
                assert_eq!(schedule.state(), stop);
                assert!(!schedule.evidence().offered);
                assert_eq!(db.checkpoint().unwrap().submitted_through, 0);
            }
        });
    }

    #[tokio::test]
    async fn cancelling_a_blocked_operation_leaves_its_lease_with_the_worker() {
        let dir = tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let store = open(&dir);
        let (started, ready) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let task = tokio::spawn(store.apply(move |_| {
            started.send(()).unwrap();
            wait.blocking_recv().unwrap();
            Ok(())
        }));
        ready.await.unwrap();
        task.abort();
        assert!(task.await.is_err());
        let other = File::open(dir.path().join("lease")).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        resume.send(()).unwrap();
        timeout(IO_LIMIT, spawn_blocking(move || other.lock()))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
