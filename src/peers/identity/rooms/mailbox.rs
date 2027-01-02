//! One private directed mailbox per desktop profile. A separate vault entry
//! pins the encrypted custody record. Rolling back just the SQLite files
//! cannot restore an earlier grant. Restoring the vault too is out of scope.
//! Any gap between endpoint, custody and vault commits stops the session.
use super::*;
use irc_mailbox::persistent::{Binding, Endpoint, Role};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use zeroize::Zeroize;

const INVALID: &str = "Mailbox state changed or is incomplete. Preserve the profile and verify the original device and vault.";
const BUSY: &str = "This mailbox is in use. Close the other session first.";
const LOCKED: &str = "Mailbox credentials are unavailable. Unlock the system vault and try again.";
const OCCUPIED: &str = "Mailbox setup already started. Reopen the original profile.";
const FILE: &str = "custody.sqlite";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    version: u8,
    serial: u64,
    pub owner: [u8; 32],
    pub local: Binding,
    pub route: Option<(Binding, String)>,
    pub revision: u64,
    pub identity: [u8; 32],
    pub state: [u8; 32],
}

impl Drop for Record {
    fn drop(&mut self) {
        self.identity.zeroize();
        self.state.zeroize();
    }
}

pub(crate) struct Lease {
    profile: Profile,
    _lock: File,
    pub directory: PathBuf,
    pub record: Record,
}

fn profile(root: &Path) -> Result<Profile, String> {
    let mut p = Profile::open(root).map_err(|_| PROFILE_ERROR)?;
    p.service = "com.mojomast.iarsee.native-mailbox.v1";
    p.account.push_str(".native-mailbox");
    #[cfg(target_os = "linux")]
    {
        p.label = "iarsee protected mailbox";
    }
    Ok(p)
}

fn lock(p: &Profile, create: bool) -> Result<(PathBuf, File), String> {
    let dir = p.directory.join("native-mailbox");
    if create {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&dir).map_err(|_| OCCUPIED)?;
    }
    if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Err(INVALID.into());
    }
    let marker = dir.join("lease");
    if !create && file_len(&marker)? != Some(0) {
        return Err(INVALID.into());
    }
    let mut options = File::options();
    options.read(true).write(true).create_new(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = options.open(marker).map_err(|_| INVALID)?;
    file.try_lock().map_err(|_| BUSY)?;
    Ok((dir, file))
}

fn read(dir: &Path, entry: &Entry) -> Result<Record, String> {
    let path = dir.join(FILE);
    file_len(&path)?.ok_or(INVALID)?;
    let (serial, bytes) = open_published(&path, entry)?
        .read()
        .map_err(|_| INVALID)?
        .ok_or(INVALID)?;
    let bytes = Zeroizing::new(bytes);
    if bytes.len() > 64 * 1024 || Sha256::digest(&*bytes)[..] != entry[32..] {
        return Err(INVALID.into());
    }
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if record.version != 1
        || record.serial != serial
        || record.revision == 0
        || (record.revision > 1 && record.route.is_none())
    {
        return Err(INVALID.into());
    }
    Ok(record)
}

fn store(dir: &Path, previous: &Entry, record: &Record) -> Result<Entry, String> {
    let path = dir.join(FILE);
    let bytes = Zeroizing::new(serde_json::to_vec(record).map_err(|_| INVALID)?);
    let mut next = previous.clone();
    next[32..].copy_from_slice(&Sha256::digest(&*bytes));
    let mut db = if record.serial == 1 {
        File::create_new(&path).map_err(|_| OCCUPIED)?;
        open_with_key(&path, previous)?
    } else {
        open_published(&path, previous)?
    };
    db.commit(record.serial - 1, &bytes).map_err(|_| INVALID)?;
    drop(db);
    if read(dir, &next)? != *record {
        return Err(INVALID.into());
    }
    Ok(next)
}

