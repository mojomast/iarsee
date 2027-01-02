//! Versioned queue checkpoints. Neither endpoint's MLS provider enters the snapshot.
use super::{MAX_BYTES, MAX_ITEMS, Mailbox, Pin, TTL_SECONDS, valid_size};
use iarsee_private_store::{Error, Store};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

// JSON byte arrays need at most four characters per byte, plus route metadata.
pub(super) const MAX_ENCODED: usize = MAX_BYTES * 4 + 4096;
pub(super) const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot<T = Mailbox> {
    pub(super) version: u8,
    pub(super) mailbox: T,
}

impl Mailbox {
    fn validate(&self) -> Result<(), Error> {
        if self.sender == self.recipient || self.pending.len() > MAX_ITEMS {
            return Err(Error::InvalidSnapshot);
        }
        let mut previous_id = self.retired;
        let mut previous_time = 0;
        for entry in &self.pending {
            let item = &entry.envelope;
            let queued = entry
                .expires
                .checked_sub(TTL_SECONDS)
                .ok_or(Error::InvalidSnapshot)?;
            if queued < previous_time
                || queued > self.now
                || entry.expires <= self.now
                || item.id <= previous_id
                || !valid_size(item)
            {
                return Err(Error::InvalidSnapshot);
            }
            previous_time = queued;
            previous_id = item.id;
        }
        if self.wire_bytes() > MAX_BYTES || previous_id != self.highest {
            return Err(Error::InvalidSnapshot);
        }
        Ok(())
    }

    // Serialize by reference so a fixture can independently predict the
    // exact checkpoint a child should commit, using the same format.
    pub(crate) fn encode_checkpoint(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        self.validate()?;
        let snapshot = Snapshot {
            version: VERSION,
            mailbox: self,
        };
        let bytes =
            Zeroizing::new(serde_json::to_vec(&snapshot).map_err(|_| Error::InvalidSnapshot)?);
        if bytes.len() > MAX_ENCODED {
            return Err(Error::SnapshotTooLarge);
        }
        Ok(bytes)
    }

    pub(crate) fn commit_checkpoint(
        &self,
        store: &mut Store,
        revision: u64,
    ) -> Result<(u64, Zeroizing<Vec<u8>>), Error> {
        let bytes = self.encode_checkpoint()?;
        Ok((store.commit(revision, &bytes)?, bytes))
    }

    pub(crate) fn read_checkpoint(
        store: &Store,
        sender: &Pin,
        recipient: &Pin,
        expected: Option<(u64, &[u8])>,
    ) -> Result<(u64, Self), Error> {
        let (revision, bytes) = store.read()?.ok_or(Error::InvalidSnapshot)?;
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > MAX_ENCODED {
            return Err(Error::SnapshotTooLarge);
        }
        if expected.is_some_and(|(rev, reference)| rev != revision || reference != bytes.as_slice())
        {
            return Err(Error::InvalidSnapshot);
        }
        let Snapshot { version, mailbox }: Snapshot =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
        if version != VERSION || sender != &mailbox.sender || recipient != &mailbox.recipient {
            return Err(Error::InvalidSnapshot);
        }
        mailbox.validate()?;
        Ok((revision, mailbox))
    }
}
