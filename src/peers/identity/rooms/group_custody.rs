//! Independent, confidential MLS recovery witness. Hold the lease for the
//! entire Provisioned worker, through registration and dispatch. No recovery
//! from the MLS database, no implicit installation, and no reset on error.
//! Joint rollback of both the OS vault and profile is outside this boundary.
use super::*;
use iarsee_direct::Device;
use irc_mls_feasibility::{
    durable,
    membership::{Head, Pin, Roster},
    ordering::View,
    recovery::{Anchor, Error, Witness},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cell::Cell, path::PathBuf};
use zeroize::Zeroize;

const DATABASE_NAME: &str = "witness.sqlite";
const LIMIT: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Missing,
    Occupied,
    Busy,
    Locked,
    Changed,
    Uncertain,
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Locked | Failure::Busy => Error::Local(durable::Error::Unavailable),
            Failure::Uncertain => Error::Uncertain,
            _ => Error::Witness,
        }
    }
}

/// Supply from independent pairing and the active saved desktop identity.
/// No MLS key, device secret or invitation is stored in this witness.
#[derive(Clone)]
pub(crate) struct Binding {
    owner: [u8; 32],
    device: [u8; 32],
    operator: [u8; 32],
    group: [u8; 32],
    local: Pin,
}

impl Binding {
    pub(crate) fn new(
        owner: [u8; 32],
        device: &Device,
        operator: [u8; 32],
        group: [u8; 32],
        local: &Pin,
    ) -> Result<Self, Failure> {
        let device = device.fingerprint();
        if [owner, device, operator, group, *local.signing_key()].contains(&[0; 32])
            || device == operator
        {
            return Err(Failure::Changed);
        }
        Ok(Self {
            owner,
            device,
            operator,
            group,
            local: local.clone(),
        })
    }

    fn inspect(&self, anchor: &Anchor) -> Result<Fields, Failure> {
        let bytes = Zeroizing::new(serde_json::to_vec(anchor).map_err(|_| Failure::Changed)?);
        if bytes.len() > LIMIT {
            return Err(Failure::Changed);
        }
        let fields: Fields = serde_json::from_slice(&bytes).map_err(|_| Failure::Changed)?;
        if fields.version != 1
            || fields.device != self.device
            || fields.operator != self.operator
            || fields.identity != self.local.identity()
            || fields.signing != *self.local.signing_key()
            || anchor.view().group_id() != self.group
            || anchor.view().role(&self.local).is_none()
            || anchor.revision() == 0
            || anchor.generation() == 0
            || (fields.seal.is_none()
                && (anchor.awaiting_registration() || anchor.view().revision() != 0))
        {
            return Err(Failure::Changed);
        }
        Ok(fields)
    }

    fn initial(&self, anchor: &Anchor) -> Result<(), Failure> {
        let fields = self.inspect(anchor)?;
        if fields.seal.is_some() {
            return Err(Failure::Changed);
        }
        let approved = anchor.view().approved();
        let roster = Roster::new(
            &self.group,
            anchor.view().epoch(),
            &fields.authenticator,
            approved.iter().map(|(pin, _)| pin.clone()),
        )
        .map_err(|_| Failure::Changed)?;
        let view = View::initial(&Head::from_roster(&roster, 0), &approved)
            .map_err(|_| Failure::Changed)?;
        if &view != anchor.view() {
            return Err(Failure::Changed);
        }
        Ok(())
    }

    // Recovery advances the operator floor independently, stages one fresh
    // MLS transaction, then confirms registration at the same MLS revision.
    fn successor(&self, old: &Anchor, next: &Anchor) -> Result<(), Failure> {
        let before = self.inspect(old)?;
        let after = self.inspect(next)?;
        let valid = if next.revision() == old.revision() {
            next.generation() > old.generation()
                && next.view() == old.view()
                && before.authenticator == after.authenticator
                && before.seal == after.seal
                && (!next.awaiting_registration() || old.awaiting_registration())
        } else {
            old.revision().checked_add(1) == Some(next.revision())
                && next.generation() == old.generation()
                && next.awaiting_registration()
                && after.seal.is_some()
                && after.seal != before.seal
                && next.view().epoch() >= old.view().epoch()
                && (next.view() == old.view() || next.view().revision() > old.view().revision())
                && (next.view().epoch() != old.view().epoch()
                    || before.authenticator == after.authenticator)
        };
        valid.then_some(()).ok_or(Failure::Changed)
    }
}

