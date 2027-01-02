//! Event-driven consent for one reviewed outbox front. No timers, transport,
//! persisted authorization or automatic advance to another item. Use one
//! schedule per exclusively leased conversation. On restart use `default()`.
//!
//! Supply elapsed time from one monotonic clock. Arrange a one-shot wake at
//! [`Schedule::next_wake`]. Call [`Schedule::begin`] before starting work and
//! [`Schedule::offer`] immediately before handing bytes to the verified peer.
//! Serialize these decisions with revocation. Cancel the transport on expiry,
//! replacement or revocation, then finish the flight even if interrupted.
//! The caller authenticates and commits ACKs under the same lease; this module
//! only observes receipts. A local decision cannot recall bytes already offered.

use std::{sync::Arc, time::Duration};

use crate::{Attempt, Binding, Checkpoint, Delivery, Error, Outgoing, body_digest};

// Six starts at most, including connection failures. Delay from completion,
// never catch up missed intervals with a burst.
const RETRY_SECONDS: [u64; 5] = [1, 2, 4, 8, 8];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    ReceiveOnly,
    Waiting {
        due: Duration,
    },
    InFlight,
    Cancelled,
    Expired,
    Attention(Reason),
    Acknowledged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    ReviewChanged,
    DeliveryError,
    ClockReversed,
    Exhausted,
    Stopped,
    ReceiptUnconfirmed,
    /// The ACK cursor advanced, but the reviewed receipt is no longer retained.
    ReceiptExpired,
}

/// Cumulative observations, including after cancellation or expiry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub starts: u8,
    /// Bytes released to the caller; delivery may have happened.
    pub offered: bool,
    pub peer_acknowledged: bool,
    pub receipt_confirmed: bool,
}

pub enum Outcome {
    /// Only for transient failure or missing ACK. A retry may be a duplicate.
    Retryable,
    /// An authenticated ACK for this flight, even if its local commit failed.
    PeerAcknowledged { binding: Binding, sequence: u64 },
    /// Permanent or ambiguous failure requiring manual review.
    Stop,
}

/// Opaque, single-use completion handle. Identity cannot collide across
/// replacements, even with identical bindings, timestamps and attempts.
#[must_use]
pub struct Flight(Arc<()>);

struct Active {
    id: Arc<()>,
    offered: bool,
}

impl Active {
    fn matches(&self, flight: &Flight) -> bool {
        Arc::ptr_eq(&self.id, &flight.0)
    }
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    revision: u64,
    digest: [u8; 32],
}

impl Snapshot {
    fn of(checkpoint: &Checkpoint) -> Result<Self, Error> {
        Ok(Self {
            revision: checkpoint.revision,
            digest: checkpoint.content_digest()?,
        })
    }
}

struct Review {
    binding: Binding,
    sequence: u64,
    attempt: Attempt,
    body_digest: [u8; 32],
    cleared_draft: bool,
    expected: Snapshot,
    submitted: Option<Snapshot>,
}

impl Review {
    fn matches_receipt(&self, checkpoint: &Checkpoint) -> bool {
        checkpoint.binding == self.binding
            && checkpoint.receipts.iter().any(|receipt| {
                receipt.sequence == self.sequence
                    && receipt.attempt == self.attempt
                    && receipt.body_digest == self.body_digest
                    && receipt.cleared_draft == self.cleared_draft
            })
    }
}

#[derive(Default)]
pub struct Schedule {
    review: Option<Review>,
    active: Option<Active>,
    state: State,
    evidence: Evidence,
    last: Duration,
    expires: Duration,
}

