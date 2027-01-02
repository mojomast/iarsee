//! Durable acceptance for one independently pinned route. Provisioning is
//! separate: both entry points require an existing authenticated inbox.
use crate::mls::{Device, Envelope, Pin};
use iarsee_private_store::Store;
use std::path::Path;

// Only the fault-injection fixtures need snapshot fields and write callbacks.
#[cfg(test)]
pub(crate) use state::{
    Decision, Evidence, Inbox, MAX_ENCODED, PendingAcceptance, Receive, Record, VERSION,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Storage,
    Invalid,
    Route,
    Conflict,
    Unknown,
    Full,
    NeedsNewSession,
}

/// Local authority for one exact delivery. Never deserialize this from the wire.
#[must_use]
pub(crate) struct ConfirmedAck {
    sender: Pin,
    recipient: Pin,
    wire: Envelope,
}

impl ConfirmedAck {
    /// Check the authenticated transport's ordered route and observed head at
    /// dispatch. A matching numeric ID alone is insufficient across routes.
    pub(crate) fn into_id(
        self,
        sender: &Pin,
        recipient: &Pin,
        head: &Envelope,
    ) -> Result<u64, Failure> {
        if &self.sender != sender || &self.recipient != recipient {
            return Err(Failure::Route);
        }
        if &self.wire != head {
            return Err(Failure::Conflict);
        }
        Ok(self.wire.id)
    }
}

/// Explicit first provisioning only. The caller owns exclusion for this
/// directory. Never use this to repair an unavailable or interrupted store.
pub(crate) fn provision(
    path: &Path,
    key: &[u8; 32],
    sender: &Pin,
    recipient: &Pin,
) -> Result<(), Failure> {
    if sender == recipient || sender.signing_key() == recipient.signing_key() {
        return Err(Failure::Route);
    }
    if path.try_exists().map_err(|_| Failure::Storage)? {
        return Err(Failure::Conflict);
    }
    let mut store = Store::open(path, *key).map_err(|_| Failure::Storage)?;
    let inbox = state::Inbox {
        version: state::VERSION,
        sender: sender.clone(),
        recipient: recipient.clone(),
        records: Vec::new(),
        receive: state::Receive::Ready,
    };
    inbox.commit(&mut store, 0)?;
    Ok(())
}

/// Only previously promoted records may be displayed.
pub(crate) fn accepted(
    path: &Path,
    key: &[u8; 32],
    sender: &Pin,
    recipient: &Pin,
    id: u64,
) -> Result<zeroize::Zeroizing<Vec<u8>>, Failure> {
    let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
    let (_, mut inbox) = state::Inbox::read(&store, sender, recipient)?;
    let record = inbox
        .records
        .iter_mut()
        .find(|r| r.wire.id == id)
        .ok_or(Failure::Unknown)?;
    Ok(zeroize::Zeroizing::new(std::mem::take(&mut record.body)))
}

/// Explicit local removal, never an archive, queue operation or acknowledgement.
/// Keep the host's exclusive directory lease through review and confirmation.
/// Dropping this value cancels the review without writing anything.
#[must_use]
pub struct RemovalReview<'a> {
    path: &'a Path,
    key: &'a [u8; 32],
    revision: u64,
    reviewed: state::Inbox,
    count: usize,
}

impl<'a> RemovalReview<'a> {
    /// Select a nonempty oldest prefix. The newest full receipt must survive
    /// even if the service appears empty: it guards replay and ACK recovery.
    pub fn prepare(
        path: &'a Path,
        key: &'a [u8; 32],
        sender: &Pin,
        recipient: &Pin,
        count: usize,
    ) -> Result<Self, Failure> {
        let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
        let (revision, reviewed) = state::Inbox::read(&store, sender, recipient)?;
        if !matches!(reviewed.receive, state::Receive::Ready) {
            return Err(Failure::Conflict);
        }
        if count == 0 || count >= reviewed.records.len() {
            return Err(Failure::Invalid);
        }
        Ok(Self {
            path,
            key,
            revision,
            reviewed,
            count,
        })
    }