// Read private v1 binding fields through Anchor's existing serde format.
// This projection is never persisted or used to reconstruct an Anchor.
#[derive(Deserialize)]
struct Fields {
    version: u8,
    device: [u8; 32],
    operator: [u8; 32],
    identity: Vec<u8>,
    signing: [u8; 32],
    authenticator: [u8; 32],
    seal: Option<[u8; 32]>,
}

impl Drop for Fields {
    fn drop(&mut self) {
        self.authenticator.zeroize();
        self.seal.zeroize();
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    serial: u64,
    owner: [u8; 32],
    anchor: Anchor,
}

struct Slot {
    profile: Profile,
    directory: PathBuf,
    binding: Binding,
}

impl Slot {
    fn new(root: &Path, binding: Binding) -> Result<Self, Failure> {
        match fs::symlink_metadata(root) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(Failure::Changed),
            Err(e) if e.kind() == ErrorKind::NotFound => return Err(Failure::Missing),
            Err(_) => return Err(Failure::Locked),
        }
        let mut profile = Profile::open(root).map_err(|_| Failure::Locked)?;
        let name = format!("native-group-{:x}", Sha256::digest(binding.group));
        let directory = profile.directory.join(&name);
        profile.service = "com.mojomast.iarsee.native-group-custody.v1";
        profile.account.push('.');
        profile.account.push_str(&name);
        #[cfg(target_os = "linux")]
        {
            profile.label = "iarsee protected group witness";
        }
        Ok(Self {
            profile,
            directory,
            binding,
        })
    }

    fn lock(&self, create: bool) -> Result<File, Failure> {
        if create {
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
            sync_directory(&self.profile.directory).map_err(|_| Failure::Uncertain)?;
        }
        if !fs::symlink_metadata(&self.directory).is_ok_and(|m| m.is_dir()) {
            return Err(Failure::Changed);
        }
        let marker = self.directory.join("lease");
        if !create && file_len(&marker).map_err(|_| Failure::Changed)? != Some(0) {
            return Err(Failure::Changed);
        }
        let mut options = File::options();
        options.read(true).write(true).create_new(create);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        let file = options.open(marker).map_err(|_| Failure::Changed)?;
        file.try_lock().map_err(|_| Failure::Busy)?;
        Ok(file)
    }

    fn check_lock(&self, lock: &File) -> Result<(), Failure> {
        if !fs::symlink_metadata(&self.directory).is_ok_and(|m| m.is_dir()) {
            return Err(Failure::Changed);
        }
        let marker =
            fs::symlink_metadata(self.directory.join("lease")).map_err(|_| Failure::Changed)?;
        if !marker.is_file() || marker.len() != 0 {
            return Err(Failure::Changed);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = lock.metadata().map_err(|_| Failure::Changed)?;
            if (held.dev(), held.ino()) != (marker.dev(), marker.ino()) {
                return Err(Failure::Changed);
            }
        }
        #[cfg(not(unix))]
        let _ = lock; // Windows denies delete sharing on the locked marker.
        Ok(())
    }

