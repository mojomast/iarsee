//! One opt-in personal layout per data profile, independent of room identities.
//! The profile lock covers validation, vault access and the entire SQLite commit.
use super::*;
use iarsee_workspaces::PersonalLayout;

const FILE: &str = "native-room-layout.sqlite3";
const PENDING: &str = "native-room-layout.pending.sqlite3";
const TAG: &[u8; 32] = b"iarsee-native-layout-store-key-1";
const EMPTY: &[u8] = b"IRPL\x01\x00";
const PRESENT: &[u8] = b"IRPL\x01\x01";
const INVALID: &str = "The protected layout could not be verified. No replacement was made.";
const UNAVAILABLE: &str = "The layout is busy or its system vault is unavailable.";
const INTERRUPTED: &str = "Layout setup appears incomplete. Existing files and credentials were preserved. Replacement is blocked.";
pub(super) const CHANGED: &str = "The protected layout changed. Load it again before saving.";
const UNCERTAIN: &str = "The storage operation may have completed.";

enum Request {
    Load,
    Save(u64, Option<PersonalLayout>),
}

/// Blocking. A clean, unused slot has revision zero. Never create on load.
pub(crate) fn load() -> Result<(u64, Option<PersonalLayout>), String> {
    run(Request::Load)
}

/// Blocking. Clearing a saved layout commits an empty record under the same key.
/// Clearing an unused slot leaves it unprovisioned at revision zero.
pub(crate) fn save(expected: u64, layout: Option<PersonalLayout>) -> Result<u64, String> {
    run(Request::Save(expected, layout)).map(|(revision, _)| revision)
}

fn profile(directory: &Path) -> Result<Profile, String> {
    if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
        return Err(PROFILE_ERROR.into());
    }
    let mut p = Profile::open(directory).map_err(|_| PROFILE_ERROR)?;
    p.service = "com.mojomast.iarsee.native-room-layout.v1";
    p.account.push_str(".native-room-layout");
    #[cfg(target_os = "linux")]
    {
        p.label = "iarsee protected personal room layout";
    }
    Ok(p)
}

fn run(request: Request) -> Result<(u64, Option<PersonalLayout>), String> {
    let directory = crate::platform::data_dir();
    if matches!(fs::symlink_metadata(&directory), Err(e) if e.kind() == ErrorKind::NotFound) {
        match request {
            Request::Load | Request::Save(0, None) => return Ok((0, None)),
            Request::Save(0, Some(_)) => {
                crate::platform::ensure_private_dir(&directory).map_err(|_| PROFILE_ERROR)?
            }
            Request::Save(..) => return Err(CHANGED.into()),
        }
    }
    let p = profile(&directory)?;
    vault::Native
        .with_profile(&p, || operate(&vault::Native, &p, request))
        .map_err(|_| UNAVAILABLE)?
}

fn decode(bytes: &[u8]) -> Result<Option<PersonalLayout>, String> {
    if bytes == EMPTY {
        return Ok(None);
    }
    let payload = bytes.strip_prefix(PRESENT).ok_or(INVALID)?;
    PersonalLayout::decode(payload)
        .map(Some)
        .map_err(|_| INVALID.into())
}

fn encode(layout: Option<PersonalLayout>) -> Result<Zeroizing<Vec<u8>>, String> {
    let Some(layout) = layout else {
        return Ok(Zeroizing::new(EMPTY.to_vec()));
    };
    let payload = Zeroizing::new(layout.encode());
    if PersonalLayout::decode(&payload) != Ok(layout) {
        return Err("The personal layout is invalid.".into());
    }
    let mut record = Zeroizing::new(Vec::with_capacity(PRESENT.len() + payload.len()));
    record.extend_from_slice(PRESENT);
    record.extend_from_slice(&payload);
    Ok(record)
}

// Reject even a hot journal before SQLite has an opportunity to recover it.
fn checked_len(directory: &Path) -> Result<Option<u64>, String> {
    if has_sidecars(directory, FILE)? || has_sidecars(directory, PENDING)? {
        return Err(INVALID.into());
    }
    file_len(&directory.join(FILE))
}