impl Schedule {
    /// Grant bounded retries of exactly the displayed first item. The caller
    /// independently verifies the stable room and both role-specific pins.
    /// Consumes the reviewed view so no plaintext is kept for later attempts.
    pub fn opt_in(
        verified: Binding,
        mut reviewed: Checkpoint,
        now: Duration,
        expires: Duration,
    ) -> Result<Self, Error> {
        if reviewed.binding != verified {
            return Err(Error::BindingMismatch);
        }
        let front = reviewed.pending.first().ok_or(Error::NotQueued)?;
        let mut review = Review {
            binding: verified,
            sequence: front.sequence,
            attempt: front.attempt,
            body_digest: body_digest(&front.body),
            cleared_draft: front.cleared_draft,
            expected: Snapshot::of(&reviewed)?,
            submitted: None,
        };
        // Accept only our own intent commit as a change to the review. Never
        // rebase consent on a fresh read after releasing the store.
        if reviewed.submitted_through < front.sequence {
            reviewed.submitted_through = front.sequence;
            reviewed.revision = reviewed
                .revision
                .checked_add(1)
                .ok_or(Error::InvalidCheckpoint)?;
            review.submitted = Some(Snapshot::of(&reviewed)?);
        }
        Ok(Self {
            review: Some(review),
            state: if now < expires {
                State::Waiting { due: now }
            } else {
                State::Expired
            },
            last: now,
            expires,
            ..Self::default()
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn evidence(&self) -> Evidence {
        self.evidence
    }

    pub fn next_wake(&self) -> Option<Duration> {
        match self.state {
            State::Waiting { due } => Some(due.min(self.expires)),
            State::InFlight => Some(self.expires),
            _ => None,
        }
    }

    pub fn advance(&mut self, now: Duration) {
        if self.next_wake().is_some() {
            if now < self.last {
                self.state = State::Attention(Reason::ClockReversed);
            } else if now >= self.expires {
                self.state = State::Expired;
            }
            self.last = now;
        }
    }

    /// Stop new effects immediately. Keep the completion handle valid for
    /// evidence only; the caller must still stop and join any worker.
    pub fn revoke(&mut self) {
        if self.next_wake().is_some() {
            self.state = State::Cancelled;
        }
    }

    /// Returns no work while disabled, early, busy, or stopped. A stale timer
    /// is never itself authority to submit a message.
    pub fn begin(
        &mut self,
        now: Duration,
        verified: Binding,
        delivery: &Delivery,
    ) -> Result<Option<Flight>, Error> {
        self.advance(now);
        if !matches!(self.state, State::Waiting { due } if now >= due) {
            return Ok(None);
        }
        if self.review.as_ref().is_none_or(|r| r.binding != verified) {
            self.state = State::Attention(Reason::ReviewChanged);
            return Ok(None);
        }
        self.reconcile(delivery)?;
        if !matches!(self.state, State::Waiting { .. }) {
            return Ok(None);
        }
        let id = Arc::new(());
        self.active = Some(Active {
            id: id.clone(),
            offered: false,
        });
        self.state = State::InFlight;
        self.evidence.starts += 1;
        Ok(Some(Flight(id)))
    }

    /// Check the authenticated connection's binding again, then atomically
    /// check the full reviewed snapshot and prepare at most once per flight.
    /// Use the returned original item immediately on this connection only.
    pub fn offer(
        &mut self,
        flight: &Flight,
        now: Duration,
        verified: Binding,
        delivery: &mut Delivery,
    ) -> Result<Option<Outgoing>, Error> {
        if self
            .active
            .as_ref()
            .is_none_or(|a| !a.matches(flight) || a.offered)
        {
            return Ok(None);
        }
        self.advance(now);
        if self.state != State::InFlight {
            return Ok(None);
        }
        let review = self.review.as_mut().expect("active review");
        if verified != review.binding || delivery.binding != verified {
            self.state = State::Attention(Reason::ReviewChanged);
            return Ok(None);
        }
        let item = delivery
            .prepare_reviewed_front(
                review.expected.revision,
                review.sequence,
                review.attempt,
                review.expected.digest,
            )
            .inspect_err(|_| self.state = State::Attention(Reason::DeliveryError))?;
        if let Some(submitted) = review.submitted.take() {
            review.expected = submitted;
        }
        self.active.as_mut().unwrap().offered = true;
        self.evidence.offered = true;
        Ok(Some(item))
    }

    /// Consume a joined worker's result. Late completions can add evidence
    /// after revocation, but cannot re-arm the schedule or affect a replacement.
    pub fn finish(
        &mut self,
        flight: Flight,
        now: Duration,
        outcome: Outcome,
        delivery: &Delivery,
    ) -> Result<(), Error> {
        let Some(active) = self.active.as_ref().filter(|a| a.matches(&flight)) else {
            return Ok(());
        };
        let offered = active.offered;
        self.active = None;
        self.advance(now);
        if let Outcome::PeerAcknowledged { binding, sequence } = outcome {
            let review = self.review.as_ref().expect("active review");
            if offered && binding == review.binding && sequence == review.sequence {
                self.evidence.peer_acknowledged = true;
            } else if self.state == State::InFlight {
                self.state = State::Attention(Reason::ReviewChanged);
            }
        }
        self.reconcile(delivery)?;
        if self.state == State::InFlight {
            self.state = match outcome {
                Outcome::PeerAcknowledged { .. } => State::Attention(Reason::ReceiptUnconfirmed),
                Outcome::Stop => State::Attention(Reason::Stopped),
                Outcome::Retryable => {
                    match RETRY_SECONDS.get(usize::from(self.evidence.starts - 1)) {
                        Some(&seconds) => State::Waiting {
                            due: now.saturating_add(Duration::from_secs(seconds)),
                        },
                        None => State::Attention(Reason::Exhausted),
                    }
                }
            };
        }
        Ok(())
    }

    /// Call on a checkpoint change, including a late receipt commit. A matching
    /// receipt can add evidence after a terminal decision, never authorize work.
    pub fn reconcile(&mut self, delivery: &Delivery) -> Result<(), Error> {
        let Some(review) = &self.review else {
            return Ok(());
        };
        let prior = self.state;
        let live = self.next_wake().is_some();
        if live {
            self.state = State::Attention(Reason::DeliveryError);
        }
        let checkpoint = delivery.checkpoint()?;
        if review.matches_receipt(&checkpoint) {
            self.evidence.peer_acknowledged = true;
            self.evidence.receipt_confirmed = true;
            if !matches!(prior, State::Expired | State::Cancelled) {
                self.state = State::Acknowledged;
            }
        } else if live {
            self.state = if checkpoint.binding != review.binding {
                State::Attention(Reason::ReviewChanged)
            } else if checkpoint
                .receipts
                .first()
                .is_some_and(|oldest| review.sequence < oldest.sequence)
            {
                State::Attention(Reason::ReceiptExpired)
            } else if Snapshot::of(&checkpoint)? == review.expected {
                prior
            } else {
                State::Attention(Reason::ReviewChanged)
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InboundStatus;
    use iarsee_private_store::Store;
    use tempfile::TempDir;

    const ROOM: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };
    const PEER: Binding = Binding {
        local_pin: ROOM.peer_pin,
        peer_pin: ROOM.local_pin,
        ..ROOM
    };
    const ID: Attempt = [4; 16];
    const TEST_KEY: [u8; 32] = [10; 32];
    const START: Duration = Duration::from_secs(10);
    const END: Duration = Duration::from_secs(100);
    const ACK: Outcome = Outcome::PeerAcknowledged {
        binding: ROOM,
        sequence: 1,
    };

    fn database(binding: Binding) -> (TempDir, Delivery) {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let key = if binding == ROOM { TEST_KEY } else { [11; 32] };
        let store = Store::open(&dir.path().join("queue.sqlite"), key).unwrap();
        (dir, Delivery::open(store, binding, true).unwrap())
    }

    fn queued() -> (TempDir, Delivery) {
        let (dir, mut db) = database(ROOM);
        db.enqueue(1, ID, b"first", false).unwrap();
        (dir, db)
    }

    fn consent(db: &Delivery) -> Schedule {
        Schedule::opt_in(ROOM, db.checkpoint().unwrap(), START, END).unwrap()
    }

    fn begin(schedule: &mut Schedule, db: &Delivery) -> Flight {
        schedule.begin(START, ROOM, db).unwrap().unwrap()
    }

    #[test]
    fn receive_only_on_restart_even_with_submitted_work() {
        let (dir, mut db) = queued();
        db.mark_submitted(1).unwrap();
        drop(db);
        let store = Store::open_existing(&dir.path().join("queue.sqlite"), TEST_KEY).unwrap();
        let mut db = Delivery::open(store, ROOM, false).unwrap();
        let mut schedule = Schedule::default();
        assert_eq!(schedule.state(), State::ReceiveOnly);
        assert_eq!(schedule.next_wake(), None);
        assert!(schedule.begin(START, ROOM, &db).unwrap().is_none());
        db.receive(1, b"incoming").unwrap();
        let revision = db.checkpoint().unwrap().revision;
        let mut retry = consent(&db);
        let flight = begin(&mut retry, &db);
        assert!(
            retry
                .offer(&flight, START, ROOM, &mut db)
                .unwrap()
                .is_some()
        );
        assert_eq!(db.checkpoint().unwrap().revision, revision);
        retry.finish(flight, START, Outcome::Stop, &db).unwrap();
        assert_eq!(retry.state(), State::Attention(Reason::Stopped));
    }

    #[test]
    fn lost_ack_retries_identical_item_once_then_stops_at_receipt() {
        let (_a, mut db) = queued();
        db.enqueue(2, [5; 16], b"next", false).unwrap();
        let (_b, mut peer) = database(PEER);
        let mut schedule = consent(&db);
        for (now, expected) in [
            (START, InboundStatus::Accepted),
            (START + Duration::from_secs(1), InboundStatus::Duplicate),
        ] {
            let flight = schedule.begin(now, ROOM, &db).unwrap().unwrap();
            assert!(schedule.begin(now, ROOM, &db).unwrap().is_none());
            let item = schedule
                .offer(&flight, now, ROOM, &mut db)
                .unwrap()
                .unwrap();
            assert!(
                schedule
                    .offer(&flight, now, ROOM, &mut db)
                    .unwrap()
                    .is_none()
            );
            assert_eq!((item.sequence, item.attempt), (1, ID));
            assert_eq!(item.body.as_bytes(), b"first");
            assert_eq!(
                peer.receive(item.sequence, item.body.as_bytes()).unwrap(),
                expected
            );
            if expected == InboundStatus::Duplicate {
                db.acknowledge(1).unwrap();
                schedule.finish(flight, now, ACK, &db).unwrap();
            } else {
                schedule
                    .finish(flight, now, Outcome::Retryable, &db)
                    .unwrap();
                assert!(schedule.begin(now, ROOM, &db).unwrap().is_none());
            }
        }
        assert_eq!(schedule.state(), State::Acknowledged);
        assert!(schedule.evidence().receipt_confirmed);
        assert!(schedule.begin(END, ROOM, &db).unwrap().is_none());
        assert_eq!(peer.checkpoint().unwrap().inbound_replay.len(), 1);
        let after = db.checkpoint().unwrap();
        assert_eq!(after.submitted_through, 1);
        assert_eq!(after.pending[0].sequence, 2);
    }

    #[test]
    fn late_receipt_stops_backoff_but_an_evicted_receipt_cannot_prove_ack() {
        let (_dir, mut db) = queued();
        let mut schedule = consent(&db);
        let flight = begin(&mut schedule, &db);
        schedule
            .offer(&flight, START, ROOM, &mut db)
            .unwrap()
            .unwrap();
        schedule
            .finish(flight, START, Outcome::Retryable, &db)
            .unwrap();
        let mut old = consent(&db);
        db.acknowledge(1).unwrap();
        schedule.reconcile(&db).unwrap();
        assert_eq!(schedule.state(), State::Acknowledged);
        assert_eq!(schedule.next_wake(), None);
        for sequence in 2..=crate::REPLAY_WINDOW as u64 + 1 {
            db.enqueue(sequence, [sequence as u8; 16], b"later", false)
                .unwrap();
            db.mark_submitted(sequence).unwrap();
            db.acknowledge(sequence).unwrap();
        }
        schedule.reconcile(&db).unwrap();
        assert!(schedule.evidence().receipt_confirmed);
        assert!(old.begin(START, ROOM, &db).unwrap().is_none());
        assert_eq!(old.state(), State::Attention(Reason::ReceiptExpired));
        assert_eq!(old.evidence(), Evidence::default());
    }

    #[test]
    fn binding_and_front_are_checked_at_consent_start_and_offer() {
        let (_dir, mut db) = database(ROOM);
        assert!(matches!(
            Schedule::opt_in(ROOM, db.checkpoint().unwrap(), START, END),
            Err(Error::NotQueued)
        ));
        db.enqueue(1, ID, b"first", false).unwrap();
        for other in [
            Binding {
                room: [9; 32],
                ..ROOM
            },
            Binding {
                local_pin: [9; 32],
                ..ROOM
            },
            Binding {
                peer_pin: [9; 32],
                ..ROOM
            },
            PEER,
        ] {
            assert!(matches!(
                Schedule::opt_in(other, db.checkpoint().unwrap(), START, END),
                Err(Error::BindingMismatch)
            ));
            let mut wrong = consent(&db);
            assert!(wrong.begin(START, other, &db).unwrap().is_none());
            assert_eq!(wrong.state(), State::Attention(Reason::ReviewChanged));
            let mut changed = consent(&db);
            let flight = begin(&mut changed, &db);
            assert!(
                changed
                    .offer(&flight, START, other, &mut db)
                    .unwrap()
                    .is_none()
            );
            changed
                .finish(flight, START, Outcome::Retryable, &db)
                .unwrap();
            assert_eq!(changed.next_wake(), None);
        }
        assert_eq!(db.checkpoint().unwrap().submitted_through, 0);
    }

    #[test]
    fn changed_queue_or_same_revision_replacement_cannot_redirect_consent() {
        let (_dir, mut db) = queued();
        let mut stale = consent(&db);
        let mut connecting = consent(&db);
        let flight = begin(&mut connecting, &db);
        db.enqueue(2, ID, b"tail", false).unwrap();
        assert!(stale.begin(START, ROOM, &db).unwrap().is_none());
        assert_eq!(stale.state(), State::Attention(Reason::ReviewChanged));
        assert!(connecting.offer(&flight, START, ROOM, &mut db).is_err());
        assert_eq!(db.checkpoint().unwrap().submitted_through, 0);
        for (id, body, tail) in [
            ([9; 16], "first", "tail"),
            (ID, "other", "tail"),
            (ID, "first", "changed"),
        ] {
            let (_replacement, mut other) = database(ROOM);
            other.enqueue(1, id, body.as_bytes(), false).unwrap();
            other.enqueue(2, ID, tail.as_bytes(), false).unwrap();
            let mut schedule = consent(&db);
            let flight = begin(&mut schedule, &db);
            assert!(matches!(
                schedule.offer(&flight, START, ROOM, &mut other),
                Err(Error::SequenceConflict)
            ));
            assert_eq!(other.checkpoint().unwrap().submitted_through, 0);
            schedule
                .finish(flight, START, Outcome::Retryable, &other)
                .unwrap();
            assert_eq!(schedule.next_wake(), None);
        }
    }

    #[test]
    fn replacement_rejects_stale_work_and_wrong_receipt() {
        let (_dir, mut db) = queued();
        let mut previous = consent(&db);
        let stale = begin(&mut previous, &db);
        previous.revoke();
        let mut replacement = consent(&db);
        let flight = begin(&mut replacement, &db);
        assert!(
            replacement
                .offer(&stale, END, ROOM, &mut db)
                .unwrap()
                .is_none()
        );
        replacement.finish(stale, END, ACK, &db).unwrap();
        assert_eq!(replacement.state(), State::InFlight);
        assert!(!replacement.evidence().peer_acknowledged);
        let (_other, mut divergent) = database(ROOM);
        divergent.enqueue(1, ID, b"different", false).unwrap();
        divergent.mark_submitted(1).unwrap();
        divergent.acknowledge(1).unwrap();
        replacement
            .finish(flight, START, Outcome::Retryable, &divergent)
            .unwrap();
        assert!(!replacement.evidence().receipt_confirmed);
        assert_eq!(replacement.state(), State::Attention(Reason::ReviewChanged));
    }

    #[test]
    fn revoke_blocks_handoff_and_retains_late_evidence_without_rearming() {
        let (_dir, mut db) = queued();
        let mut schedule = consent(&db);
        let flight = begin(&mut schedule, &db);
        schedule.revoke();
        assert!(
            schedule
                .offer(&flight, START, ROOM, &mut db)
                .unwrap()
                .is_none()
        );
        schedule
            .finish(flight, START, Outcome::Retryable, &db)
            .unwrap();
        assert_eq!(db.checkpoint().unwrap().submitted_through, 0);
        assert_eq!(schedule.state(), State::Cancelled);
        let mut schedule = consent(&db);
        let flight = begin(&mut schedule, &db);
        schedule
            .offer(&flight, START, ROOM, &mut db)
            .unwrap()
            .unwrap();
        schedule.revoke();
        schedule.finish(flight, START, ACK, &db).unwrap();
        assert_eq!(schedule.state(), State::Cancelled);
        assert!(schedule.evidence().offered && schedule.evidence().peer_acknowledged);
        assert!(!schedule.evidence().receipt_confirmed);
        assert_eq!(schedule.next_wake(), None);
        assert_eq!(db.checkpoint().unwrap().pending.len(), 1);
        db.acknowledge(1).unwrap();
        schedule.reconcile(&db).unwrap();
        assert!(schedule.evidence().receipt_confirmed);
        assert_eq!(schedule.state(), State::Cancelled);
    }

    #[test]
    fn peer_ack_without_commit_requires_attention_and_never_retries() {
        let (_dir, mut db) = queued();
        let mut schedule = consent(&db);
        let flight = begin(&mut schedule, &db);
        schedule
            .offer(&flight, START, ROOM, &mut db)
            .unwrap()
            .unwrap();
        schedule.finish(flight, START, ACK, &db).unwrap();
        assert_eq!(
            schedule.state(),
            State::Attention(Reason::ReceiptUnconfirmed)
        );
        assert!(schedule.evidence().peer_acknowledged);
        assert!(!schedule.evidence().receipt_confirmed);
        assert!(schedule.begin(END, ROOM, &db).unwrap().is_none());
    }

    #[test]
    fn expiry_and_clock_reversal_fail_closed_including_during_flight() {
        let (_dir, mut db) = queued();
        let mut schedule = consent(&db);
        let flight = begin(&mut schedule, &db);
        assert_eq!(schedule.next_wake(), Some(END));
        assert!(
            schedule
                .offer(&flight, END, ROOM, &mut db)
                .unwrap()
                .is_none()
        );
        schedule
            .finish(flight, END, Outcome::Retryable, &db)
            .unwrap();
        assert_eq!(schedule.state(), State::Expired);
        assert_eq!(schedule.next_wake(), None);
        let mut reversed = consent(&db);
        assert!(reversed.begin(Duration::ZERO, ROOM, &db).unwrap().is_none());
        assert_eq!(reversed.state(), State::Attention(Reason::ClockReversed));
        let now = Duration::MAX - Duration::from_millis(1);
        let mut edge =
            Schedule::opt_in(ROOM, db.checkpoint().unwrap(), now, Duration::MAX).unwrap();
        let flight = edge.begin(now, ROOM, &db).unwrap().unwrap();
        edge.finish(flight, now, Outcome::Retryable, &db).unwrap();
        assert_eq!(edge.next_wake(), Some(Duration::MAX));
        edge.advance(Duration::MAX);
        assert_eq!(edge.state(), State::Expired);
    }

    #[test]
    fn backoff_from_completion_caps_and_exhausts_without_dropping_pending() {
        let (_dir, mut db) = queued();
        let mut schedule = consent(&db);
        for seconds in [10, 12, 15, 20, 29, 38] {
            let now = Duration::from_secs(seconds);
            assert_eq!(schedule.next_wake(), Some(now));
            let flight = schedule.begin(now, ROOM, &db).unwrap().unwrap();
            schedule
                .offer(&flight, now, ROOM, &mut db)
                .unwrap()
                .unwrap();
            let done = now + Duration::from_secs(1);
            schedule
                .finish(flight, done, Outcome::Retryable, &db)
                .unwrap();
            assert!(schedule.begin(done, ROOM, &db).unwrap().is_none());
        }
        assert_eq!(schedule.evidence().starts, 6);
        assert_eq!(schedule.state(), State::Attention(Reason::Exhausted));
        assert_eq!(schedule.next_wake(), None);
        let after = db.checkpoint().unwrap();
        assert_eq!(after.revision, 3);
        assert_eq!(after.pending[0].body.as_bytes(), b"first");
    }
}
