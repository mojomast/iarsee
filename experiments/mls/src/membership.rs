//! Membership decisions for one trusted ordering authority.
//!
//! The caller supplies independent device bindings, authenticated actors,
//! explicit local decisions, a monotonic clock in seconds and OpenMLS state.
//! Never derive those decisions or trusted pins from a received message.
//! `Pin` is a comparison value; constructing one proves nothing. This module
//! has no wire format, identity service, consensus or freshness mechanism.
//! The local checkpoint requires authenticated, confidential host storage.
//!
//! For membership changes, check the entire authenticated Commit (including proposal
//! origins and any update path) and call [`Membership::authorize`]. Serialize
//! selection, merge and [`Membership::accept`]; release a Welcome only after
//! success. For an independently selected self-update use [`Membership::advance_epoch`].
//! If MLS advanced and acceptance failed, stop using that session.
//! Role changes and invitations are local decisions. MLS does not distribute
//! them or authenticate the policy revision; that is the caller's responsibility.

use std::{collections::VecDeque, sync::Arc};

mod checkpoint;
pub use checkpoint::MAX_CHECKPOINT_BYTES;

pub const VERSION: u16 = 1;
pub const MAX_MEMBERS: usize = 64;
pub const MAX_INVITATIONS: usize = 16;
pub const MAX_LIFETIME_SECONDS: u64 = 120;
pub const HISTORY_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedVersion,
    InvalidPin,
    DuplicateDevice,
    WrongGroup,
    WrongRoster,
    StaleHead,
    WrongEpoch,
    NotMember,
    NotAdmin,
    LastAdmin,
    InvalidChange,
    InvalidLifetime,
    ClockRegressed,
    Expired,
    InactiveInvitation,
    InactiveDecision,
    InvalidCheckpoint,
    WrongDevice,
    ApprovalRequired,
    AlreadyApproved,
    Capacity,
}

/// One BasicCredential identity and Ed25519 signing key (MLS suite 1).
#[derive(Clone, PartialEq, Eq)]
pub struct Pin {
    identity: Vec<u8>,
    key: [u8; 32],
}

impl Pin {
    pub fn new(identity: &[u8], key: &[u8]) -> Result<Self, Error> {
        if !(1..=255).contains(&identity.len()) {
            return Err(Error::InvalidPin);
        }
        Ok(Self {
            identity: identity.to_vec(),
            key: key.try_into().map_err(|_| Error::InvalidPin)?,
        })
    }

    pub fn identity(&self) -> &[u8] {
        &self.identity
    }

    pub fn signing_key(&self) -> &[u8; 32] {
        &self.key
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.identity == other.identity || self.key == other.key
    }
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Epoch {
    group: Vec<u8>,
    number: u64,
    authenticator: [u8; 32],
}

/// An observation from a live, active OpenMLS group. Order is immaterial.
pub struct Roster {
    epoch: Epoch,
    pins: Vec<Pin>,
}

impl Roster {
    pub fn new(
        group: &[u8],
        number: u64,
        authenticator: &[u8],
        members: impl IntoIterator<Item = Pin>,
    ) -> Result<Self, Error> {
        if !(1..=255).contains(&group.len()) {
            return Err(Error::WrongGroup);
        }
        let mut pins = Vec::new();
        for pin in members {
            if pins.len() >= MAX_MEMBERS {
                return Err(Error::Capacity);
            }
            if pins.iter().any(|p| pin.overlaps(p)) {
                return Err(Error::DuplicateDevice);
            }
            pins.push(pin);
        }
        Ok(Self {
            epoch: Epoch {
                group: group.to_vec(),
                number,
                authenticator: authenticator.try_into().map_err(|_| Error::WrongEpoch)?,
            },
            pins,
        })
    }

