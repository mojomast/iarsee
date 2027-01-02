//! One-shot MLS installation. A separate OS credential pins an immutable
//! encrypted key + assignment record. The authenticated store revision is
//! RESERVED before the final MLS transaction and ACTIVE only after the
//! independent witness was installed. There is no resume, repair or overwrite.
//! Do not nest native profile locks: witness operations take their own lock.
use super::group_custody::{Binding, Failure, Lease};
use super::*;
use iarsee_direct::Device;
use irc_mls_feasibility::{
    durable,
    membership::{Pin, Role},
    provision::{self, Assignments, Creator, Group, Member, Recipient},
    recovery::{self, Anchor, Witness},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const RESERVED: u64 = 1;
const ACTIVE: u64 = 2;
const KEYS: &str = "keys.sqlite";
const LIMIT: usize = 16 * 1024;
type Key = Zeroizing<[u8; 32]>;

fn random() -> Result<Key, Failure> {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(&mut *key)
        .map_err(|_| Failure::Locked)?;
    if *key == [0; 32] {
        return Err(Failure::Locked);
    }
    Ok(key)
}

// Creator::begin chooses its group *after* creating the database. Bind a
// random locator so the open vault stays at its original path.
fn database(root: &Path, locator: &[u8; 32]) -> PathBuf {
    root.join(format!("native-mls-{:x}.sqlite", Sha256::digest(locator)))
}

fn verify_database(path: &Path, key: &Key, revision: u64) -> Result<(), Failure> {
    let root = path.parent().ok_or(Failure::Changed)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Failure::Changed)?;
    if !matches!(file_len(path), Ok(Some(1..))) || has_sidecars(root, name) != Ok(false) {
        return Err(Failure::Changed);
    }
    durable::Vault::open_existing(path, **key, revision)
        .map(|_| ())
        .map_err(|_| Failure::Changed)
}

type MemberRecord = (Vec<u8>, [u8; 32], [u8; 32], Role);

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Reference {
    version: u8,
    owner: [u8; 32],
    device: [u8; 32],
    group: Group,
    operator: [u8; 32],
    locator: [u8; 32],
    marked_revision: u64,
    // Creator first, then recipients in the approved KeyPackage order.
    members: Vec<MemberRecord>,
}

impl Reference {
    fn assignments(&self) -> Result<Assignments, Failure> {
        if self.version != 1
            || self.owner == [0; 32]
            || self.locator == [0; 32]
            || self.marked_revision == 0
            || self.marked_revision == u64::MAX
        {
            return Err(Failure::Changed);
        }
        let members = self
            .members
            .iter()
            .map(|(name, signing, device, role)| {
                Ok(Member {
                    pin: Pin::new(name, signing).map_err(|_| Failure::Changed)?,
                    device: *device,
                    role: *role,
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        Assignments::new(self.group, self.operator, &members).map_err(|_| Failure::Changed)
    }

    fn matches_initial(&self, assignments: &Assignments, anchor: &Anchor) -> bool {
        self.marked_revision.checked_add(1) == Some(anchor.revision())
            && !anchor.awaiting_registration()
            && anchor.view().group_id() == self.group
            && anchor.view().revision() == 0
            && anchor.view().epoch() == 1
            && anchor
                .view()
                .approved()
                .iter()
                .map(|(p, r)| (p, *r))
                .eq(assignments.members().iter().map(|m| (&m.pin, m.role)))
    }
}

struct Material {
    key: Key,
    reference: Reference,
}

impl Material {
    fn bytes(&self) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT));
        bytes.extend_from_slice(&*self.key);
        serde_json::to_writer(&mut *bytes, &self.reference).map_err(|_| Failure::Changed)?;
        if bytes.len() > LIMIT {
            return Err(Failure::Changed);
        }
        Ok(bytes)
    }

    fn binding(
        &self,
        owner: [u8; 32],
        device: &Device,
        group: Group,
    ) -> Result<(Assignments, Pin, Binding), Failure> {
        let r = &self.reference;
        if r.owner != owner || r.group != group || r.device != device.fingerprint() {
            return Err(Failure::Changed);
        }
        let assignments = r.assignments()?;
        let local = assignments
            .members()
            .iter()
            .find(|m| m.device == r.device)
            .ok_or(Failure::Changed)?
            .pin
            .clone();
        let binding = Binding::new(owner, device, r.operator, group, &local)?;
        Ok((assignments, local, binding))
    }
}

struct Slot {
    profile: Profile,
    directory: PathBuf,
}

impl Slot {
    fn new(root: &Path, group: Group) -> Result<Self, Failure> {
        if group == [0; 32] || !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
            return Err(Failure::Changed);
        }
        let mut profile = Profile::open(root).map_err(|_| Failure::Locked)?;
        let name = format!("native-group-keys-{:x}", Sha256::digest(group));
        let directory = profile.directory.join(&name);
        profile.service = "com.mojomast.iarsee.native-group-keys.v1";
        profile.account.push('.');
        profile.account.push_str(&name);
        #[cfg(target_os = "linux")]
        {
            profile.label = "iarsee protected MLS installation keys";
        }
        Ok(Self { profile, directory })
    }