    /// Show these exact IDs and private bodies only in the trusted host UI.
    pub fn selected(&self) -> impl ExactSizeIterator<Item = (u64, &[u8])> {
        self.reviewed.records[..self.count]
            .iter()
            .map(|r| (r.wire.id, r.body.as_slice()))
    }

    /// Require fresh explicit approval and the currently selected ordered pins.
    /// On storage uncertainty, reopen and review again before taking any action.
    pub fn confirm(self, sender: &Pin, recipient: &Pin) -> Result<(), Failure> {
        self.apply(sender, recipient, state::Inbox::commit)
    }

    pub(crate) fn apply(
        mut self,
        sender: &Pin,
        recipient: &Pin,
        write: impl FnOnce(&state::Inbox, &mut Store, u64) -> Result<u64, Failure>,
    ) -> Result<(), Failure> {
        self.reviewed.validate(sender, recipient)?;
        let open = || Store::open_existing(self.path, *self.key).map_err(|_| Failure::Storage);
        let mut store = open()?;
        let verify = |store: &Store, expected: &state::Inbox, revision| {
            let (actual, inbox) = state::Inbox::read(store, sender, recipient)?;
            if actual != revision
                || !matches!(inbox.receive, state::Receive::Ready)
                || inbox.version != expected.version
                || inbox.records != expected.records
            {
                return Err(Failure::Conflict);
            }
            Ok(())
        };
        verify(&store, &self.reviewed, self.revision)?;
        let next = self.revision.checked_add(1).ok_or(Failure::Storage)?;
        self.reviewed.records.drain(..self.count);
        match write(&self.reviewed, &mut store, self.revision) {
            Ok(_) | Err(Failure::Storage) => {}
            Err(error) => return Err(error),
        }
        drop(store);
        verify(&open()?, &self.reviewed, next)
    }
}

/// Accept the authenticated service's head. Only a durable Opening marker
/// permits the one-time MLS open; independently confirm acceptance before ACK.
pub(crate) fn accept_head(
    path: &Path,
    key: &[u8; 32],
    sender: &Pin,
    recipient: &Pin,
    head: &Envelope,
    device: &Device,
) -> Result<ConfirmedAck, Failure> {
    if !recipient.authorizes(device.caller()) {
        return Err(Failure::Route);
    }
    let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
    state::Inbox::attempt_head(store, sender, Some(head), device, state::Inbox::commit)?
        .confirmed(path, key)
}

/// Reconcile a fresh authenticated peek without MLS access. An absent or newer
/// head may finish promotion, but never authorizes deletion of another message.
pub(crate) fn reconcile(
    path: &Path,
    key: &[u8; 32],
    sender: &Pin,
    recipient: &Pin,
    head: Option<&Envelope>,
) -> Result<Option<ConfirmedAck>, Failure> {
    match state::Inbox::recover(
        path,
        key,
        sender,
        recipient,
        state::Evidence::Restart(head),
        state::Inbox::commit,
    )? {
        state::Decision::RetryAck => Ok(Some(ConfirmedAck {
            sender: sender.clone(),
            recipient: recipient.clone(),
            wire: head.ok_or(Failure::Conflict)?.clone(),
        })),
        state::Decision::Gone => Ok(None),
    }
}

mod state {
    use super::{ConfirmedAck, Device, Envelope, Failure, Path, Pin, Store};
    use crate::queue::{MAX_BYTES, MAX_ITEMS, valid_size};
    use serde::{Deserialize, Serialize};
    use zeroize::{Zeroize, Zeroizing};

    pub(crate) const MAX_ENCODED: usize = MAX_BYTES * 8 + 4096;
    pub(crate) const VERSION: u8 = 3;

