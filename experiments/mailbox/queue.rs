use crate::mls::{Caller, Envelope, Pin};
use std::collections::VecDeque;

#[cfg(test)]
#[path = "checkpoint.rs"]
mod checkpoint;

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

#[cfg_attr(
    test,
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
struct Entry {
    envelope: Envelope,
    expires: u64,
}

// One fixed, ordered, one-way route. The simulated clock advances explicitly.
#[cfg_attr(
    test,
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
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
        let bytes: usize = self.pending.iter().map(|e| e.envelope.size()).sum();
        if self.pending.len() >= MAX_ITEMS || bytes + envelope.size() > MAX_BYTES {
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
}

fn valid_size(envelope: &Envelope) -> bool {
    !envelope.welcome.is_empty()
        && !envelope.message.is_empty()
        && envelope.size() <= MAX_ITEM_BYTES
}
