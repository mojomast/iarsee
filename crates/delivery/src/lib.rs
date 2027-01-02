//! Durable local delivery bookkeeping for one explicitly bound conversation.
//! This crate neither sends messages nor verifies remote identity. See
//! `README.md` for the integration contract.

#![cfg(not(target_family = "wasm"))]

use std::fmt;

use iarsee_private_store::Store;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod format;
pub mod lifecycle;
pub mod schedule;
pub mod transcript;

pub use format::Body;

/// Maximum size of a message or draft.
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// Maximum number of outbound messages awaiting acknowledgment.
pub const MAX_PENDING: usize = 64;
/// Number of most recent inbound messages and outbound receipts kept, each.
pub const REPLAY_WINDOW: usize = 64;

/// Opaque conversation ID and exact, role-specific identities verified by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Binding {
    pub room: [u8; 32],
    pub local_pin: [u8; 32],
    pub peer_pin: [u8; 32],
}

/// Caller-generated discriminator reused with the original sequence on a retry.
pub type Attempt = [u8; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboundStatus {
    Queued,
    Submitted,
    Acknowledged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboundStatus {
    Accepted,
    Duplicate,
}

#[derive(Deserialize, Serialize)]
pub struct Outgoing {
    pub sequence: u64,
    pub attempt: Attempt,
    pub body: Body,
    cleared_draft: bool,
}

#[derive(Deserialize, Serialize)]
pub struct Incoming {
    pub sequence: u64,
    pub body: Body,
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    sequence: u64,
    attempt: Attempt,
    body_digest: [u8; 32],
    cleared_draft: bool,
}

/// An owned view of the last committed state, ordered by sequence.
#[derive(Deserialize, Serialize)]
pub struct Checkpoint {
    #[serde(skip)]
    pub revision: u64,
    pub binding: Binding,
    pub next_sequence: u64,
    /// Highest sequence marked for a submission attempt, including later ACKs.
    pub submitted_through: u64,
    pub acknowledged_through: u64,
    pub inbound_through: u64,
    #[serde(deserialize_with = "format::bounded_vec::<_, MAX_PENDING, _>")]
    pub pending: Vec<Outgoing>,
    #[serde(deserialize_with = "format::bounded_vec::<_, REPLAY_WINDOW, _>")]
    pub inbound_replay: Vec<Incoming>,
    pub draft: Option<Body>,
    #[serde(deserialize_with = "format::bounded_vec::<_, REPLAY_WINDOW, _>")]
    receipts: Vec<Receipt>,
}

impl Checkpoint {
    /// Compare the exact versioned payload across a released lease. Keep this
    /// value local to the review and compare `revision` separately (it belongs
    /// to the store). This cannot establish which snapshot is newest.
    pub fn content_digest(&self) -> Result<[u8; 32], Error> {
        let encoded = format::encode(self)?;
        let mut bytes = [0; 32];
        bytes.copy_from_slice(digest(&SHA256, &encoded).as_ref());
        Ok(bytes)
    }

    /// Inspect an earlier enqueue without writing. An expired receipt or a
    /// conflicting attempt never proves that this particular body was saved.
    pub fn enqueue_status(
        &self,
        sequence: u64,
        attempt: Attempt,
        body: &[u8],
        clear_draft: bool,
    ) -> Result<OutboundStatus, Error> {
        require_sequence(sequence)?;
        if sequence >= self.next_sequence {
            return Err(Error::NotQueued);
        }
        enqueue_retry(self, sequence, attempt, &Body::new(body)?, clear_draft)
    }

    fn empty(binding: Binding) -> Self {
        Self {
            revision: 0,
            binding,
            next_sequence: 1,
            submitted_through: 0,
            acknowledged_through: 0,
            inbound_through: 0,
            pending: Vec::new(),
            inbound_replay: Vec::new(),
            draft: None,
            receipts: Vec::new(),
        }
    }

    fn require_revision(&self, expected: u64) -> Result<(), Error> {
        if self.revision != expected {
            return Err(iarsee_private_store::Error::Conflict {
                expected,
                actual: self.revision,
            }
            .into());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum Error {
    Store(iarsee_private_store::Error),
    NotInitialized,
    BindingMismatch,
    InvalidCheckpoint,
    UnsupportedVersion(u8),
    BodyTooLarge,
    OutboxFull,
    InvalidSequence,
    SequenceExhausted,
    SequenceGap { expected: u64, actual: u64 },
    SequenceConflict,
    ReplayExpired,
    NotQueued,
    NotSubmitted,
    DraftChanged,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "{error}"),
            Self::NotInitialized => f.write_str("delivery checkpoint is not initialized"),
            Self::BindingMismatch => f.write_str("delivery checkpoint has a different binding"),
            Self::InvalidCheckpoint => f.write_str("delivery checkpoint is malformed"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported delivery checkpoint version {version}")
            }
            Self::BodyTooLarge => write!(f, "message or draft exceeds {MAX_BODY_BYTES} bytes"),
            Self::OutboxFull => f.write_str("delivery outbox is full"),
            Self::InvalidSequence => f.write_str("sequence numbers start at one"),
            Self::SequenceExhausted => f.write_str("outbound sequence numbers are exhausted"),
            Self::SequenceGap { expected, actual } => {
                write!(f, "expected sequence {expected}, received {actual}")
            }
            Self::SequenceConflict => f.write_str("sequence is already bound to different data"),
            Self::ReplayExpired => f.write_str("sequence is older than the retained replay window"),
            Self::NotQueued => f.write_str("message is not queued"),
            Self::NotSubmitted => f.write_str("message was not marked for submission"),
            Self::DraftChanged => f.write_str("draft no longer matches the message"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}

impl From<iarsee_private_store::Error> for Error {
    fn from(error: iarsee_private_store::Error) -> Self {
        Self::Store(error)
    }
}

pub struct Delivery {
    store: Store,
    binding: Binding,
}

impl Delivery {
    /// Commit the binding and initial draft together as revision one. An
    /// occupied store returns a revision conflict even if the binding matches.
    pub fn create_with_draft(
        mut store: Store,
        binding: Binding,
        draft: &[u8],
    ) -> Result<Self, Error> {
        let mut checkpoint = Checkpoint::empty(binding);
        checkpoint.draft = Some(Body::new(draft)?);
        store.commit(0, &format::encode(&checkpoint)?)?;
        Ok(Self { store, binding })
    }

    /// Authenticate and validate the entire checkpoint without writing to the
    /// store. The returned binding is for review; independently verify the pins
    /// before calling [`Self::open`] with `create = false`.
    pub fn inspect_binding(store: &Store) -> Result<Binding, Error> {
        let (_, bytes) = store.read()?.ok_or(Error::NotInitialized)?;
        Ok(format::decode(&Zeroizing::new(bytes))?.binding)
    }

    /// Use a dedicated store and independent vault key for this conversation.
    /// Only `create = true` binds a pristine store. Existing state must match
    /// all three binding fields, including when creation is requested.
    pub fn open(mut store: Store, binding: Binding, create: bool) -> Result<Self, Error> {
        match store.read()? {
            Some(snapshot) => {
                decode_bound(snapshot, binding)?;
            }
            None if create => {
                store.commit(0, &format::encode(&Checkpoint::empty(binding))?)?;
            }
            None => return Err(Error::NotInitialized),
        }
        Ok(Self { store, binding })
    }

    /// Read a consistent view. Plaintext is available to the caller in memory.
    pub fn checkpoint(&self) -> Result<Checkpoint, Error> {
        let snapshot = self.store.read()?.ok_or(Error::NotInitialized)?;
        decode_bound(snapshot, self.binding)
    }

    /// Save or clear a draft from the given checkpoint revision.
    pub fn set_draft(&mut self, expected_revision: u64, draft: Option<&[u8]>) -> Result<(), Error> {
        let draft = draft.map(Body::new).transpose()?;
        self.update(move |checkpoint| {
            checkpoint.require_revision(expected_revision)?;
            if checkpoint.draft == draft {
                return Ok(Update::Unchanged(()));
            }
            checkpoint.draft = draft;
            Ok(Update::Commit(()))
        })
    }

    /// Enqueue using the observed `next_sequence` and a fresh attempt ID.
    /// Retry an ambiguous call with the same sequence, attempt, body, and
    /// `clear_draft`. If requested, clear the identical draft atomically.
    pub fn enqueue(
        &mut self,
        sequence: u64,
        attempt: Attempt,
        body: &[u8],
        clear_draft: bool,
    ) -> Result<OutboundStatus, Error> {
        require_sequence(sequence)?;
        let body = Body::new(body)?;
        self.update(move |checkpoint| {
            if sequence < checkpoint.next_sequence {
                return Ok(Update::Unchanged(enqueue_retry(
                    checkpoint,
                    sequence,
                    attempt,
                    &body,
                    clear_draft,
                )?));
            }
            require_next(checkpoint.next_sequence, sequence)?;
            if checkpoint.pending.len() == MAX_PENDING {
                return Err(Error::OutboxFull);
            }
            if clear_draft {
                if checkpoint.draft.as_ref() != Some(&body) {
                    return Err(Error::DraftChanged);
                }
                checkpoint.draft = None;
            }
            checkpoint.next_sequence = sequence.checked_add(1).ok_or(Error::SequenceExhausted)?;
            checkpoint.pending.push(Outgoing {
                sequence,
                attempt,
                body,
                cleared_draft: clear_draft,
            });
            Ok(Update::Commit(OutboundStatus::Queued))
        })
    }

    /// Confirm the first pending item from a reviewed [`Self::checkpoint`].
    /// Return its original contents only once submission intent is committed.
    /// A fresh review of an already submitted front permits an explicit retry
    /// without a write. This neither sends the item nor reserves it for a sender.
    pub fn prepare_front(
        &mut self,
        expected_revision: u64,
        expected_sequence: u64,
        expected_attempt: Attempt,
    ) -> Result<Outgoing, Error> {
        self.prepare(expected_revision, expected_sequence, expected_attempt, None)
    }

    /// Bind submission to the full payload seen during a user review. Check
    /// the same snapshot from which we take the body and commit intent.
    pub fn prepare_reviewed_front(
        &mut self,
        revision: u64,
        sequence: u64,
        attempt: Attempt,
        digest: [u8; 32],
    ) -> Result<Outgoing, Error> {
        self.prepare(revision, sequence, attempt, Some(digest))
    }

    fn prepare(
        &mut self,
        expected_revision: u64,
        expected_sequence: u64,
        expected_attempt: Attempt,
        digest: Option<[u8; 32]>,
    ) -> Result<Outgoing, Error> {
        self.update(|checkpoint| {
            checkpoint.require_revision(expected_revision)?;
            require_sequence(expected_sequence)?;
            if let Some(expected) = digest
                && checkpoint.content_digest()? != expected
            {
                return Err(Error::SequenceConflict);
            }
            let front = checkpoint.pending.first().ok_or(Error::NotQueued)?;
            require_next(front.sequence, expected_sequence)?;
            if front.attempt != expected_attempt {
                return Err(Error::SequenceConflict);
            }

            let item = Outgoing {
                sequence: front.sequence,
                attempt: front.attempt,
                body: Body::new(front.body.as_bytes())?,
                cleared_draft: front.cleared_draft,
            };
            if front.sequence <= checkpoint.submitted_through {
                return Ok(Update::Unchanged(item));
            }
            checkpoint.submitted_through = front.sequence;
            Ok(Update::Commit(item))
        })
    }

    /// Record intent before the caller attempts to send. This does no I/O
    /// other than persistence. A submitted message remains pending until ACK.
    pub fn mark_submitted(&mut self, sequence: u64) -> Result<OutboundStatus, Error> {
        require_sequence(sequence)?;
        self.update(|checkpoint| {
            if sequence <= checkpoint.acknowledged_through {
                return Ok(Update::Unchanged(OutboundStatus::Acknowledged));
            }
            if sequence <= checkpoint.submitted_through {
                return Ok(Update::Unchanged(OutboundStatus::Submitted));
            }
            require_next(checkpoint.submitted_through + 1, sequence)?;
            if sequence >= checkpoint.next_sequence {
                return Err(Error::NotQueued);
            }
            checkpoint.submitted_through = sequence;
            Ok(Update::Commit(OutboundStatus::Submitted))
        })
    }

    /// Apply a peer ACK already authenticated and bound by the caller.
    /// Only the next contiguous submitted sequence can advance the ACK cursor.
    pub fn acknowledge(&mut self, sequence: u64) -> Result<OutboundStatus, Error> {
        require_sequence(sequence)?;
        self.update(|checkpoint| {
            if sequence <= checkpoint.acknowledged_through {
                return Ok(Update::Unchanged(OutboundStatus::Acknowledged));
            }
            require_next(checkpoint.acknowledged_through + 1, sequence)?;
            if sequence > checkpoint.submitted_through {
                return Err(Error::NotSubmitted);
            }
            let sent = checkpoint.pending.remove(0);
            push_recent(
                &mut checkpoint.receipts,
                Receipt {
                    sequence,
                    attempt: sent.attempt,
                    body_digest: body_digest(&sent.body),
                    cleared_draft: sent.cleared_draft,
                },
            );
            checkpoint.acknowledged_through = sequence;
            Ok(Update::Commit(OutboundStatus::Acknowledged))
        })
    }

    /// Record an authenticated inbound message before the caller takes any
    /// delivery-dependent action. Gaps, expired replays, and conflicting bytes
    /// never advance the cursor. A duplicate never adds another replay entry.
    pub fn receive(&mut self, sequence: u64, body: &[u8]) -> Result<InboundStatus, Error> {
        require_sequence(sequence)?;
        let body = Body::new(body)?;
        self.update(move |checkpoint| {
            if sequence <= checkpoint.inbound_through {
                let retained = checkpoint
                    .inbound_replay
                    .iter()
                    .find(|message| message.sequence == sequence)
                    .ok_or(Error::ReplayExpired)?;
                if retained.body != body {
                    return Err(Error::SequenceConflict);
                }
                return Ok(Update::Unchanged(InboundStatus::Duplicate));
            }
            // The comparison above guarantees inbound_through is below u64::MAX.
            require_next(checkpoint.inbound_through + 1, sequence)?;
            push_recent(&mut checkpoint.inbound_replay, Incoming { sequence, body });
            checkpoint.inbound_through = sequence;
            Ok(Update::Commit(InboundStatus::Accepted))
        })
    }

    fn update<T>(
        &mut self,
        apply: impl FnOnce(&mut Checkpoint) -> Result<Update<T>, Error>,
    ) -> Result<T, Error> {
        let mut checkpoint = self.checkpoint()?;
        match apply(&mut checkpoint)? {
            Update::Unchanged(result) => Ok(result),
            Update::Commit(result) => {
                self.store
                    .commit(checkpoint.revision, &format::encode(&checkpoint)?)?;
                Ok(result)
            }
        }
    }
}

enum Update<T> {
    Unchanged(T),
    Commit(T),
}

fn decode_bound((revision, bytes): (u64, Vec<u8>), binding: Binding) -> Result<Checkpoint, Error> {
    let bytes = Zeroizing::new(bytes);
    let mut checkpoint = format::decode(&bytes)?;
    if checkpoint.binding != binding {
        return Err(Error::BindingMismatch);
    }
    checkpoint.revision = revision;
    Ok(checkpoint)
}

fn enqueue_retry(
    checkpoint: &Checkpoint,
    sequence: u64,
    attempt: Attempt,
    body: &Body,
    clear_draft: bool,
) -> Result<OutboundStatus, Error> {
    if sequence <= checkpoint.acknowledged_through {
        let receipt = checkpoint
            .receipts
            .iter()
            .find(|receipt| receipt.sequence == sequence)
            .ok_or(Error::ReplayExpired)?;
        if receipt.attempt != attempt
            || receipt.cleared_draft != clear_draft
            || receipt.body_digest != body_digest(body)
        {
            return Err(Error::SequenceConflict);
        }
        return Ok(OutboundStatus::Acknowledged);
    }
    let index = (sequence - checkpoint.acknowledged_through - 1) as usize;
    let queued = checkpoint
        .pending
        .get(index)
        .ok_or(Error::InvalidCheckpoint)?;
    if queued.sequence != sequence {
        return Err(Error::InvalidCheckpoint);
    }
    if queued.attempt != attempt || queued.cleared_draft != clear_draft || queued.body != *body {
        return Err(Error::SequenceConflict);
    }
    if sequence <= checkpoint.submitted_through {
        Ok(OutboundStatus::Submitted)
    } else {
        Ok(OutboundStatus::Queued)
    }
}

fn body_digest(body: &Body) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes.copy_from_slice(digest(&SHA256, body.as_bytes()).as_ref());
    bytes
}

fn require_sequence(sequence: u64) -> Result<(), Error> {
    if sequence == 0 {
        return Err(Error::InvalidSequence);
    }
    Ok(())
}

fn require_next(expected: u64, actual: u64) -> Result<(), Error> {
    if expected != actual {
        return Err(Error::SequenceGap { expected, actual });
    }
    Ok(())
}

fn push_recent<T>(window: &mut Vec<T>, value: T) {
    if window.len() == REPLAY_WINDOW {
        window.remove(0);
    }
    window.push(value);
}

#[cfg(test)]
mod tests;