    fn read(&self, entry: &Entry) -> Result<Record, Failure> {
        let path = self.directory.join(DATABASE_NAME);
        if !matches!(file_len(&path), Ok(Some(1..)))
            || has_sidecars(&self.directory, DATABASE_NAME) != Ok(false)
        {
            return Err(Failure::Changed);
        }
        let (serial, bytes) = open_published(&path, entry)
            .map_err(|_| Failure::Changed)?
            .read()
            .map_err(|_| Failure::Changed)?
            .ok_or(Failure::Changed)?;
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > LIMIT || Sha256::digest(&*bytes)[..] != entry[32..] {
            return Err(Failure::Changed);
        }
        let record: Record = serde_json::from_slice(&bytes).map_err(|_| Failure::Changed)?;
        if record.version != 1
            || serial == 0
            || serial != record.serial
            || record.owner != self.binding.owner
        {
            return Err(Failure::Changed);
        }
        self.binding.inspect(&record.anchor)?;
        Ok(record)
    }

    fn write(&self, previous: &Entry, record: &Record) -> Result<Entry, Failure> {
        let path = self.directory.join(DATABASE_NAME);
        let bytes = Zeroizing::new(serde_json::to_vec(record).map_err(|_| Failure::Changed)?);
        if bytes.len() > LIMIT || has_sidecars(&self.directory, DATABASE_NAME) != Ok(false) {
            return Err(Failure::Changed);
        }
        let mut next = previous.clone();
        next[32..].copy_from_slice(&Sha256::digest(&*bytes));
        let mut db = if record.serial == 1 {
            File::create_new(&path).map_err(|_| Failure::Occupied)?;
            open_with_key(&path, previous)
        } else {
            open_published(&path, previous)
        }
        .map_err(|_| Failure::Uncertain)?;
        let serial = db
            .commit(record.serial - 1, &bytes)
            .map_err(|_| Failure::Uncertain)?;
        drop(db);
        sync_directory(&self.directory).map_err(|_| Failure::Uncertain)?;
        if serial != record.serial || self.read(&next).as_ref() != Ok(record) {
            return Err(Failure::Uncertain);
        }
        Ok(next)
    }
}

enum Backend {
    Native,
    #[cfg(test)]
    Mock(std::sync::Arc<crate::peers::identity::tests::FakeVault>),
}

impl Backend {
    fn locked<T>(
        &self,
        p: &Profile,
        f: impl FnOnce(&dyn Vault) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        match self {
            Self::Native => vault::Native
                .with_profile(p, || f(&vault::Native))
                .map_err(|_| Failure::Locked)?,
            #[cfg(test)]
            Self::Mock(v) => f(v.as_ref()),
        }
    }
}

fn credential(v: &dyn Vault, profile: &Profile) -> Result<Entry, Failure> {
    v.load(profile).map_err(|error| match error {
        IdentityError::Missing => Failure::Missing,
        IdentityError::Invalid | IdentityError::Exists => Failure::Changed,
        _ => Failure::Locked,
    })
}

pub(crate) struct Lease {
    slot: Slot,
    lock: File,
    backend: Backend,
    // Pin only the digest in memory. Reload key and encrypted evidence on every access.
    marker: [u8; 32],
    failed: Cell<Option<Failure>>,
}

impl Lease {
    /// First installation only, after independent verification of Anchor::initial.
    pub(crate) fn install(binding: Binding, initial: &Anchor) -> Result<Self, Failure> {
        Self::acquire(
            &crate::platform::data_dir(),
            binding,
            Some(initial),
            Backend::Native,
        )
    }

    pub(crate) fn open(binding: Binding) -> Result<Self, Failure> {
        Self::acquire(&crate::platform::data_dir(), binding, None, Backend::Native)
    }

