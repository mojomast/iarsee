//! Returning member of an ordered group. One dedicated vault and one
//! independently protected [`Anchor`] per paired device/group. The host
//! serializes access through dispatch, including across processes, and
//! protects the witness against rollback. Do not reconstruct it from disk.
//!
//! Provision a settled, independently verified MLS group and signer inside
//! `Vault`, leaving its application slot empty. Store `Anchor::initial` once
//! from the reviewed full assignment, authenticator and pairing. Start with
//! `Command::Sync`. For each operation:
//!
//! 1. `Recovery::open_existing` uses the witness revision. `stage` asks the
//!    pinned operator for a fresh suffix, records its generation, checks the
//!    prior registration, then commits and reopens one local transaction.
//! 2. The witness records that candidate as awaiting registration. Give
//!    `Pending::register` a second fresh invitation. Only its successful
//!    return can release application output. Each request uses a new TLS
//!    connection. Even reads and retries advance the vault revision.
//! 3. On interruption discard the handle. A subsequent `stage` requires
//!    live confirmation of the exact registered counters and local evidence
//!    before using a candidate. An accepted registration with lost reply
//!    can thus recover via Retry/Inbox. Any missing write, stale witness,
//!    unresolved CAS or changed lineage requires independent reconciliation
//!    or retirement. Never auto-register the newest file.
//!
//! The operator sees counters and public policy, never the local seal or
//! application data. The seal covers the application checkpoint including a
//! fresh per-transaction nonce co-committed with the ratchets. It assumes
//! exclusive use of this writer and an uncompromised vault key. No atomic
//! cross-system commit, lease, joint rollback protection, proof of operator
//! independence, or exactly-once external delivery is provided. Maintain
//! independent operator floors on both sides as described in ordering.md.
//!
//! Supports reviewed role changes, standalone peer Add/Remove commits and
//! proposal-free peer self-updates. Locally authored MLS commits require
//! a separate sender installation path.
//! Other transitions stop catch-up. Commands never release pending data
//! from a previous policy revision; explicitly clear those slots by ID.
//! Application messages use public MLS AAD `MLSAPP01` followed by policy
//! revision and message ID (big-endian u64 each). The body is private.

use crate::{
    durable::{self, Vault},
    membership::{Head, Pin},
    ordering::{self, Client, Observation, Outcome, Transition, View},
};
use iarsee_direct::Device;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

mod apply;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Local(durable::Error),
    Ordering(ordering::Error),
    Witness,
    Unconfirmed,
    SyncRequired,
    /// A local or remote commit may already be durable. Discard the handle.
    Uncertain,
}

/// Confidential, authenticated host record. Persist the whole object with
/// CAS. A serialized anchor contains the local MLS epoch authenticator.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    version: u8,
    device: [u8; 32],
    operator: [u8; 32],
    identity: Vec<u8>,
    signing: [u8; 32],
    generation: u64,
    revision: u64,
    view: View,
    authenticator: [u8; 32],
    seal: Option<[u8; 32]>,
    awaiting: bool,
}

impl Drop for Anchor {
    fn drop(&mut self) {
        self.authenticator.zeroize();
        self.seal.zeroize();
    }
}

