//! One-shot desktop bootstrap for two or three independently paired devices.
//!
//! * Start a [`Creator`] with a fresh dedicated vault key and path. Pair its
//!   random group ID and public pin with each [`Recipient`]. Authenticate each
//!   returned public pin and KeyPackage against the correct direct device.
//! * Independently approve the complete ordered [`Assignments`] on each host.
//!   The creator prepares one Add commit. Give the operator only the staged
//!   public `view()` and `assignments().directory()` for `Operator::provision`.
//! * `Staged::authorize` requires separate operator approval and a fresh pinned
//!   `Client::current` exchange. Only then distribute the same encrypted
//!   `Pending::welcome()` to all recipients over authenticated private links.
//!   Each recipient prepares and authorizes locally. Exchange authenticated
//!   acknowledgements of the exact assignment, view and Welcome.
//! * `Pending::install` checks every peer acknowledgement and a second live
//!   operator invitation, reloads the MLS state and initializes the external
//!   witness. Run Recovery's initial Sync and registration before use.
//!
//! Hold an exclusive host lease throughout. Use a dedicated random key from
//! protected custody per vault. Never reuse a path, KeyPackage or group ID.
//! A dropped stage, cancellation or error stops setup. Quarantine any partial
//! files, registrations and custody reservations; reconcile independently or
//! retire the group. There is no resume from a guessed revision, distributed
//! atomic installation, or way to revoke an already delivered Welcome here.
//! The host authenticates people, device bindings and consent, protects the
//! witness and operator floors, and must refuse stale or equivocal evidence.

use crate::{
    durable::{self, Vault},
    membership::{Head, Pin, Role},
    ordering::{self, Client, Observation, Outcome, View},
    recovery::{Anchor, Witness},
};
use iarsee_direct::Device;
use std::path::Path;
use zeroize::Zeroizing;

mod mls;
#[cfg(test)]
mod tests;

pub type Fingerprint = [u8; 32];
pub type Group = [u8; 32];
pub const MAX_PACKAGE_BYTES: usize = 16 * 1024;
pub const MAX_WELCOME_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidAssignment,
    WrongDevice,
    InvalidPackage,
    InvalidWelcome,
    Unapproved,
    Operator(ordering::Error),
    Vault(durable::Error),
    /// No output is usable until the host reconciles independently.
    Uncertain,
}