fn initialize(
    v: &dyn Vault,
    p: &Profile,
    owner: [u8; 32],
    role: Role,
    label: &str,
) -> Result<Binding, String> {
    match v.load(p) {
        Err(IdentityError::Missing) => {}
        Ok(_) => return Err(OCCUPIED.into()),
        Err(_) => return Err(LOCKED.into()),
    }
    if owner == [0; 32]
        || label.trim().is_empty()
        || label.len() > 32
        || label.chars().any(char::is_control)
    {
        return Err("Choose a mailbox name of 1 to 32 bytes.".into());
    }
    let random = || {
        let mut k = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(&mut *k).map_err(|_| INVALID)?;
        Ok::<_, String>(k)
    };
    let (identity, state, master) = (random()?, random()?, random()?);
    if master == identity || master == state || *master == [0; 32] {
        return Err(INVALID.into());
    }
    let (dir, _lock) = lock(p, true)?;
    let endpoint = Endpoint::create(&dir, &identity, &state, role, label).map_err(|_| INVALID)?;
    let local = endpoint.binding().clone();
    let r = Record {
        version: 1,
        serial: 1,
        owner,
        local: local.clone(),
        route: None,
        revision: endpoint.revision(),
        identity: *identity,
        state: *state,
    };
    let mut blank = Zeroizing::new([0; ENTRY_LEN]);
    blank[..32].copy_from_slice(&*master);
    let first = store(&dir, &blank, &r)?;
    v.save_new(p, &first).map_err(|_| LOCKED)?;
    if v.load(p).map_err(|_| LOCKED)? != first {
        return Err(INVALID.into());
    }
    Ok(local)
}

pub(crate) fn create(owner: [u8; 32], role: Role, label: &str) -> Result<Binding, String> {
    let p = profile(&crate::platform::data_dir())?;
    vault::Native
        .with_profile(&p, || initialize(&vault::Native, &p, owner, role, label))
        .map_err(|_| LOCKED)?
}

impl Lease {
    fn acquire(v: &dyn Vault, p: Profile, owner: [u8; 32]) -> Result<Self, String> {
        let (directory, guard) = lock(&p, false)?;
        let entry = v.load(&p).map_err(|_| LOCKED)?;
        let record = read(&directory, &entry)?;
        if record.owner != owner || owner == [0; 32] {
            return Err(INVALID.into());
        }
        let this = Self {
            profile: p,
            _lock: guard,
            directory,
            record,
        };
        this.endpoint(this.record.revision)?;
        Ok(this)
    }

    pub(crate) fn open(owner: [u8; 32]) -> Result<Self, String> {
        Self::acquire(
            &vault::Native,
            profile(&crate::platform::data_dir())?,
            owner,
        )
    }

    fn endpoint(&self, revision: u64) -> Result<Endpoint, String> {
        let r = &self.record;
        let service = if revision == 1 {
            None
        } else {
            Some(r.route.as_ref().ok_or(INVALID)?.1.as_str())
        };
        let ep = Endpoint::open_existing(
            &self.directory,
            &r.identity,
            &r.state,
            r.local.role,
            service,
            revision,
        )
        .map_err(|_| INVALID)?;
        if ep.binding() != &r.local {
            return Err(INVALID.into());
        }
        if revision > 1 {
            let (peer, card) = r.route.as_ref().ok_or(INVALID)?;
            ep.verify_route(&r.local, peer, card).map_err(|_| INVALID)?;
        }
        Ok(ep)
    }

    fn checked(&self, v: &dyn Vault) -> Result<Entry, String> {
        let entry = v.load(&self.profile).map_err(|_| LOCKED)?;
        if read(&self.directory, &entry)? != self.record {
            return Err(INVALID.into());
        }
        Ok(entry)
    }

    pub(crate) fn retained(&self) -> Option<u64> {
        self.checked(&vault::Native)
            .ok()
            .map(|_| self.record.revision)
    }

    fn update(
        &mut self,
        v: &dyn Vault,
        peer: Option<(Binding, String)>,
        next: u64,
    ) -> Result<(), String> {
        let old = self.checked(v)?;
        if let Some((binding, service)) = peer {
            if self.record.route.is_some()
                || self.record.revision != 1
                || next != 1
                || binding.role == self.record.local.role
            {
                return Err(INVALID.into());
            }
            // Validate pairing without advancing the endpoint until the user confirms.
            let _ = self
                .endpoint(1)?
                .review(binding.clone(), &service)
                .map_err(|_| INVALID)?;
            self.record.route = Some((binding, service));
        } else {
            if next <= self.record.revision || next - self.record.revision > 2 {
                return Err(INVALID.into());
            }
            self.endpoint(next)?;
            self.record.revision = next;
        }
        self.record.serial = self.record.serial.checked_add(1).ok_or(INVALID)?;
        let marker = store(&self.directory, &old, &self.record)?;
        v.replace(&self.profile, &old, &marker)
            .map_err(|_| INVALID)?;
        self.checked(v)?;
        Ok(())
    }