    fn matches(&self, members: &[(Pin, Role)]) -> bool {
        // Walk the unique observed pins so duplicate approvals cannot cover
        // a missing device, even when both lists have the same length.
        self.pins.len() == members.len()
            && self
                .pins
                .iter()
                .all(|p| members.iter().any(|(a, _)| a == p))
    }
}

/// Compare against the head the operator reviewed, including role changes
/// within an MLS epoch. The authenticator stays local.
#[derive(Clone, PartialEq, Eq)]
pub struct Head {
    pub version: u16,
    epoch: Epoch,
    revision: u64,
}

impl Head {
    pub fn group_id(&self) -> &[u8] {
        &self.epoch.group
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.number
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Member,
    Admin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Admitted,
    Removed,
    Left,
    RoleChanged(Role),
    /// The actor updated its own MLS leaf without changing any pin or role.
    SelfUpdated,
}

/// Recent successful transitions only. Eviction never restores authority.
pub struct Event {
    pub epoch: u64,
    pub revision: u64,
    pub actor: Pin,
    pub subject: Pin,
    pub action: Action,
    /// Role immediately before this transition; absent only on admission.
    pub previous_role: Option<Role>,
}

/// Local review handle. Identical terms on a later offer do not revive it.
#[derive(Clone)]
pub struct Invitation(Arc<Terms>);

struct Terms {
    base: Head,
    inviter: Pin,
    candidate: Pin,
    expires_at: u64,
}

impl Invitation {
    pub fn candidate(&self) -> &Pin {
        &self.0.candidate
    }

    pub fn inviter(&self) -> &Pin {
        &self.0.inviter
    }

    pub fn expires_at(&self) -> u64 {
        self.0.expires_at
    }

    pub fn base(&self) -> &Head {
        &self.0.base
    }
}

struct Offer {
    invitation: Invitation,
    approved: bool,
}

/// Exactly one membership proposal. For a voluntary departure the caller
/// obtains `proposer` from the authenticated Remove proposal, independently
/// of the removed leaf and the surviving member committing the proposal.
#[derive(Clone, Copy)]
pub enum Change<'a> {
    Admit {
        invitation: &'a Invitation,
        added: &'a Pin,
    },
    Remove {
        removed: &'a Pin,
    },
    Leave {
        proposer: &'a Pin,
        removed: &'a Pin,
    },
}

#[derive(Clone, Copy)]
pub struct Commit<'a> {
    /// The decision's original policy head. Never refresh it on delivery.
    pub base: &'a Head,
    pub committer: &'a Pin,
    pub change: Change<'a>,
    /// From the authenticated OpenMLS staged Commit, kept local.
    pub next_authenticator: [u8; 32],
}

/// Authorization is provisional until the selected MLS epoch is checked.
pub struct Pending<'a>(Commit<'a>, Arc<()>);

pub struct Membership {
    // A pending decision belongs to this live instance, even for removals
    // and departures which have no invitation handle to recheck.
    session: Arc<()>,
    head: Head,
    members: Vec<(Pin, Role)>,
    offers: Vec<Offer>,
    clock: u64,
    history: VecDeque<Event>,
}

impl Membership {
    /// Bootstrap from an independently approved *complete* role assignment.
    pub fn new(version: u16, roster: Roster, approved: &[(Pin, Role)]) -> Result<Self, Error> {
        if version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if !roster.matches(approved) {
            return Err(Error::WrongRoster);
        }
        if !approved.iter().any(|(_, r)| *r == Role::Admin) {
            return Err(Error::LastAdmin);
        }
        Ok(Self {
            session: Arc::new(()),
            head: Head {
                version,
                epoch: roster.epoch,
                revision: 0,
            },
            members: approved.to_vec(),
            offers: Vec::new(),
            clock: 0,
            history: VecDeque::new(),
        })
    }

    pub fn head(&self) -> Head {
        self.head.clone()
    }

    pub fn history(&self) -> &VecDeque<Event> {
        &self.history
    }

    pub fn role(&self, pin: &Pin) -> Option<Role> {
        self.members.iter().find(|(p, _)| p == pin).map(|(_, r)| *r)
    }

    pub fn check_roster(&self, roster: &Roster) -> Result<(), Error> {
        if roster.epoch.group != self.head.epoch.group {
            return Err(Error::WrongGroup);
        }
        if roster.epoch != self.head.epoch {
            return Err(Error::WrongEpoch);
        }
        if !roster.matches(&self.members) {
            return Err(Error::WrongRoster);
        }
        Ok(())
    }

    fn check_head(&self, base: &Head) -> Result<(), Error> {
        if base.version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if base.epoch.group != self.head.epoch.group {
            return Err(Error::WrongGroup);
        }
        if base != &self.head {
            return Err(Error::StaleHead);
        }
        Ok(())
    }