fn operate(
    vault: &impl Vault,
    p: &Profile,
    request: Request,
) -> Result<(u64, Option<PersonalLayout>), String> {
    let directory = &p.directory;
    let path = directory.join(FILE);
    let key = match vault.load(p) {
        Ok(entry) if &entry[32..] == TAG => Some(entry),
        Err(IdentityError::Missing) => None,
        Ok(_) | Err(IdentityError::Invalid) => return Err(INVALID.into()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    let staging = directory.join(PENDING);
    let reserved = file_len(&staging)?;
    let (existing, revision, current) = match (checked_len(directory)?, key, reserved) {
        // A denied first vault write can leave only an empty reservation.
        // A read never alters it. Retry still requires an explicit first save.
        (None, None, None | Some(0)) => (None, 0, None),
        (Some(1..), Some(entry), None) => {
            let store = open_published(&path, &entry).map_err(|_| INVALID)?;
            // An initialized but never committed file is an interrupted setup.
            let (revision, bytes) = store.read().map_err(|_| INVALID)?.ok_or(INVALID)?;
            let layout = decode(&Zeroizing::new(bytes))?;
            (Some(store), revision, layout)
        }
        (None, _, Some(_)) => return Err(INTERRUPTED.into()),
        _ => return Err(INVALID.into()),
    };
    let Request::Save(expected, layout) = request else {
        return Ok((revision, current));
    };
    if expected != revision {
        return Err(CHANGED.into());
    }
    if revision == 0 && layout.is_none() {
        return Ok((0, None));
    }
    let record = encode(layout)?;
    let mut store = match existing {
        Some(store) => store,
        None => {
            let entry = tagged_entry(TAG)?;
            if reserved.is_some() {
                // Reserve a fresh inode rather than opening a preexisting file for writing.
                fs::remove_file(&staging).map_err(|_| UNCERTAIN)?;
            }
            File::create_new(&staging)
                .and_then(|file| file.sync_all())
                .map_err(|_| UNCERTAIN)?;
            sync_directory(directory).map_err(|_| UNCERTAIN)?;
            vault.save_new(p, &entry).map_err(|_| UNCERTAIN)?;
            open_with_key(&staging, &entry).map_err(|_| UNCERTAIN)?
        }
    };
    let next = store
        .commit(expected, &record)
        .map_err(|error| match error {
            iarsee_private_store::Error::Conflict { .. } => CHANGED,
            _ => UNCERTAIN,
        })?;
    drop(store);
    if revision == 0 {
        if checked_len(directory).map_err(|_| UNCERTAIN)?.is_some()
            || !matches!(file_len(&staging).map_err(|_| UNCERTAIN)?, Some(1..))
        {
            return Err(UNCERTAIN.into());
        }
        publish(&staging, &path).map_err(|_| UNCERTAIN)?;
        sync_directory(directory).map_err(|_| UNCERTAIN)?;
    }
    Ok((next, layout))
}

// The disposable probe must supply its own profile. Never resolve the
// application data directory or select the user's vault credentials there.
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn probe(
    vault: &impl Vault,
    p: &Profile,
    save: Option<(u64, Option<PersonalLayout>)>,
) -> Result<(u64, Option<PersonalLayout>), String> {
    operate(
        vault,
        p,
        match save {
            Some((revision, layout)) => Request::Save(revision, layout),
            None => Request::Load,
        },
    )
}

#[cfg(test)]
mod contention;

#[cfg(test)]
mod tests {
    use super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use Request::{Load, Save};

    fn blocked(vault: &FakeVault, p: &Profile) {
        let layout = Some(PersonalLayout::default());
        for request in [Load, Save(0, layout), Save(1, layout), Save(1, None)] {
            assert!(operate(vault, p, request).is_err());
        }
    }

    #[test]
    fn unused_slot_never_provisions_on_load_clear_or_stale_save() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        assert_eq!(operate(&vault, &p, Load).unwrap(), (0, None));
        assert_eq!(operate(&vault, &p, Save(0, None)).unwrap(), (0, None));
        let stale = Save(1, Some(PersonalLayout::default()));
        assert_eq!(operate(&vault, &p, stale).unwrap_err(), CHANGED);
        vault.set_unavailable(true);
        blocked(&vault, &p);
        vault.set_unavailable(false);
        assert!(matches!(vault.load(&p), Err(IdentityError::Missing)));
        assert!(fs::read_dir(&p.directory).unwrap().next().is_none());
    }

    #[test]
    fn reviewed_clear_retains_independent_key_and_advances_revision() {
        let dir = TestDirectory::new();
        let device = dir.profile();
        let p = profile(&device.directory).unwrap();
        let vault = FakeVault::default();
        open_store(&vault, &device, true)
            .unwrap()
            .commit(0, b"device")
            .unwrap();
        let device_key = vault.load(&device).unwrap();
        assert_ne!(p.account, device.account);
        assert_ne!(p.service, device.service);
        let layout = Some(PersonalLayout::default());
        assert_eq!(operate(&vault, &p, Save(0, layout)).unwrap(), (1, layout));
        let key = vault.load(&p).unwrap();
        assert!(key[..32] != device_key[..32] && key[32..] != device_key[32..]);
        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        for secret in [PRESENT, &key[..32]] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret));
        }

        let reopened = profile(&device.directory).unwrap();
        let apply = |request| operate(&vault, &reopened, request);
        assert_eq!(apply(Load).unwrap(), (1, layout));
        assert_eq!(apply(Save(0, None)).unwrap_err(), CHANGED);
        assert_eq!(apply(Save(0, layout)).unwrap_err(), CHANGED);
        assert!(fs::read(&path).unwrap() == bytes);
        assert_eq!(apply(Save(1, None)).unwrap(), (2, None));
        assert_eq!(apply(Load).unwrap(), (2, None));
        assert_eq!(apply(Save(1, layout)).unwrap_err(), CHANGED);
        let saved = open_published(&path, &key).unwrap().read().unwrap();
        assert_eq!(saved, Some((2, EMPTY.to_vec())));
        assert_eq!(apply(Save(2, layout)).unwrap(), (3, layout));
        assert_eq!(apply(Load).unwrap(), (3, layout));
        assert!(*vault.load(&p).unwrap() == *key);
        let identity = open_store(&vault, &device, false).unwrap();
        assert_eq!(identity.read().unwrap(), Some((1, b"device".to_vec())));
    }

    #[test]
    fn missing_wrong_or_unavailable_key_never_replaces_a_layout() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let layout = Some(PersonalLayout::default());
        operate(&vault, &p, Save(0, layout)).unwrap();
        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        let mut wrong_tag = vault.load(&p).unwrap();
        wrong_tag[32..].copy_from_slice(KEY_TAG);
        for entry in [None, Some(wrong_tag), Some(tagged_entry(TAG).unwrap())] {
            let other = FakeVault::default();
            if let Some(key) = &entry {
                other.save_new(&p, key).unwrap();
            }
            blocked(&other, &p);
            assert!(other.load(&p).ok() == entry);
        }
        vault.set_unavailable(true);
        blocked(&vault, &p);
        vault.set_unavailable(false);
        assert!(fs::read(path).unwrap() == bytes);
        assert_eq!(operate(&vault, &p, Load).unwrap(), (1, layout));
    }

    #[test]
    fn interrupted_creation_never_resumes_from_a_key_or_uncommitted_file() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let key = tagged_entry(TAG).unwrap();
        vault.save_new(&p, &key).unwrap();
        let path = p.directory.join(FILE);
        blocked(&vault, &p);
        assert!(!path.exists());
        File::create_new(&path).unwrap();
        blocked(&vault, &p);
        assert_eq!(file_len(&path).unwrap(), Some(0));
        drop(open_with_key(&path, &key).unwrap());
        let bytes = fs::read(&path).unwrap();
        blocked(&vault, &p);
        assert!(fs::read(&path).unwrap() == bytes);
        fs::write(&path, b"not a database").unwrap();
        blocked(&vault, &p);
        assert_eq!(fs::read(path).unwrap(), b"not a database");
        assert!(*vault.load(&p).unwrap() == *key);
    }

    #[test]
    fn denied_first_key_write_allows_explicit_retry_only_on_empty_reservation() {
        struct Deny;
        impl Vault for Deny {
            fn load(&self, _: &Profile) -> Result<Entry, IdentityError> {
                Err(IdentityError::Missing)
            }
            fn save_new(&self, _: &Profile, _: &Entry) -> Result<(), IdentityError> {
                Err(IdentityError::Vault)
            }
            fn forget(&self, _: &Profile) -> Result<(), IdentityError> {
                panic!("must never delete a layout key")
            }
        }
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let layout = Some(PersonalLayout::default());
        assert_eq!(operate(&Deny, &p, Save(0, layout)).unwrap_err(), UNCERTAIN);
        let staging = p.directory.join(PENDING);
        let vault = FakeVault::default();
        assert_eq!(operate(&vault, &p, Load).unwrap(), (0, None));
        assert_eq!(operate(&vault, &p, Save(1, layout)).unwrap_err(), CHANGED);
        assert_eq!(file_len(&staging).unwrap(), Some(0));
        assert_eq!(operate(&vault, &p, Save(0, layout)).unwrap(), (1, layout));
        assert_eq!(operate(&vault, &p, Load).unwrap(), (1, layout));
        assert!(!staging.exists());
    }

    #[test]
    fn interrupted_publication_never_promotes_or_discards_an_unreviewed_layout() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let staging = p.directory.join(PENDING);
        fs::write(&staging, b"unrecognized").unwrap();
        assert_eq!(operate(&vault, &p, Load).unwrap_err(), INTERRUPTED);
        blocked(&vault, &p);
        assert!(matches!(vault.load(&p), Err(IdentityError::Missing)));
        assert_eq!(fs::read(&staging).unwrap(), b"unrecognized");
        fs::write(&staging, []).unwrap();
        let key = tagged_entry(TAG).unwrap();
        vault.save_new(&p, &key).unwrap();
        assert_eq!(operate(&vault, &p, Load).unwrap_err(), INTERRUPTED);
        blocked(&vault, &p);
        let record = encode(Some(PersonalLayout::default())).unwrap();
        open_with_key(&staging, &key)
            .unwrap()
            .commit(0, &record)
            .unwrap();
        let bytes = fs::read(&staging).unwrap();
        blocked(&vault, &p);
        assert!(!p.directory.join(FILE).exists());
        assert!(fs::read(&staging).unwrap() == bytes);
        assert!(*vault.load(&p).unwrap() == *key);
    }

    #[test]
    fn authenticated_but_unrecognized_records_cannot_be_cleared_or_replaced() {
        let records: &[&[u8]] = &[
            b"",
            b"IRPL\x02\x00",
            b"IRPL\x01\x00extra",
            b"IRPL\x01\x02",
            PRESENT,
        ];
        for record in records {
            let dir = TestDirectory::new();
            let p = profile(&dir.profile().directory).unwrap();
            let vault = FakeVault::default();
            let key = tagged_entry(TAG).unwrap();
            vault.save_new(&p, &key).unwrap();
            let path = p.directory.join(FILE);
            let mut store = open_with_key(&path, &key).unwrap();
            store.commit(0, record).unwrap();
            drop(store);
            let bytes = fs::read(&path).unwrap();
            blocked(&vault, &p);
            assert!(fs::read(path).unwrap() == bytes);
            assert!(*vault.load(&p).unwrap() == *key);
        }
    }

    #[test]
    fn sidecars_block_creation_and_access_before_sqlite_can_touch_them() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let path = p.directory.join(FILE);
        for existing in [false, true] {
            if existing {
                operate(&vault, &p, Save(0, Some(PersonalLayout::default()))).unwrap();
            }
            let before = fs::read(&path).ok();
            let key = vault.load(&p).ok();
            for (file, suffix) in [FILE, PENDING]
                .into_iter()
                .flat_map(|file| ["-journal", "-wal", "-shm"].map(|suffix| (file, suffix)))
            {
                let sidecar = p.directory.join(format!("{file}{suffix}"));
                fs::write(&sidecar, b"preserve").unwrap();
                blocked(&vault, &p);
                assert_eq!(fs::read(&sidecar).unwrap(), b"preserve");
                assert!(fs::read(&path).ok() == before);
                assert!(vault.load(&p).ok() == key);
                fs::remove_file(sidecar).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_a_valid_layout_is_never_followed() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        operate(&vault, &p, Save(0, Some(PersonalLayout::default()))).unwrap();
        let path = p.directory.join(FILE);
        let target = p.directory.join("original");
        fs::rename(&path, &target).unwrap();
        let bytes = fs::read(&target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        blocked(&vault, &p);
        assert!(path.is_symlink());
        assert!(fs::read(target).unwrap() == bytes);
    }
}