    fn locked<T>(
        &self,
        action: impl FnOnce(&dyn Vault) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        vault::Native
            .with_profile(&self.profile, || action(&vault::Native))
            .map_err(|_| Failure::Locked)?
    }

    fn unused(&self, v: &dyn Vault) -> Result<(), Failure> {
        match v.load(&self.profile) {
            Err(IdentityError::Missing) => Ok(()),
            Ok(_) => Err(Failure::Occupied),
            Err(_) => Err(Failure::Locked),
        }
    }

    // Directory creation is the permanent group claim. Keep even an empty
    // directory after a cancellation: no other setup may adopt this group.
    fn claim(&self, v: &dyn Vault) -> Result<(), Failure> {
        self.unused(v)?;
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&self.directory)
            .map_err(|e| match e.kind() {
                ErrorKind::AlreadyExists => Failure::Occupied,
                _ => Failure::Locked,
            })?;
        sync_directory(&self.profile.directory).map_err(|_| Failure::Uncertain)
    }

    fn path(&self) -> Result<PathBuf, Failure> {
        if !fs::symlink_metadata(&self.directory).is_ok_and(|m| m.is_dir())
            || has_sidecars(&self.directory, KEYS) != Ok(false)
        {
            return Err(Failure::Changed);
        }
        Ok(self.directory.join(KEYS))
    }

    fn read(&self, v: &dyn Vault, phase: u64) -> Result<Material, Failure> {
        let entry = v.load(&self.profile).map_err(|e| match e {
            IdentityError::Missing if matches!(fs::symlink_metadata(&self.directory), Err(e) if e.kind() == ErrorKind::NotFound) => Failure::Missing,
            IdentityError::Missing | IdentityError::Invalid => Failure::Changed,
            _ => Failure::Locked,
        })?;
        let path = self.path()?;
        if !matches!(file_len(&path), Ok(Some(1..))) {
            return Err(Failure::Changed);
        }
        let (revision, bytes) = open_published(&path, &entry)
            .map_err(|_| Failure::Changed)?
            .read()
            .map_err(|_| Failure::Changed)?
            .ok_or(Failure::Changed)?;
        let bytes = Zeroizing::new(bytes);
        if revision != phase
            || bytes.len() > LIMIT
            || bytes.len() <= 32
            || Sha256::digest(&*bytes)[..] != entry[32..]
            || bytes[..32] == entry[..32]
            || bytes[..32] == [0; 32]
        {
            return Err(Failure::Changed);
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&bytes[..32]);
        let reference = serde_json::from_slice(&bytes[32..]).map_err(|_| Failure::Changed)?;
        Ok(Material { key, reference })
    }

    fn verify(&self, v: &dyn Vault, phase: u64, expected: &Material) -> Result<(), Failure> {
        let actual = self.read(v, phase)?;
        if actual.key != expected.key || actual.reference != expected.reference {
            return Err(Failure::Changed);
        }
        Ok(())
    }

    fn reserve(&self, v: &dyn Vault, material: &Material) -> Result<(), Failure> {
        self.unused(v)?;
        let bytes = material.bytes()?;
        let mut entry = Zeroizing::new([0; ENTRY_LEN]);
        let wrapping = random()?;
        if wrapping == material.key {
            return Err(Failure::Changed);
        }
        entry[..32].copy_from_slice(&*wrapping);
        entry[32..].copy_from_slice(&Sha256::digest(&*bytes));
        let path = self.path()?;
        File::create_new(&path).map_err(|_| Failure::Occupied)?;
        let mut db = open_with_key(&path, &entry).map_err(|_| Failure::Uncertain)?;
        if !matches!(db.commit(0, &bytes), Ok(RESERVED)) {
            return Err(Failure::Uncertain);
        }
        drop(db);
        sync_directory(&self.directory).map_err(|_| Failure::Uncertain)?;
        v.save_new(&self.profile, &entry)
            .map_err(|_| Failure::Uncertain)?;
        self.verify(v, RESERVED, material)
            .map_err(|_| Failure::Uncertain)
    }

    // Same protected bytes, different authenticated revision. A rollback to
    // the first revision makes the installation unusable, never resumable.
    fn activate(&self, v: &dyn Vault, material: &Material) -> Result<(), Failure> {
        self.verify(v, RESERVED, material)?;
        let entry = v.load(&self.profile).map_err(|_| Failure::Locked)?;
        let bytes = material.bytes()?;
        if Sha256::digest(&*bytes)[..] != entry[32..] {
            return Err(Failure::Changed);
        }
        let mut db = open_published(&self.path()?, &entry).map_err(|_| Failure::Changed)?;
        if !matches!(db.commit(RESERVED, &bytes), Ok(ACTIVE)) {
            return Err(Failure::Uncertain);
        }
        drop(db);
        self.verify(v, ACTIVE, material)
            .map_err(|_| Failure::Uncertain)
    }
}

