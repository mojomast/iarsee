//! Review and execution share the same actor, policy object and store revision.
//! No GPUI, filesystem, or credentials are needed to exercise these decisions.
use iarsee_room_core::{
    MemberId, RoomId,
    community::{Access, ChannelGrant, Directory, Edit, HostMembership, MAX_NAME_BYTES, Role},
    printable,
};
use std::sync::{Arc, RwLock};

pub(super) const LOCKED: &str =
    "Current community access is unavailable. Refresh membership to continue.";
pub(super) const FAILED: &str =
    "Could not verify the private directory. Reopen it before making changes.";
pub(super) const CHANGED: &str = "The directory changed. Reload and review the current names.";
const DENIED: &str = "This change is unavailable. Check your permissions and directory limits.";

/// A trusted host publishes a fresh Arc on every verified policy change and
/// None on revocation or uncertain freshness. Never reuse an expired Arc.
pub(crate) type Authority = Arc<RwLock<Option<Arc<Policy>>>>;

pub(crate) struct Policy {
    pub actor: MemberId,
    pub membership: HostMembership,
    pub grants: Vec<ChannelGrant>,
}

impl Policy {
    pub(super) fn access(&self) -> Access<'_> {
        Access {
            actor: self.actor,
            host: Some(self.membership),
            grants: &self.grants,
        }
    }

    pub(super) fn permits_open(&self, actor: MemberId) -> bool {
        self.actor == actor
            && self.membership.member == actor
            && self.membership.state == iarsee_room_core::group_status::Membership::Current
            && self.membership.generation != 0
            && self.grants.len() <= iarsee_room_core::community::MAX_CHANNELS + 1
            && self.grant(actor.0).is_some()
    }

    pub(super) fn grant(&self, id: RoomId) -> Option<&ChannelGrant> {
        let mut matches = self.grants.iter().filter(|g| g.channel == id);
        let grant = matches.next()?;
        (matches.next().is_none()
            && grant.member == self.actor
            && grant.generation == self.membership.generation
            && grant.capabilities.view)
            .then_some(grant)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Load,
    Search,
    Create,
    Rename,
    Add(RoomId),
    RenameChannel(RoomId),
    Remove(RoomId),
    Confirm,
    Cancel,
}

pub(super) struct Loaded {
    pub revision: u64,
    pub directory: Directory,
    pub policy: Arc<Policy>,
}

pub(super) trait Slot {
    type Bytes: AsRef<[u8]>;
    fn read(&self) -> Result<Option<(u64, Self::Bytes)>, &'static str>;
    fn save(&mut self, expected: u64, directory: &Directory) -> Result<u64, &'static str>;
}

pub(super) struct Review {
    pub policy: Arc<Policy>,
    pub action: Action,
    pub summary: String,
    expected: u64,
    text: String,
}