    #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Record {
        pub(crate) wire: Envelope,
        pub(crate) body: Vec<u8>,
    }

    impl Drop for Record {
        fn drop(&mut self) {
            self.body.zeroize();
        }
    }

    // A required field: an older snapshot without the guard must not imply Ready.
    #[derive(Clone, Serialize, Deserialize)]
    pub(crate) enum Receive {
        Ready,
        Opening(Envelope),
        // Only a successful Device::open may replace Opening with this result.
        // A pending record consumes one slot but cannot authorize an ACK.
        Pending(Record),
    }

    #[derive(Clone, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Inbox {
        pub(crate) version: u8,
        pub(crate) sender: Pin,
        pub(crate) recipient: Pin,
        pub(crate) records: Vec<Record>,
        pub(crate) receive: Receive,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum Decision {
        RetryAck,
        Gone,
    }

    // Retain independent evidence across an uncertain staging or acceptance write.
    pub(crate) struct PendingAcceptance {
        sender: Pin,
        recipient: Pin,
        pub(crate) expected: Record,
    }

    impl PendingAcceptance {
        pub(crate) fn confirmed(
            &self,
            path: &Path,
            key: &[u8; 32],
        ) -> Result<ConfirmedAck, Failure> {
            match Inbox::recover(
                path,
                key,
                &self.sender,
                &self.recipient,
                Evidence::Opened(&self.expected),
                Inbox::commit,
            )? {
                Decision::RetryAck => Ok(ConfirmedAck {
                    sender: self.sender.clone(),
                    recipient: self.recipient.clone(),
                    wire: self.expected.wire.clone(),
                }),
                Decision::Gone => Err(Failure::Conflict),
            }
        }
    }

    pub(crate) enum Evidence<'a> {
        Opened(&'a Record),
        Restart(Option<&'a Envelope>),
    }

    impl Inbox {
        pub(crate) fn validate(&self, sender: &Pin, recipient: &Pin) -> Result<(), Failure> {
            if &self.sender != sender || &self.recipient != recipient || sender == recipient {
                return Err(Failure::Route);
            }
            // Version 2 had the same guard but no authenticated intermediate state.
            match self.version {
                VERSION => {}
                2 if !matches!(self.receive, Receive::Pending(_)) => {}
                _ => return Err(Failure::Invalid),
            }
            let (opening, pending) = match &self.receive {
                Receive::Ready => (None, None),
                Receive::Opening(wire) => (Some(wire), None),
                Receive::Pending(record) => (None, Some(record)),
            };
            if self.records.len() + usize::from(!matches!(self.receive, Receive::Ready)) > MAX_ITEMS
            {
                return Err(Failure::Full);
            }
            let mut previous = 0;
            let mut bytes = 0;
            let records = self.records.iter().chain(pending);
            if records.clone().any(|r| r.body.len() > r.wire.message.len()) {
                return Err(Failure::Invalid);
            }
            for wire in records.map(|r| &r.wire).chain(opening) {
                if wire.id <= previous || !valid_size(wire) {
                    return Err(Failure::Invalid);
                }
                previous = wire.id;
                bytes += wire.size();
            }
            if bytes > MAX_BYTES {
                return Err(Failure::Full);
            }
            Ok(())
        }

        pub(crate) fn commit(&self, store: &mut Store, revision: u64) -> Result<u64, Failure> {
            self.validate(&self.sender, &self.recipient)?;
            let bytes = Zeroizing::new(serde_json::to_vec(self).map_err(|_| Failure::Invalid)?);
            if bytes.len() > MAX_ENCODED {
                return Err(Failure::Full);
            }
            store.commit(revision, &bytes).map_err(|_| Failure::Storage)
        }

        pub(crate) fn read(
            store: &Store,
            sender: &Pin,
            recipient: &Pin,
        ) -> Result<(u64, Self), Failure> {
            let (revision, bytes) = store
                .read()
                .map_err(|_| Failure::Storage)?
                .ok_or(Failure::Unknown)?;
            let bytes = Zeroizing::new(bytes);
            if bytes.len() > MAX_ENCODED {
                return Err(Failure::Invalid);
            }
            let inbox: Self = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
            inbox.validate(sender, recipient)?;
            Ok((revision, inbox))
        }

        // Neither recovery path has an MLS provider. Never resume Opening, even
        // after expiry. Pending can be promoted once at its authenticated revision.
        pub(crate) fn recover(
            path: &Path,
            key: &[u8; 32],
            sender: &Pin,
            recipient: &Pin,
            evidence: Evidence<'_>,
            write: impl FnOnce(&Self, &mut Store, u64) -> Result<u64, Failure>,
        ) -> Result<Decision, Failure> {
            let open = || Store::open_existing(path, *key).map_err(|_| Failure::Storage);
            let mut store = open()?;
            let (revision, mut inbox) = Self::read(&store, sender, recipient)?;
            let latest = match &inbox.receive {
                Receive::Opening(_) => return Err(Failure::NeedsNewSession),
                Receive::Pending(record) => record,
                Receive::Ready => inbox.records.last().ok_or(Failure::Unknown)?,
            };
            let matches_head = match evidence {
                Evidence::Opened(record) if record != latest => return Err(Failure::Conflict),
                Evidence::Opened(_) => true,
                Evidence::Restart(Some(head)) if head == &latest.wire => true,
                Evidence::Restart(Some(head)) if head.id <= latest.wire.id => {
                    return Err(Failure::Conflict);
                }
                // Expiry or a newer head cannot undo an authenticated delivery.
                Evidence::Restart(_) => false,
            };
            if let Receive::Pending(record) = inbox.receive {
                inbox.receive = Receive::Ready;
                inbox.records.push(record);
                // Even a lost reply can mean success. Close the writer and check
                // the entire accepted history independently before returning.
                match write(&inbox, &mut store, revision) {
                    Ok(_) | Err(Failure::Storage) => {}
                    Err(error) => return Err(error),
                }
                drop(store);
                let (saved_revision, saved) = Self::read(&open()?, sender, recipient)?;
                match saved.receive {
                    Receive::Opening(_) => return Err(Failure::NeedsNewSession),
                    Receive::Pending(_) => return Err(Failure::Storage),
                    Receive::Ready => {}
                }
                if Some(saved_revision) != revision.checked_add(1)
                    || saved.version != inbox.version
                    || saved.records != inbox.records
                {
                    return Err(Failure::Conflict);
                }
            }
            Ok(if matches_head {
                Decision::RetryAck
            } else {
                Decision::Gone
            })
        }

        pub(crate) fn attempt_head(
            mut store: Store,
            sender: &Pin,
            head: Option<&Envelope>,
            device: &Device,
            write: impl FnOnce(&Self, &mut Store, u64) -> Result<u64, Failure>,
        ) -> Result<PendingAcceptance, Failure> {
            let (revision, mut inbox) = Self::read(&store, sender, &device.pin())?;
            if matches!(inbox.receive, Receive::Opening(_)) {
                return Err(Failure::NeedsNewSession);
            }
            let head = head.ok_or(Failure::Unknown)?;
            if matches!(inbox.receive, Receive::Ready)
                && inbox
                    .records
                    .last()
                    .is_none_or(|saved| saved.wire.id < head.id)
            {
                // Only the caller that successfully commits the exact head may
                // touch the one-time MLS state. Validation includes its quota.
                if !valid_size(head) {
                    return Err(Failure::Invalid);
                }
                inbox.version = VERSION;
                inbox.receive = Receive::Opening(head.clone());
                let marked = inbox.commit(&mut store, revision)?;
                let Receive::Opening(wire) = inbox.receive else {
                    return Err(Failure::Invalid);
                };
                let body = device
                    .open(&inbox.sender, &wire)
                    .map_err(|_| Failure::NeedsNewSession)?;
                inbox.receive = Receive::Pending(Record { wire, body });
                // A storage error may arrive on either side of the durable commit.
                // In both cases close the writer and require independent evidence.
                match write(&inbox, &mut store, marked) {
                    Ok(_) | Err(Failure::Storage) => {}
                    Err(error) => return Err(error),
                }
            }
            let expected = match inbox.receive {
                Receive::Pending(record) => record,
                Receive::Ready => inbox.records.pop().ok_or(Failure::Unknown)?,
                Receive::Opening(_) => return Err(Failure::NeedsNewSession),
            };
            if &expected.wire != head {
                return Err(Failure::Conflict);
            }
            Ok(PendingAcceptance {
                sender: inbox.sender,
                recipient: inbox.recipient,
                expected,
            })
        }
    }
}
