//! Optional, independently operated ordering for one explicitly provisioned group.
//! See `ordering.md` for the trust boundary and crash protocol.

use crate::authority::{self, ReviewedAuthority};
use crate::membership::{Action, Head, MAX_MEMBERS, Membership, Pin, Role, Roster, VERSION};
use iarsee_direct::Device;
use iarsee_private_store::Store;
use openmls::prelude::{ContentType, MlsMessageIn, ProtocolMessage, tls_codec::Deserialize as _};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod self_update;
mod service;
mod transport;
pub use service::Operator;
pub use transport::{Client, Listener};

pub const RETENTION: usize = 16;
pub const MAX_COMMIT: usize = 32 * 1024;
type Fingerprint = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    Unavailable,
    WrongOperator,
    WrongDevice,
    WrongGroup,
    Invalid,
    Capacity,
    Conflict,
    Removed,
    Rejoined,
    NotAdmin,
    LastAdmin,
    RetentionGap,
    Rollback,
    StaleRecord,
    Storage,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReopenError {
    Ordering(Error),
    Review(authority::Refusal),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "(Vec<u8>, [u8; 32])", into = "(Vec<u8>, [u8; 32])")]
struct Id(Pin);

impl TryFrom<(Vec<u8>, [u8; 32])> for Id {
    type Error = &'static str;
    fn try_from((name, key): (Vec<u8>, [u8; 32])) -> Result<Self, Self::Error> {
        Pin::new(&name, &key).map(Self).map_err(|_| "invalid pin")
    }
}

impl From<Id> for (Vec<u8>, [u8; 32]) {
    fn from(id: Id) -> Self {
        (id.0.identity().to_vec(), *id.0.signing_key())
    }
}

/// Public projection only. Never serialize an MLS authenticator to the operator.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    group: Vec<u8>,
    revision: u64,
    epoch: u64,
    members: Vec<(Id, Role, u64)>,
}