/// Move these into Provisioned and retain the exclusive witness through
/// dispatch. `assignments` records setup approvals, never current authority.
pub(crate) struct Installation {
    pub path: PathBuf,
    pub key: Key,
    pub device: Device,
    pub group: Group,
    pub local: Pin,
    pub assignments: Assignments,
    pub custody: Lease,
}

impl Installation {
    fn verified(
        slot: &Slot,
        material: Material,
        device: Device,
        custody: Lease,
    ) -> Result<Self, Failure> {
        let r = &material.reference;
        let (assignments, local, _) = material.binding(r.owner, &device, r.group)?;
        let current = custody.load_checked()?;
        let initial_revision = r.marked_revision.checked_add(1).ok_or(Failure::Changed)?;
        if current.revision() < initial_revision
            || (current.revision() == initial_revision
                && !r.matches_initial(&assignments, &current))
            || !custody.bound(&current, &device, &local)
        {
            return Err(Failure::Changed);
        }
        let path = database(&slot.profile.directory, &r.locator);
        verify_database(&path, &material.key, current.revision())?;
        slot.locked(|v| slot.verify(v, ACTIVE, &material))?;
        Ok(Self {
            path,
            key: material.key,
            device,
            group: r.group,
            local,
            assignments,
            custody,
        })
    }
}

pub(crate) fn open(
    owner: [u8; 32],
    device: &Device,
    group: Group,
) -> Result<Installation, Failure> {
    let slot = Slot::new(&crate::platform::data_dir(), group)?;
    let material = slot.locked(|v| slot.read(v, ACTIVE))?;
    let (_, _, binding) = material.binding(owner, device, group)?;
    let custody = Lease::open(binding)?;
    Installation::verified(&slot, material, device.clone(), custody)
}

enum Phase {
    Fresh,
    Reserved(Material),
    Installed(Material, Box<Lease>),
    Stopped,
}

/// Keep alongside Creator/Recipient until Pending::install returns success.
/// Dropping any intermediate step quarantines the unused database and claim.
#[must_use]
pub(crate) struct Setup {
    slot: Slot,
    owner: [u8; 32],
    device: Device,
    group: Group,
    local: Pin,
    creator: bool,
    locator: [u8; 32],
    key: Key,
    phase: Phase,
}

impl Setup {
    pub(crate) fn creator(
        owner: [u8; 32],
        device: &Device,
        identity: &[u8],
    ) -> Result<(Self, Creator), Failure> {
        let (root, locator, key) = fresh(owner, identity)?;
        let creator = Creator::begin(&database(&root, &locator), *key, device, identity)
            .map_err(|_| Failure::Uncertain)?;
        let slot = Slot::new(&root, creator.group())?;
        slot.locked(|v| slot.claim(v))?;
        Ok((
            Self {
                slot,
                owner,
                device: device.clone(),
                group: creator.group(),
                local: creator.pin().clone(),
                creator: true,
                locator,
                key,
                phase: Phase::Fresh,
            },
            creator,
        ))
    }

    pub(crate) fn recipient(
        owner: [u8; 32],
        device: &Device,
        identity: &[u8],
        group: Group,
    ) -> Result<(Self, Recipient), Failure> {
        let (root, locator, key) = fresh(owner, identity)?;
        let slot = Slot::new(&root, group)?;
        slot.locked(|v| slot.claim(v))?;
        let recipient = Recipient::begin(&database(&root, &locator), *key, device, identity, group)
            .map_err(|_| Failure::Uncertain)?;
        Ok((
            Self {
                slot,
                owner,
                device: device.clone(),
                group,
                local: recipient.pin().clone(),
                creator: false,
                locator,
                key,
                phase: Phase::Fresh,
            },
            recipient,
        ))
    }