    fn admin(&self, actor: &Pin) -> Result<(), Error> {
        match self.role(actor) {
            Some(Role::Admin) => Ok(()),
            Some(Role::Member) => Err(Error::NotAdmin),
            None => Err(Error::NotMember),
        }
    }

    fn advance_clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.clock {
            return Err(Error::ClockRegressed);
        }
        self.clock = now;
        self.offers.retain(|o| o.invitation.expires_at() > now);
        Ok(())
    }

    /// Explicit administrator approval of this independently paired device.
    pub fn invite(
        &mut self,
        base: &Head,
        admin: &Pin,
        candidate: &Pin,
        now: u64,
        expires_at: u64,
    ) -> Result<Invitation, Error> {
        self.check_head(base)?;
        self.admin(admin)?;
        self.advance_clock(now)?;
        if expires_at <= now || expires_at - now > MAX_LIFETIME_SECONDS {
            return Err(Error::InvalidLifetime);
        }
        if self.members.len() >= MAX_MEMBERS || self.offers.len() >= MAX_INVITATIONS {
            return Err(Error::Capacity);
        }
        if self.members.iter().any(|(p, _)| candidate.overlaps(p))
            || self
                .offers
                .iter()
                .any(|o| candidate.overlaps(o.invitation.candidate()))
        {
            return Err(Error::DuplicateDevice);
        }
        let invitation = Invitation(Arc::new(Terms {
            base: base.clone(),
            inviter: admin.clone(),
            candidate: candidate.clone(),
            expires_at,
        }));
        self.offers.push(Offer {
            invitation: invitation.clone(),
            approved: false,
        });
        Ok(invitation)
    }

    fn offer_index(&self, invitation: &Invitation) -> Result<usize, Error> {
        self.check_head(invitation.base())?;
        if invitation.expires_at() <= self.clock {
            return Err(Error::Expired);
        }
        self.offers
            .iter()
            .position(|o| Arc::ptr_eq(&o.invitation.0, &invitation.0))
            .ok_or(Error::InactiveInvitation)
    }

    /// Independent recipient consent after reviewing this exact invitation.
    pub fn approve(
        &mut self,
        invitation: &Invitation,
        recipient: &Pin,
        now: u64,
    ) -> Result<(), Error> {
        self.advance_clock(now)?;
        let index = self.offer_index(invitation)?;
        if recipient != invitation.candidate() {
            return Err(Error::WrongDevice);
        }
        if self.offers[index].approved {
            return Err(Error::AlreadyApproved);
        }
        self.offers[index].approved = true;
        Ok(())
    }

    /// Any current admin can cancel, including after recipient approval.
    pub fn revoke(&mut self, invitation: &Invitation, admin: &Pin) -> Result<(), Error> {
        self.admin(admin)?;
        let index = self.offer_index(invitation)?;
        self.offers.swap_remove(index);
        Ok(())
    }

    /// An ordered policy decision, independent of who created the MLS group.
    pub fn set_role(
        &mut self,
        base: &Head,
        admin: &Pin,
        member: &Pin,
        role: Role,
    ) -> Result<(), Error> {
        self.check_head(base)?;
        self.admin(admin)?;
        let mut members = self.members.clone();
        let (_, old) = members
            .iter_mut()
            .find(|(p, _)| p == member)
            .ok_or(Error::NotMember)?;
        if *old == role {
            return Err(Error::InvalidChange);
        }
        *old = role;
        self.record(
            base.epoch.clone(),
            members,
            admin,
            member,
            Action::RoleChanged(role),
        )
    }

    fn validate<'a>(&mut self, commit: Commit<'a>, now: u64) -> Result<(&'a Pin, Action), Error> {
        self.check_head(commit.base)?;
        self.advance_clock(now)?;
        if commit.next_authenticator == self.head.epoch.authenticator
            || self.head.epoch() == u64::MAX
        {
            return Err(Error::WrongEpoch);
        }
        let actor = commit.committer;
        let (subject, action) = match commit.change {
            Change::Admit { invitation, added } => {
                self.admin(actor)?;
                let index = self.offer_index(invitation)?;
                if actor != invitation.inviter() || added != invitation.candidate() {
                    return Err(Error::WrongDevice);
                }
                if !self.offers[index].approved {
                    return Err(Error::ApprovalRequired);
                }
                return Ok((added, Action::Admitted));
            }
            Change::Remove { removed } => {
                self.admin(actor)?;
                (removed, Action::Removed)
            }
            Change::Leave { proposer, removed } => {
                self.role(actor).ok_or(Error::NotMember)?;
                if proposer != removed {
                    return Err(Error::WrongDevice);
                }
                (removed, Action::Left)
            }
        };
        if actor == subject {
            return Err(Error::InvalidChange);
        }
        self.role(subject).ok_or(Error::NotMember)?;
        if !self
            .members
            .iter()
            .any(|(p, r)| p != subject && *r == Role::Admin)
        {
            return Err(Error::LastAdmin);
        }
        Ok((subject, action))
    }

    pub fn authorize<'a>(
        &mut self,
        source: &Roster,
        commit: Commit<'a>,
        now: u64,
    ) -> Result<Pending<'a>, Error> {
        self.check_roster(source)?;
        self.validate(commit, now)?;
        Ok(Pending(commit, self.session.clone()))
    }

    /// Recheck approval and expiry at selection, then require the exact
    /// successor roster from the trusted winner. All rival offers lapse.
    pub fn accept(
        &mut self,
        pending: Pending<'_>,
        selected: Roster,
        now: u64,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&pending.1, &self.session) {
            return Err(Error::InactiveDecision);
        }
        let commit = pending.0;
        let (subject, action) = self.validate(commit, now)?;
        if selected.epoch.group != self.head.epoch.group {
            return Err(Error::WrongGroup);
        }
        if self.head.epoch().checked_add(1) != Some(selected.epoch.number)
            || commit.next_authenticator != selected.epoch.authenticator
        {
            return Err(Error::WrongEpoch);
        }
        let mut members = self.members.clone();
        if action == Action::Admitted {
            members.push((subject.clone(), Role::Member));
        } else {
            members.retain(|(p, _)| p != subject);
        }
        if !selected.matches(&members) {
            return Err(Error::WrongRoster);
        }
        self.record(selected.epoch, members, commit.committer, subject, action)
    }

    /// Record one externally ordered, authenticated MLS self-update.
    ///
    /// Before merging, the caller must check the source roster and original
    /// head, authenticate the member sender and matching update path, reject
    /// all proposals, and independently select this exact Commit. Serialize
    /// selection, merge and this call. Supply the settled successor `next`
    /// after comparing its authenticator with the selected staged Commit.
    /// Pins and roster equality alone cannot establish origin or ordering.
    pub fn advance_epoch(
        &mut self,
        base: &Head,
        actor: &Pin,
        next: Roster,
        now: u64,
    ) -> Result<(), Error> {
        self.check_head(base)?;
        self.role(actor).ok_or(Error::NotMember)?;
        if next.epoch.group != base.epoch.group {
            return Err(Error::WrongGroup);
        }
        if base.epoch().checked_add(1) != Some(next.epoch.number)
            || next.epoch.authenticator == base.epoch.authenticator
        {
            return Err(Error::WrongEpoch);
        }
        if !next.matches(&self.members) {
            return Err(Error::WrongRoster);
        }
        // Keep the successor checkpointable even at counter boundaries.
        if next.epoch.number == u64::MAX || base.revision >= u64::MAX - 1 || now == u64::MAX {
            return Err(Error::Capacity);
        }
        self.advance_clock(now)?;
        self.record(
            next.epoch,
            self.members.clone(),
            actor,
            actor,
            Action::SelfUpdated,
        )
    }

    fn record(
        &mut self,
        epoch: Epoch,
        members: Vec<(Pin, Role)>,
        actor: &Pin,
        subject: &Pin,
        action: Action,
    ) -> Result<(), Error> {
        if !members.iter().any(|(_, r)| *r == Role::Admin) {
            return Err(Error::LastAdmin);
        }
        let revision = self.head.revision.checked_add(1).ok_or(Error::Capacity)?;
        if self.history.len() == HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(Event {
            epoch: epoch.number,
            revision,
            actor: actor.clone(),
            subject: subject.clone(),
            action,
            previous_role: self.role(subject),
        });
        self.head.epoch = epoch;
        self.head.revision = revision;
        self.members = members;
        self.offers.clear();
        Ok(())
    }
}