impl View {
    /// Run on the host. Transfer only this public projection for provisioning.
    pub fn initial(head: &Head, approved: &[(Pin, Role)]) -> Result<Self, Error> {
        if head.version != VERSION || approved.len() > MAX_MEMBERS {
            return Err(Error::Invalid);
        }
        let view = Self {
            group: head.group_id().to_vec(),
            epoch: head.epoch(),
            revision: head.revision(),
            members: approved
                .iter()
                .map(|(p, r)| (Id(p.clone()), *r, head.revision()))
                .collect(),
        };
        view.validate()?;
        Ok(view)
    }
    pub fn group_id(&self) -> &[u8] {
        &self.group
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn approved(&self) -> Vec<(Pin, Role)> {
        self.members
            .iter()
            .map(|(p, r, _)| (p.0.clone(), *r))
            .collect()
    }
    pub fn role(&self, pin: &Pin) -> Option<Role> {
        self.members.iter().find(|m| &m.0.0 == pin).map(|m| m.1)
    }
    pub fn matches_public_head(&self, head: &Head) -> bool {
        head.version == VERSION
            && head.group_id() == self.group
            && head.revision() == self.revision
            && head.epoch() == self.epoch
    }
    fn joined(&self, pin: &Id) -> Result<u64, Error> {
        self.members
            .iter()
            .find(|m| &m.0 == pin)
            .map(|m| m.2)
            .ok_or(Error::Removed)
    }
    fn validate(&self) -> Result<(), Error> {
        if !(1..=255).contains(&self.group.len()) || self.members.len() > MAX_MEMBERS {
            return Err(Error::Capacity);
        }
        for (i, (p, _, since)) in self.members.iter().enumerate() {
            if *since > self.revision
                || self.members[..i]
                    .iter()
                    .any(|(other, _, _)| overlaps(p, other))
            {
                return Err(Error::Invalid);
            }
        }
        if !self.members.iter().any(|m| m.1 == Role::Admin) {
            return Err(Error::LastAdmin);
        }
        Ok(())
    }

    /// Replay public policy only. The host must independently process the MLS change.
    pub fn successor(&self, step: &Transition) -> Result<Self, Error> {
        let change = &step.change;
        if self.group != step.group {
            return Err(Error::WrongGroup);
        }
        if self.epoch != step.base_epoch
            || step.revision != self.revision.checked_add(1).ok_or(Error::Capacity)?
        {
            return Err(Error::Conflict);
        }
        let role = self.role(step.actor()).ok_or(Error::Removed)?;
        if change.action != Action::SelfUpdated && role != Role::Admin {
            return Err(Error::NotAdmin);
        }
        change.check_wire(self)?;
        let mut next = self.clone();
        next.revision = step.revision;
        if !change.commit.is_empty() {
            next.epoch = self.epoch.checked_add(1).ok_or(Error::Capacity)?;
        }
        let target = &change.subject;
        match change.action {
            Action::SelfUpdated => {
                if target != &step.actor {
                    return Err(Error::WrongDevice);
                }
                // Membership::advance_epoch reserves the terminal counters.
                if next.epoch == u64::MAX || next.revision == u64::MAX {
                    return Err(Error::Capacity);
                }
                // Preserve every pin, role and admission position.
            }
            Action::Admitted => next
                .members
                .push((target.clone(), Role::Member, step.revision)),
            Action::Removed => {
                if target == &step.actor {
                    return Err(Error::Invalid);
                }
                self.joined(target)?;
                next.members.retain(|m| &m.0 != target);
            }
            Action::RoleChanged(role) => {
                let entry = next
                    .members
                    .iter_mut()
                    .find(|m| &m.0 == target)
                    .ok_or(Error::Removed)?;
                if entry.1 == role {
                    return Err(Error::Invalid);
                }
                entry.1 = role;
            }
            // A second authenticated proposer would be required for a Leave.
            Action::Left | Action::SelfUpdated => return Err(Error::Invalid),
        }
        next.validate()?;
        Ok(next)
    }
}

fn overlaps(a: &Id, b: &Id) -> bool {
    a.0.identity() == b.0.identity() || a.0.signing_key() == b.0.signing_key()
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    subject: Id,
    action: Action,
    commit: Vec<u8>,
}

impl Proposal {
    pub fn role(subject: Pin, role: Role) -> Self {
        Self {
            subject: Id(subject),
            action: Action::RoleChanged(role),
            commit: vec![],
        }
    }
    /// A proposal-free encrypted Commit from the pinned actor itself.
    pub fn self_update(actor: Pin, commit: Vec<u8>) -> Result<Self, Error> {
        Self::membership(actor, Action::SelfUpdated, commit)
    }
    /// Only an encrypted, standalone OpenMLS Add, Remove or self-update Commit.
    pub fn membership(subject: Pin, action: Action, commit: Vec<u8>) -> Result<Self, Error> {
        if !matches!(
            action,
            Action::Admitted | Action::Removed | Action::SelfUpdated
        ) || commit.is_empty()
        {
            return Err(Error::Invalid);
        }
        if commit.len() > MAX_COMMIT {
            return Err(Error::Capacity);
        }
        Ok(Self {
            subject: Id(subject),
            action,
            commit,
        })
    }
    fn message(&self) -> Result<ProtocolMessage, Error> {
        MlsMessageIn::tls_deserialize_exact(&self.commit)
            .map_err(|_| Error::Invalid)?
            .try_into_protocol_message()
            .map_err(|_| Error::Invalid)
    }
    fn check_wire(&self, base: &View) -> Result<(), Error> {
        if matches!(self.action, Action::RoleChanged(_)) && self.commit.is_empty() {
            return Ok(());
        }
        if !matches!(
            self.action,
            Action::Removed | Action::Admitted | Action::SelfUpdated
        ) || self.commit.len() > MAX_COMMIT
        {
            return Err(Error::Invalid);
        }
        let msg = self.message()?;
        if !matches!(msg, ProtocolMessage::PrivateMessage(_))
            || msg.content_type() != ContentType::Commit
            || msg.group_id().as_slice() != base.group_id()
            || msg.epoch().as_u64() != base.epoch
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    group: Vec<u8>,
    base_epoch: u64,
    actor: Id,
    revision: u64,
    change: Proposal,
}

impl Transition {
    pub fn group_id(&self) -> &[u8] {
        &self.group
    }
    pub fn base_epoch(&self) -> u64 {
        self.base_epoch
    }
    pub fn actor(&self) -> &Pin {
        &self.actor.0
    }
    pub fn subject(&self) -> &Pin {
        &self.change.subject.0
    }
    pub fn action(&self) -> Action {
        self.change.action
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn commit(&self) -> &[u8] {
        &self.change.commit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Observed,
    Applied,
    Replayed,
}

/// Point-in-time result. Not an authority for subsequent operations.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub current: View,
    pub suffix: Vec<Transition>,
    pub outcome: Outcome,
    pub generation: u64,
    /// Last registered local store revision and the policy revision it covered.
    pub checkpoint: Option<(u64, u64)>,
}