    fn prepare(
        &self,
        plan: &Assignments,
        local: &Pin,
        marked_revision: u64,
    ) -> Result<Material, Failure> {
        if plan.group() != self.group
            || local != &self.local
            || !plan.members().iter().enumerate().any(|(i, m)| {
                (i == 0) == self.creator && m.device == self.device.fingerprint() && &m.pin == local
            })
        {
            return Err(Failure::Changed);
        }
        let reference = Reference {
            version: 1,
            owner: self.owner,
            device: self.device.fingerprint(),
            group: self.group,
            operator: plan.operator(),
            locator: self.locator,
            marked_revision,
            members: plan
                .members()
                .iter()
                .map(|m| {
                    (
                        m.pin.identity().to_vec(),
                        *m.pin.signing_key(),
                        m.device,
                        m.role,
                    )
                })
                .collect(),
        };
        let material = Material {
            key: self.key.clone(),
            reference,
        };
        material.binding(self.owner, &self.device, self.group)?;
        verify_database(
            &database(&self.slot.profile.directory, &self.locator),
            &self.key,
            marked_revision,
        )?;
        Ok(material)
    }

    pub(crate) fn finish(self) -> Result<Installation, Failure> {
        let Phase::Installed(material, custody) = self.phase else {
            return Err(Failure::Changed);
        };
        Installation::verified(&self.slot, material, self.device, *custody)
    }
}

fn fresh(owner: [u8; 32], identity: &[u8]) -> Result<(PathBuf, [u8; 32], Key), Failure> {
    let root = crate::platform::data_dir();
    if owner == [0; 32]
        || !(1..=255).contains(&identity.len())
        || !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir())
    {
        return Err(Failure::Changed);
    }
    Ok((
        fs::canonicalize(root).map_err(|_| Failure::Locked)?,
        *random()?,
        random()?,
    ))
}

impl provision::Custody for Setup {
    fn reserve(
        &mut self,
        plan: &Assignments,
        local: &Pin,
        marked_revision: u64,
    ) -> Result<(), provision::Error> {
        let Phase::Fresh = std::mem::replace(&mut self.phase, Phase::Stopped) else {
            return Err(provision::Error::Uncertain);
        };
        let material = self
            .prepare(plan, local, marked_revision)
            .map_err(|_| provision::Error::Uncertain)?;
        // A missing key record alone cannot authorize reinstallation over an
        // existing witness. Check before allowing the final MLS transaction;
        // install will also enforce create-only semantics under its own lock.
        let (_, _, binding) = material
            .binding(self.owner, &self.device, self.group)
            .map_err(|_| provision::Error::Uncertain)?;
        if !matches!(Lease::open(binding), Err(Failure::Missing)) {
            return Err(provision::Error::Uncertain);
        }
        self.slot
            .locked(|v| self.slot.reserve(v, &material))
            .map_err(|_| provision::Error::Uncertain)?;
        self.phase = Phase::Reserved(material);
        Ok(())
    }

    fn initialize(
        &mut self,
        plan: &Assignments,
        local: &Pin,
        anchor: &Anchor,
    ) -> Result<(), provision::Error> {
        let Phase::Reserved(material) = std::mem::replace(&mut self.phase, Phase::Stopped) else {
            return Err(provision::Error::Uncertain);
        };
        let install = || -> Result<Lease, Failure> {
            let (approved, pin, binding) =
                material.binding(self.owner, &self.device, self.group)?;
            if &approved != plan
                || &pin != local
                || !material.reference.matches_initial(plan, anchor)
            {
                return Err(Failure::Changed);
            }
            self.slot
                .locked(|v| self.slot.verify(v, RESERVED, &material))?;
            let path = database(&self.slot.profile.directory, &self.locator);
            verify_database(&path, &self.key, anchor.revision())?;
            let custody = Lease::install(binding, anchor)?;
            if !custody.bound(anchor, &self.device, local) {
                return Err(Failure::Uncertain);
            }
            verify_database(&path, &self.key, anchor.revision())?;
            self.slot.locked(|v| self.slot.activate(v, &material))?;
            Ok(custody)
        };
        let custody = install().map_err(|_| provision::Error::Uncertain)?;
        self.phase = Phase::Installed(material, Box::new(custody));
        Ok(())
    }
}

impl Witness for Setup {
    fn load(&self) -> Result<Anchor, recovery::Error> {
        let Phase::Installed(material, custody) = &self.phase else {
            return Err(recovery::Error::Witness);
        };
        self.slot
            .locked(|v| self.slot.verify(v, ACTIVE, material))?;
        custody.load()
    }

    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), recovery::Error> {
        let Phase::Installed(material, custody) = &mut self.phase else {
            return Err(recovery::Error::Witness);
        };
        self.slot
            .locked(|v| self.slot.verify(v, ACTIVE, material))?;
        custody.replace(expected, next)
    }
}

#[cfg(test)]
mod tests;