impl Review {
    pub(super) fn prepare(
        policy: Arc<Policy>,
        loaded: Option<&Loaded>,
        action: Action,
        text: &str,
    ) -> Result<Self, &'static str> {
        if !policy.permits_open(policy.actor)
            || loaded.is_some_and(|l| !Arc::ptr_eq(&l.policy, &policy))
        {
            return Err(LOCKED);
        }
        let access = policy.access();
        let owner = policy.membership.role == Role::Owner;
        let expected = loaded.map_or(0, |l| l.revision);
        let text = match action {
            Action::Load | Action::Remove(_) => "",
            _ if printable(text, MAX_NAME_BYTES) => text,
            _ => return Err("Use one line of text, up to 80 UTF-8 bytes."),
        };
        let summary = match action {
            Action::Load => "Restore the existing private directory with current permissions? No new store will be created.".into(),
            Action::Create if loaded.is_none() => {
                Directory::authorize_creation(&access).map_err(|_| DENIED)?;
                format!("Provision a new private directory named “{text}”? Existing records will never be replaced.")
            }
            _ => {
                let dir = &loaded.ok_or(DENIED)?.directory;
                let name = dir.name(&access).map_err(|_| LOCKED)?;
                match action {
                    Action::Rename if owner && policy.grant(policy.actor.0).is_some_and(|g| g.capabilities.rename) =>
                        format!("Rename “{name}” to “{text}”?"),
                    Action::Add(id) if dir.can_add(&access, id) =>
                        format!("Add “{text}” to “{name}”?"),
                    Action::RenameChannel(id) | Action::Remove(id) => {
                        let channel = dir.channels(&access, None).map_err(|_| LOCKED)?
                            .into_iter().find(|c| c.id == id).ok_or(DENIED)?;
                        let caps = policy.grant(id).ok_or(DENIED)?.capabilities;
                        match action {
                            Action::RenameChannel(_) if policy.membership.role != Role::Member && caps.rename =>
                                format!("Rename “{}” to “{text}”?", channel.name),
                            Action::Remove(_) if owner && caps.remove =>
                                format!("Permanently remove “{}” from “{name}”?", channel.name),
                            _ => return Err(DENIED),
                        }
                    }
                    _ => return Err(DENIED),
                }
            }
        };
        Ok(Self {
            policy,
            action,
            summary,
            expected,
            text: text.into(),
        })
    }

    /// The opener is bound to this actor and must never publish authority.
    /// Serialize provisioning and writes with revocation. No implicit setup,
    /// retry, overwrite, or automatic switch from restore to creation.
    pub(super) fn run<S: Slot>(
        self,
        actor: MemberId,
        authority: &Authority,
        existing: impl FnOnce() -> Result<S, &'static str>,
        provision: impl FnOnce() -> Result<S, &'static str>,
    ) -> Result<Loaded, &'static str> {
        let check = || {
            let lease = authority.read().map_err(|_| LOCKED)?;
            if !lease.as_ref().is_some_and(|p| Arc::ptr_eq(p, &self.policy))
                || !self.policy.permits_open(actor)
            {
                return Err(LOCKED);
            }
            Ok(lease)
        };
        let access = self.policy.access();
        let creating = self.action == Action::Create;
        let initial = check()?;
        let (mut store, _lease) = if creating {
            Directory::authorize_creation(&access).map_err(|_| DENIED)?;
            (provision()?, initial)
        } else {
            // Opening an existing store can block. Allow a new policy to
            // supersede this review before reading or attempting a write.
            drop(initial);
            let store = existing()?;
            (store, check()?)
        };
        let (mut revision, mut directory) = match store.read()? {
            Some(_) if creating => return Err(CHANGED),
            Some((revision, bytes)) if revision > 0 => (
                revision,
                Directory::restore_authenticated(&access, bytes.as_ref()).map_err(|_| FAILED)?,
            ),
            None if creating => (
                0,
                Directory::create(&access, &self.text).map_err(|_| DENIED)?,
            ),
            _ => return Err(FAILED),
        };
        if self.action != Action::Load {
            if revision != self.expected {
                return Err(CHANGED);
            }
            match self.action {
                Action::Create => Ok(()),
                Action::Rename => directory.rename(&access, &self.text),
                Action::Add(id) => directory.edit(&access, id, Edit::Add(&self.text)),
                Action::RenameChannel(id) => directory.edit(&access, id, Edit::Rename(&self.text)),
                Action::Remove(id) => directory.edit(&access, id, Edit::Remove),
                _ => return Err(DENIED),
            }
            .map_err(|_| DENIED)?;
            revision = store.save(self.expected, &directory)?;
        }
        Ok(Loaded {
            revision,
            directory,
            policy: self.policy,
        })
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum ButtonKey {
    Pass,
    Consume,
    Activate,
}

pub(super) fn button_key(key: &str, modified: bool, held: bool) -> ButtonKey {
    match key {
        "enter" | "space" if !modified && !held => ButtonKey::Activate,
        "enter" | "space" => ButtonKey::Consume,
        _ => ButtonKey::Pass,
    }
}