impl From<durable::Error> for Error {
    fn from(value: durable::Error) -> Self {
        match value {
            durable::Error::Uncertain => Self::Uncertain,
            other => Self::Vault(other),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Member {
    pub pin: Pin,
    pub device: Fingerprint,
    pub role: Role,
}

/// Creator first, then recipients in KeyPackage order. The creator must
/// be an approved admin. Construction checks structure; only the host can
/// authenticate an assignment.
#[derive(Clone, PartialEq, Eq)]
pub struct Assignments {
    group: Group,
    operator: Fingerprint,
    members: Vec<Member>,
}

impl Assignments {
    pub fn new(group: Group, operator: Fingerprint, members: &[Member]) -> Result<Self, Error> {
        if !(2..=3).contains(&members.len())
            || members[0].role != Role::Admin
            || group == [0; 32]
            || operator == [0; 32]
        {
            return Err(Error::InvalidAssignment);
        }
        for (i, member) in members.iter().enumerate() {
            if member.device == operator
                || member.device == [0; 32]
                || member.pin.signing_key() == &[0; 32]
                || members[..i].iter().any(|other| {
                    other.device == member.device
                        || other.pin.identity() == member.pin.identity()
                        || other.pin.signing_key() == member.pin.signing_key()
                })
            {
                return Err(Error::InvalidAssignment);
            }
        }
        Ok(Self {
            group,
            operator,
            members: members.to_vec(),
        })
    }

    pub fn group(&self) -> Group {
        self.group
    }
    pub fn operator(&self) -> Fingerprint {
        self.operator
    }
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    pub fn directory(&self) -> Vec<(Pin, Fingerprint)> {
        self.members
            .iter()
            .map(|m| (m.pin.clone(), m.device))
            .collect()
    }

    fn roles(&self) -> Vec<(Pin, Role)> {
        self.members
            .iter()
            .map(|m| (m.pin.clone(), m.role))
            .collect()
    }
}

/// Independently verified operator provisioning decision including the
/// full direct-device directory. A public View alone omits that directory.
pub struct OperatorApproval {
    pub assignments: Assignments,
    pub view: View,
    pub minimum_generation: u64,
}

/// Retrieved from a verified peer's explicit acceptance over an authenticated
/// private channel. A delivery receipt or a copy of our own offer is insufficient.
pub struct Acceptance {
    pub from: Fingerprint,
    pub assignments: Assignments,
    pub view: View,
    pub welcome: Zeroizing<Vec<u8>>,
}

/// Trusted host integration. Return only fresh, independently authenticated
/// records, never values copied from untrusted wire data or the local vault.
/// Check every identity, key, role, device, consent and expiry. Bind the
/// operator to a separately verified administrative boundary. Return `None`
/// on ambiguity or revocation. Serialize reviews through installation.
pub trait Review {
    fn assignments(&mut self, group: Group, local: &Pin) -> Option<Assignments>;
    fn operator_approval(&mut self, group: Group, local: &Pin) -> Option<OperatorApproval>;
    fn acceptance(&mut self, group: Group, peer: Fingerprint) -> Option<Acceptance>;
    /// Durably advance the independent floor even if subsequent checks fail.
    /// The next `operator_approval` must reflect the preserved generation.
    fn preserve_floor(
        &mut self,
        group: Group,
        operator: Fingerprint,
        generation: u64,
    ) -> Result<(), Error>;
}

/// Exclusive, create-only installation in separately protected custody.
/// Bind the exact confidential anchor to this local pin, direct device,
/// group, vault lineage and operator. Never overwrite an existing record.
/// On ambiguity the host must block use, including after process restart.
pub trait Custody: Witness {
    /// Atomically claim an unused installation slot before the final vault
    /// write. While reserved, Witness::load must fail, even on restart.
    fn reserve(
        &mut self,
        assignments: &Assignments,
        local: &Pin,
        marked_revision: u64,
    ) -> Result<(), Error>;
    /// Atomically replace only this reservation with the verified successor.
    fn initialize(
        &mut self,
        assignments: &Assignments,
        local: &Pin,
        anchor: &Anchor,
    ) -> Result<(), Error>;
}

/// `from` is the independently authenticated direct sender of these bytes.
pub struct Package<'a> {
    pub from: Fingerprint,
    pub bytes: &'a [u8],
}

struct Local {
    vault: Vault,
    marker: Zeroizing<[u8; 32]>,
    device: Fingerprint,
    pin: Pin,
    group: Group,
}

impl Local {
    fn reviewed(&self, host: &mut dyn Review, creator: bool) -> Result<Assignments, Error> {
        let approved = host
            .assignments(self.group, &self.pin)
            .ok_or(Error::Unapproved)?;
        if approved.group != self.group
            || !approved
                .members
                .iter()
                .enumerate()
                .any(|(i, m)| (i == 0) == creator && m.device == self.device && m.pin == self.pin)
        {
            return Err(Error::WrongDevice);
        }
        Ok(approved)
    }
}

#[must_use]
pub struct Creator(Local);

impl Creator {
    pub fn begin(
        path: &Path,
        key: [u8; 32],
        device: &Device,
        identity: &[u8],
    ) -> Result<Self, Error> {
        let (local, _) = mls::begin(path, key, device, identity, None)?;
        Ok(Self(local))
    }

    pub fn group(&self) -> Group {
        self.0.group
    }
    pub fn pin(&self) -> &Pin {
        &self.0.pin
    }

    pub fn prepare(self, host: &mut dyn Review, packages: &[Package<'_>]) -> Result<Staged, Error> {
        let assignments = self.0.reviewed(host, true)?;
        mls::create(self.0, assignments, packages)
    }
}

#[must_use]
pub struct Recipient {
    local: Local,
    package: Vec<u8>,
}

impl Recipient {
    /// `group` must come from the paired creator through the host's
    /// authenticated setup channel. The KeyPackage itself is group agnostic.
    pub fn begin(
        path: &Path,
        key: [u8; 32],
        device: &Device,
        identity: &[u8],
        group: Group,
    ) -> Result<Self, Error> {
        let (local, package) = mls::begin(path, key, device, identity, Some(group))?;
        Ok(Self { local, package })
    }

    pub fn pin(&self) -> &Pin {
        &self.local.pin
    }
    pub fn key_package(&self) -> &[u8] {
        &self.package
    }

    /// Supply the actual authenticated sender, never a claimed sender field.
    pub fn prepare(
        self,
        host: &mut dyn Review,
        from: Fingerprint,
        welcome: &[u8],
    ) -> Result<Staged, Error> {
        let assignments = self.local.reviewed(host, false)?;
        if from != assignments.members[0].device {
            return Err(Error::WrongDevice);
        }
        mls::join(self.local, assignments, welcome)
    }
}

/// Committed MLS state with a nonempty provisioning marker. Recovery cannot
/// bootstrap this application slot. No key, Welcome or anchor accessor.
#[must_use]
pub struct Staged {
    local: Local,
    assignments: Assignments,
    view: View,
    head: Head,
    welcome: Zeroizing<Vec<u8>>,
}

impl Staged {
    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn assignments(&self) -> &Assignments {
        &self.assignments
    }
    pub fn pin(&self) -> &Pin {
        &self.local.pin
    }

    fn approval(
        &self,
        device: &Device,
        host: &mut dyn Review,
        previous: u64,
    ) -> Result<u64, Error> {
        if self.local.device != device.fingerprint() {
            return Err(Error::WrongDevice);
        }
        let group = self.local.group;
        let pin = &self.local.pin;
        let approved = host
            .operator_approval(group, pin)
            .ok_or(Error::Unapproved)?;
        if host.assignments(group, pin).as_ref() != Some(&self.assignments)
            || approved.assignments != self.assignments
            || approved.view != self.view
            || approved.minimum_generation < previous
            || approved.minimum_generation == 0
        {
            return Err(Error::Unapproved);
        }
        Ok(approved.minimum_generation)
    }

    async fn current(
        &self,
        device: &Device,
        host: &mut dyn Review,
        previous: u64,
        invitation: &str,
    ) -> Result<u64, Error> {
        let floor = self.approval(device, host, previous)?;
        let mut client = Client::new(
            device.clone(),
            self.assignments.operator,
            &self.local.group,
            self.local.pin.clone(),
            floor,
        )
        .map_err(Error::Operator)?;
        let live = client.current(invitation).await.map_err(Error::Operator)?;
        self.check_observation(device, host, floor, live)
    }

    fn check_observation(
        &self,
        device: &Device,
        host: &mut dyn Review,
        floor: u64,
        live: Observation,
    ) -> Result<u64, Error> {
        if live.generation < floor {
            return Err(Error::Unapproved);
        }
        host.preserve_floor(self.local.group, self.assignments.operator, live.generation)
            .map_err(|_| Error::Uncertain)?;
        if live.current != self.view
            || live.checkpoint.is_some()
            || live.outcome != Outcome::Observed
            || !live.suffix.is_empty()
            || self.approval(device, host, live.generation)? != live.generation
        {
            return Err(Error::Unapproved);
        }
        Ok(live.generation)
    }

    pub async fn authorize(
        self,
        device: &Device,
        host: &mut dyn Review,
        invitation: &str,
    ) -> Result<Pending, Error> {
        let generation = self.current(device, host, 0, invitation).await?;
        self.authorized(generation)
    }

    fn authorized(mut self, generation: u64) -> Result<Pending, Error> {
        mls::reload(&mut self, false)?;
        Ok(Pending {
            staged: self,
            generation,
        })
    }
}

/// Exchange authenticated peer acceptances before installation. Keep the
/// encrypted Welcome private to the paired members; it contains metadata.
#[must_use]
pub struct Pending {
    staged: Staged,
    generation: u64,
}

impl Pending {
    pub fn welcome(&self) -> &[u8] {
        &self.staged.welcome
    }
    pub fn view(&self) -> &View {
        &self.staged.view
    }
    pub fn assignments(&self) -> &Assignments {
        &self.staged.assignments
    }
    pub fn pin(&self) -> &Pin {
        &self.staged.local.pin
    }

    /// Return only after the initial confidential anchor is installed and
    /// read back exactly. The caller retains the path, vault key and device.
    pub async fn install(
        self,
        device: &Device,
        host: &mut dyn Review,
        invitation: &str,
        custody: &mut dyn Custody,
    ) -> Result<Anchor, Error> {
        let generation = self
            .staged
            .current(device, host, self.generation, invitation)
            .await?;
        self.finish(device, host, generation, custody)
    }

    fn finish(
        mut self,
        device: &Device,
        host: &mut dyn Review,
        generation: u64,
        custody: &mut dyn Custody,
    ) -> Result<Anchor, Error> {
        let stage = &mut self.staged;
        for member in &stage.assignments.members {
            if member.device == stage.local.device {
                continue;
            }
            let ack = host
                .acceptance(stage.local.group, member.device)
                .ok_or(Error::Unapproved)?;
            if ack.from != member.device
                || ack.assignments != stage.assignments
                || ack.view != stage.view
                || ack.welcome != stage.welcome
            {
                return Err(Error::Unapproved);
            }
        }
        if stage.approval(device, host, self.generation)? != generation {
            return Err(Error::Unapproved);
        }
        custody
            .reserve(
                &stage.assignments,
                &stage.local.pin,
                stage.local.vault.revision(),
            )
            .map_err(|_| Error::Uncertain)?;
        // Do not release the reservation on a stale or ambiguous final write.
        let auth = mls::reload(stage, true).map_err(|_| Error::Uncertain)?;
        let anchor = Anchor::initial(
            device,
            stage.assignments.operator,
            &stage.local.pin,
            stage.view.clone(),
            *auth,
            generation,
            stage.local.vault.revision(),
        )
        .map_err(|_| Error::Uncertain)?;
        custody
            .initialize(&stage.assignments, &stage.local.pin, &anchor)
            .map_err(|_| Error::Uncertain)?;
        if custody.load().as_ref() != Ok(&anchor) {
            return Err(Error::Uncertain);
        }
        Ok(anchor)
    }
}
