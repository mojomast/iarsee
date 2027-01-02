use crate::mls::{Caller, Envelope, Pin};
use iarsee_private_store::{Error as StoreError, Store};
use std::collections::VecDeque;

#[cfg(test)]
#[path = "checkpoint.rs"]
mod checkpoint;
#[path = "codec.rs"]
mod codec;

pub const MAX_ITEMS: usize = 4;
pub const MAX_ITEM_BYTES: usize = 8192;
pub const MAX_BYTES: usize = 16384;
pub const TTL_SECONDS: u64 = 300;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    InvalidSize,
    Conflict,
    Stale,
    Full,
    WrongHead,
    ClockOverflow,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Stored,
    AlreadyPending,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    envelope: Envelope,
    expires: u64,
}

// One fixed, ordered, one-way route. The simulated clock advances explicitly.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mailbox {
    sender: Pin,
    recipient: Pin,
    now: u64,
    highest: u64,
    // Last FIFO removal by ACK or expiry. Survives an empty checkpoint.
    retired: u64,
    pending: VecDeque<Entry>,
}

impl Mailbox {
    pub fn new(sender: Pin, recipient: Pin) -> Self {
        Self {
            sender,
            recipient,
            now: 0,
            highest: 0,
            retired: 0,
            pending: VecDeque::new(),
        }
    }

    pub fn advance(&mut self, seconds: u64) -> Result<(), Error> {
        self.now = self.now.checked_add(seconds).ok_or(Error::ClockOverflow)?;
        while self
            .pending
            .front()
            .is_some_and(|entry| entry.expires <= self.now)
        {
            self.retire_head();
        }
        Ok(())
    }

    pub fn put(&mut self, caller: Caller<'_>, envelope: &Envelope) -> Result<Status, Error> {
        if !self.sender.authorizes(caller) {
            return Err(Error::Unauthorized);
        }
        if !valid_size(envelope) {
            return Err(Error::InvalidSize);
        }
        if let Some(old) = self.pending.iter().find(|e| e.envelope.id == envelope.id) {
            return if &old.envelope == envelope {
                Ok(Status::AlreadyPending)
            } else {
                Err(Error::Conflict)
            };
        }
        if envelope.id <= self.highest {
            return Err(Error::Stale);
        }
        if self.pending.len() >= MAX_ITEMS || self.wire_bytes() + envelope.size() > MAX_BYTES {
            return Err(Error::Full);
        }
        let expires = self
            .now
            .checked_add(TTL_SECONDS)
            .ok_or(Error::ClockOverflow)?;
        self.pending.push_back(Entry {
            envelope: envelope.clone(),
            expires,
        });
        self.highest = envelope.id;
        Ok(Status::Stored)
    }

    pub fn peek(&self, caller: Caller<'_>) -> Result<Option<&Envelope>, Error> {
        if !self.recipient.authorizes(caller) {
            return Err(Error::Unauthorized);
        }
        Ok(self.pending.front().map(|e| &e.envelope))
    }

    pub fn ack(&mut self, caller: Caller<'_>, id: u64) -> Result<(), Error> {
        if !self.recipient.authorizes(caller) {
            return Err(Error::Unauthorized);
        }
        if self.pending.front().map(|e| e.envelope.id) != Some(id) {
            return Err(Error::WrongHead);
        }
        self.retire_head();
        Ok(())
    }

    fn retire_head(&mut self) {
        self.retired = self.pending.pop_front().expect("checked head").envelope.id;
    }

    fn wire_bytes(&self) -> usize {
        self.pending.iter().map(|e| e.envelope.size()).sum()
    }
}

pub(crate) fn valid_size(envelope: &Envelope) -> bool {
    !envelope.welcome.is_empty()
        && !envelope.message.is_empty()
        && envelope.size() <= MAX_ITEM_BYTES
}

/// One directed route. Keep only the independent pins between transactions;
/// every operation starts from an authenticated, validated checkpoint.
pub(crate) struct Broker {
    store: Option<Store>,
    sender: Pin,
    recipient: Pin,
}

impl Broker {
    pub(crate) fn create(
        mut store: Store,
        sender: Pin,
        recipient: Pin,
        now: u64,
    ) -> Result<Self, &'static str> {
        let mut queue = Mailbox::new(sender.clone(), recipient.clone());
        queue.advance(now).map_err(queue_error)?;
        // Revision zero is the authenticated, never-committed store.
        queue
            .commit_checkpoint(&mut store, 0)
            .map_err(|_| "mailbox creation failed")?;
        Ok(Self {
            store: Some(store),
            sender,
            recipient,
        })
    }

    /// Supply Store::open_existing. Even a valid revision zero cannot reopen.
    pub(crate) fn open(
        store: Store,
        sender: Pin,
        recipient: Pin,
        now: u64,
    ) -> Result<Self, &'static str> {
        let mut broker = Self {
            store: Some(store),
            sender,
            recipient,
        };
        broker.transact(now, |_| Ok(()))?;
        Ok(broker)
    }

    pub(crate) fn put(
        &mut self,
        caller: Caller<'_>,
        now: u64,
        envelope: &Envelope,
    ) -> Result<Status, &'static str> {
        self.transact(now, |queue| queue.put(caller, envelope))
    }

    pub(crate) fn peek(
        &mut self,
        caller: Caller<'_>,
        now: u64,
    ) -> Result<Option<Envelope>, &'static str> {
        self.transact(now, |queue| Ok(queue.peek(caller)?.cloned()))
    }

    pub(crate) fn ack(
        &mut self,
        caller: Caller<'_>,
        now: u64,
        id: u64,
    ) -> Result<(), &'static str> {
        self.transact(now, |queue| queue.ack(caller, id))
    }

    pub(crate) fn health(&mut self, now: u64) -> Result<(usize, usize), &'static str> {
        self.transact(now, |queue| Ok((queue.pending.len(), queue.wire_bytes())))
    }

    fn transact<T>(
        &mut self,
        now: u64,
        operation: impl FnOnce(&mut Mailbox) -> Result<T, Error>,
    ) -> Result<T, &'static str> {
        let store = self.store.as_mut().ok_or("mailbox requires reopen")?;
        let (revision, mut queue) =
            Mailbox::read_checkpoint(store, &self.sender, &self.recipient, None)
                .map_err(|_| "invalid mailbox checkpoint")?;
        let elapsed = now.checked_sub(queue.now).ok_or("clock moved backward")?;
        queue.advance(elapsed).map_err(queue_error)?;
        let result = operation(&mut queue).map_err(queue_error)?;
        // Even a peek or duplicate put must commit the clock and expiry, and
        // must not report a result if another writer changed the head.
        match queue.commit_checkpoint(store, revision) {
            Ok(_) => Ok(result),
            // Discard the candidate. A new request rereads the winning revision
            // and rechecks the operation; never replay an ACK automatically.
            Err(StoreError::Conflict { .. }) => Err("mailbox revision conflict"),
            Err(_) => {
                self.store = None;
                Err("mailbox commit uncertain; reopen required")
            }
        }
    }
}

fn queue_error(error: Error) -> &'static str {
    match error {
        Error::Unauthorized => "unauthorized mailbox caller",
        Error::InvalidSize => "invalid envelope size",
        Error::Conflict => "conflicting envelope",
        Error::Stale => "stale envelope",
        Error::Full => "mailbox full",
        Error::WrongHead => "wrong mailbox head",
        Error::ClockOverflow => "mailbox clock overflow",
    }
}