    fn acquire(
        root: &Path,
        binding: Binding,
        initial: Option<&Anchor>,
        backend: Backend,
    ) -> Result<Self, Failure> {
        let slot = Slot::new(root, binding)?;
        if let Some(anchor) = initial {
            slot.binding.initial(anchor)?;
        }
        let (lock, marker) = backend.locked(&slot.profile, |v| {
            let stored = credential(v, &slot.profile);
            let (lock, entry) = match (initial, stored) {
                (Some(_), Ok(_)) => return Err(Failure::Occupied),
                (Some(anchor), Err(Failure::Missing)) => {
                    let mut blank = Zeroizing::new([0; ENTRY_LEN]);
                    SystemRandom::new()
                        .fill(&mut blank[..32])
                        .map_err(|_| Failure::Locked)?;
                    let lock = slot.lock(true)?;
                    let record = Record {
                        version: 1,
                        serial: 1,
                        owner: slot.binding.owner,
                        anchor: anchor.clone(),
                    };
                    let entry = slot.write(&blank, &record)?;
                    v.save_new(&slot.profile, &entry)
                        .map_err(|_| Failure::Uncertain)?;
                    if credential(v, &slot.profile).as_ref() != Ok(&entry) {
                        return Err(Failure::Uncertain);
                    }
                    (lock, entry)
                }
                (None, Ok(entry)) => (slot.lock(false)?, entry),
                (None, Err(Failure::Missing)) => {
                    return Err(match fs::symlink_metadata(&slot.directory) {
                        Err(e) if e.kind() == ErrorKind::NotFound => Failure::Missing,
                        Err(_) => Failure::Locked,
                        Ok(_) => Failure::Changed,
                    });
                }
                (_, Err(error)) => return Err(error),
            };
            slot.check_lock(&lock)?;
            slot.read(&entry)?;
            Ok((lock, entry[32..].try_into().map_err(|_| Failure::Changed)?))
        })?;
        Ok(Self {
            slot,
            lock,
            backend,
            marker,
            failed: Cell::new(None),
        })
    }

    fn current(&self, v: &dyn Vault) -> Result<(Entry, Record), Failure> {
        self.slot.check_lock(&self.lock)?;
        let entry = credential(v, &self.slot.profile)?;
        if entry[32..] != self.marker {
            return Err(Failure::Changed);
        }
        let record = self.slot.read(&entry)?;
        Ok((entry, record))
    }

    fn access<T>(
        &self,
        f: impl FnOnce(&dyn Vault, Entry, Record) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if let Some(error) = self.failed.get() {
            return Err(error);
        }
        self.backend
            .locked(&self.slot.profile, |v| {
                let (entry, record) = self.current(v)?;
                f(v, entry, record)
            })
            .inspect_err(|&error| self.failed.set(Some(error)))
    }

    pub(crate) fn load_checked(&self) -> Result<Anchor, Failure> {
        self.access(|_, _, record| Ok(record.anchor))
    }

    /// Forward the desktop Custody::bound check here; never trust a cached anchor.
    pub(crate) fn bound(&self, record: &Anchor, device: &Device, local: &Pin) -> bool {
        self.slot.binding.device == device.fingerprint()
            && &self.slot.binding.local == local
            && self.load_checked().as_ref() == Ok(record)
    }

    pub(crate) fn replace_checked(
        &mut self,
        expected: &Anchor,
        next: &Anchor,
    ) -> Result<(), Failure> {
        let marker = self.access(|v, entry, mut record| {
            if &record.anchor != expected {
                return Err(Failure::Changed);
            }
            self.slot.binding.successor(expected, next)?;
            record.serial = record.serial.checked_add(1).ok_or(Failure::Changed)?;
            record.anchor = next.clone();
            let updated = self.slot.write(&entry, &record)?;
            // A crash before this exact CAS leaves a mismatched database and
            // vault marker. Reopening must stop, never promote the newer file.
            self.slot
                .check_lock(&self.lock)
                .map_err(|_| Failure::Uncertain)?;
            v.replace(&self.slot.profile, &entry, &updated)
                .map_err(|_| Failure::Uncertain)?;
            if credential(v, &self.slot.profile).as_ref() != Ok(&updated)
                || self.slot.read(&updated).as_ref() != Ok(&record)
            {
                return Err(Failure::Uncertain);
            }
            updated[32..].try_into().map_err(|_| Failure::Uncertain)
        })?;
        self.marker = marker;
        Ok(())
    }
}

impl Witness for Lease {
    fn load(&self) -> Result<Anchor, Error> {
        self.load_checked().map_err(Into::into)
    }

    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error> {
        self.replace_checked(expected, next).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests;