impl Anchor {
    /// For first installation only. `view` must be the initial approved
    /// assignment at policy revision zero. Pair all inputs independently.
    pub fn initial(
        device: &Device,
        operator: [u8; 32],
        local: &Pin,
        view: View,
        authenticator: [u8; 32],
        generation: u64,
        revision: u64,
    ) -> Result<Self, Error> {
        if view.revision() != 0 || view.role(local).is_none() || revision == 0 {
            return Err(Error::Witness);
        }
        let anchor = Self {
            version: 1,
            device: device.fingerprint(),
            operator,
            identity: local.identity().to_vec(),
            signing: *local.signing_key(),
            generation,
            revision,
            view,
            authenticator,
            seal: None,
            awaiting: false,
        };
        anchor.client(device)?;
        Ok(anchor)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn awaiting_registration(&self) -> bool {
        self.awaiting
    }

    fn local(&self) -> Result<Pin, Error> {
        Pin::new(&self.identity, &self.signing).map_err(|_| Error::Witness)
    }

    fn client(&self, device: &Device) -> Result<Client, Error> {
        if self.version != 1
            || self.device != device.fingerprint()
            || self.revision == 0
            || self.view.role(&self.local()?).is_none()
            || (self.seal.is_none() && (self.view.revision() != 0 || self.awaiting))
        {
            return Err(Error::Witness);
        }
        Client::new(
            device.clone(),
            self.operator,
            self.view.group_id(),
            self.local()?,
            self.generation,
        )
        .map_err(Error::Ordering)
    }
}

/// Implement on a separately trusted, durable, per-installation lineage.
/// Return failure on missing evidence, concurrent change, or uncertain write.
/// `replace` must compare the *entire* old record, including the seal.
pub trait Witness {
    fn load(&self) -> Result<Anchor, Error>;
    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error>;
}

fn persist(witness: &mut dyn Witness, old: &Anchor, new: &Anchor) -> Result<(), Error> {
    witness.replace(old, new).map_err(|_| Error::Uncertain)?;
    if witness.load().as_ref() != Ok(new) {
        return Err(Error::Uncertain);
    }
    Ok(())
}

/// Host approval for the exact original head and transition. Admission
/// requires independently verified inviter approval AND recipient consent,
/// including the original expiry. Never manufacture approval from the suffix.
pub enum Approval {
    Reject,
    Accept,
    Admit { expires_at: u64 },
}

/// One pending message per direction. Sender IDs are strictly increasing
/// positive numbers. Receivers reject older IDs, including out-of-order
/// delivery. Use a serialized reliable application channel.
#[derive(Clone, Copy)]
pub enum Command<'a> {
    Sync,
    Send { id: u64, body: &'a [u8] },
    Retry(u64),
    ClearSent(u64),
    Receive(&'a [u8]),
    Inbox,
    ClearInbox { sender: &'a Pin, id: u64 },
}

pub enum Output {
    Installed,
    Outgoing {
        id: u64,
        wire: Zeroizing<Vec<u8>>,
    },
    Incoming {
        sender: Pin,
        id: u64,
        body: Zeroizing<Vec<u8>>,
    },
}

/// A single attempt. Reopen for the next operation.
pub struct Recovery<'a> {
    witness: &'a mut dyn Witness,
    anchor: Anchor,
    client: Client,
    vault: Vault,
    location: Location,
}

struct Location {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl Location {
    fn verify(&self, revision: u64) -> Result<(), Error> {
        Vault::open_existing(&self.path, *self.key, revision)
            .map(|_| ())
            .map_err(|_| Error::Uncertain)
    }
}

impl<'a> Recovery<'a> {
    pub fn open_existing(
        path: &Path,
        key: [u8; 32],
        device: &Device,
        witness: &'a mut dyn Witness,
    ) -> Result<Self, Error> {
        let anchor = witness.load()?;
        let client = anchor.client(device)?;
        let vault = Vault::open_existing(path, key, anchor.revision).map_err(Error::Local)?;
        let location = Location {
            path: std::path::absolute(path)
                .map_err(|_| Error::Local(durable::Error::Unavailable))?,
            key: Zeroizing::new(key),
        };
        Ok(Self {
            witness,
            anchor,
            client,
            vault,
            location,
        })
    }

    /// Use Sync for any change of policy head. `now` is trusted monotonic
    /// policy time in seconds. Review runs inside the transaction and must
    /// be side-effect free. No public API accepts cached observations.
    pub async fn stage(
        mut self,
        invitation: &str,
        command: Command<'_>,
        now: u64,
        mut review: impl FnMut(&Head, &Transition) -> Approval,
    ) -> Result<Pending<'a>, Error> {
        let live = self
            .client
            .since(invitation, &self.anchor.view)
            .await
            .map_err(Error::Ordering)?;
        self.observe(&live)?;
        if (!live.suffix.is_empty() || self.anchor.seal.is_none())
            && !matches!(command, Command::Sync)
        {
            return Err(Error::SyncRequired);
        }
        let mut next = self.anchor.clone();
        let output = self
            .vault
            .transact(|p, app| apply::run(p, app, &mut next, &live, command, now, &mut review))
            .map_err(Error::Local)?;
        next.revision = self.vault.revision();
        next.awaiting = true;
        persist(self.witness, &self.anchor, &next)?;
        Ok(Pending {
            witness: self.witness,
            client: self.client,
            candidate: next,
            output,
            location: self.location,
        })
    }

    fn observe(&mut self, live: &Observation) -> Result<(), Error> {
        let mut observed = self.anchor.clone();
        observed.generation = live.generation;
        let expected = self
            .anchor
            .seal
            .map(|_| (self.anchor.revision, self.anchor.view.revision()));
        let confirmed = live.checkpoint == expected;
        if observed != self.anchor {
            persist(self.witness, &self.anchor, &observed)?;
            self.anchor = observed;
        }
        if !confirmed {
            return Err(Error::Unconfirmed);
        }
        Ok(())
    }
}

/// Dropping this value withholds the result. No accessors expose the wire
/// or plaintext, and it cannot be cloned or serialized.
#[must_use]
pub struct Pending<'a> {
    witness: &'a mut dyn Witness,
    client: Client,
    candidate: Anchor,
    output: Output,
    location: Location,
}

impl Pending<'_> {
    pub async fn register(mut self, invitation: &str) -> Result<Output, Error> {
        if self.witness.load().as_ref() != Ok(&self.candidate) {
            return Err(Error::Uncertain);
        }
        self.location.verify(self.candidate.revision)?;
        let confirmed = self
            .client
            .register(invitation, &self.candidate.view, self.candidate.revision)
            .await
            .map_err(|_| Error::Uncertain)?;
        // A fresh transaction must be the first to register its revision.
        if confirmed.outcome != Outcome::Applied
            || confirmed.generation <= self.candidate.generation
            || confirmed.current != self.candidate.view
            || confirmed.checkpoint
                != Some((self.candidate.revision, self.candidate.view.revision()))
        {
            return Err(Error::Uncertain);
        }
        let mut ready = self.candidate.clone();
        ready.awaiting = false;
        ready.generation = confirmed.generation;
        persist(self.witness, &self.candidate, &ready)?;
        self.location.verify(ready.revision)?;
        Ok(self.output)
    }
}