    pub(crate) fn commit(
        &mut self,
        peer: Option<(Binding, String)>,
        next: u64,
    ) -> Result<(), String> {
        let p = profile(&self.profile.directory)?;
        vault::Native
            .with_profile(&p, || self.update(&vault::Native, peer, next))
            .map_err(|_| LOCKED)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::identity::tests::FakeVault;

    #[test]
    fn interrupted_pairing_cannot_promote_a_new_record_or_reset_the_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = || profile(tmp.path()).unwrap();
        let vault = FakeVault::default();
        let owner = [7; 32];
        initialize(&vault, &profile(), owner, Role::Recipient, "bob").unwrap();
        let mut lease = Lease::acquire(&vault, profile(), owner).unwrap();
        let old = lease.checked(&vault).unwrap();
        let other = tempfile::tempdir().unwrap();
        let sender =
            Endpoint::create(other.path(), &[4; 32], &[5; 32], Role::Sender, "alice").unwrap();
        let service = iarsee_direct::Device::generate().unwrap().card();
        lease.record.route = Some((sender.binding().clone(), service));
        lease.record.serial += 1;
        // Simulate process exit after SQLite commit, before the native vault write.
        store(&lease.directory, &old, &lease.record).unwrap();
        drop(lease);
        assert!(Lease::acquire(&vault, profile(), owner).is_err());
        assert!(initialize(&vault, &profile(), owner, Role::Recipient, "reset").is_err());
        assert!(vault.load(&profile()).unwrap() == old);
    }

    #[test]
    fn exclusive_reopen_requires_the_same_device_and_independent_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = || profile(tmp.path()).unwrap();
        let vault = FakeVault::default();
        let owner = [8; 32];
        let local = initialize(&vault, &profile(), owner, Role::Sender, "alice").unwrap();
        assert!(initialize(&vault, &profile(), owner, Role::Sender, "again").is_err());
        assert!(Lease::acquire(&vault, profile(), [9; 32]).is_err());
        let mut first = Lease::acquire(&vault, profile(), owner).unwrap();
        assert!(Lease::acquire(&vault, profile(), owner).is_err());
        let other = tempfile::tempdir().unwrap();
        let peer = Endpoint::create(other.path(), &[2; 32], &[3; 32], Role::Recipient, "bob")
            .unwrap()
            .binding()
            .clone();
        let card = iarsee_direct::Device::generate().unwrap().card();
        first
            .update(&vault, Some((peer.clone(), card.clone())), 1)
            .unwrap();
        let path = first.directory.join(FILE);
        let before = fs::read(&path).unwrap();
        let before_endpoint = fs::read(first.directory.join("endpoint.sqlite")).unwrap();
        let mut ep = first.endpoint(1).unwrap();
        ep.review(peer, &card).unwrap().confirm().unwrap();
        first.update(&vault, None, ep.revision()).unwrap();
        drop(ep);
        drop(first);
        let reopened = Lease::acquire(&vault, profile(), owner).unwrap();
        assert!(reopened.record.local == local);
        assert_eq!(reopened.record.revision, 2);
        let endpoint_path = reopened.directory.join("endpoint.sqlite");
        drop(reopened);
        let current_endpoint = fs::read(&endpoint_path).unwrap();
        fs::write(&endpoint_path, before_endpoint).unwrap();
        assert!(Lease::acquire(&vault, profile(), owner).is_err());
        fs::write(endpoint_path, current_endpoint).unwrap();
        assert!(Lease::acquire(&vault, profile(), owner).is_ok());
        fs::write(path, before).unwrap();
        assert!(Lease::acquire(&vault, profile(), owner).is_err());
    }
}
