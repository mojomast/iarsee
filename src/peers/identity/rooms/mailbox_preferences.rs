//! Blocking, profile-local mailbox preferences. The coordinator supplies the
//! current saved device fingerprint and checks it again before applying a reply.
//! Never persist invitations, routes, approvals, worker state or network policy
//! beyond the user's mode and pause choices. Loading starts no mailbox work.
//!
//! Revision checks serialize cooperating writers, not restoration of an entire
//! old database. These settings must never authorize a service operation.
use super::*;
use sha2::{Digest, Sha256};

const SERVICE: &str = "com.mojomast.iarsee.native-mailbox-preferences.v1";
const FILE: &str = "native-mailbox-preferences.sqlite3";
const HEADER: &[u8] = b"IRMP\x01";
const REPAIR: &str = "Mailbox off. Preferences could not be verified. Preserve the files and restore the original device and matching vault and database before reloading.";
const UNAVAILABLE: &str = "Mailbox off. Close other profile sessions, unlock the system vault and explicitly reload preferences.";
const STALE: &str = "Mailbox off. Preferences changed. Reload and review them before saving again.";
const UNCERTAIN: &str = "Mailbox off. Saving may have completed. Check the profile and reload preferences before making another change.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Mode {
    #[default]
    Off = 0,
    LocalOnly = 1,
    ReceiveOnly = 2,
    Manual = 3,
}

/// Only a clean unused slot returns Some(0). A failed operation replaces any
/// previous UI state with Off and has no revision usable for another write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct State {
    pub mode: Mode,
    pub paused: bool,
    pub revision: Option<u64>,
    pub error: Option<&'static str>,
}

type Owner = [u8; 32];
type Checked<T> = Result<T, &'static str>;
type Snapshot = (State, Option<(Store, Entry)>);

impl State {
    fn verified(revision: u64, mode: Mode, paused: bool) -> Self {
        Self {
            mode,
            paused,
            revision: Some(revision),
            error: None,
        }
    }

    fn closed(error: &'static str) -> Self {
        Self {
            mode: Mode::Off,
            paused: false,
            revision: None,
            error: Some(error),
        }
    }
}

#[derive(Clone, Copy)]
enum Request {
    Read,
    Write(u64, Mode, bool),
}

/// Run on a blocking lane. Never provision, resume setup or repair on read.
pub(crate) fn read(owner: Owner) -> State {
    run(owner, Request::Read)
}

/// Explicit user change only. Pass the revision reviewed for this owner.
/// Do not substitute zero after an error or retry an uncertain write.
pub(crate) fn write(owner: Owner, expected: u64, mode: Mode, paused: bool) -> State {
    run(owner, Request::Write(expected, mode, paused))
}

fn profile(root: &Path) -> Checked<Profile> {
    if !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return Err(REPAIR);
    }
    let mut p = Profile::open(root).map_err(|_| UNAVAILABLE)?;
    p.service = SERVICE;
    p.account.push_str(".native-mailbox-preferences");
    #[cfg(target_os = "linux")]
    {
        p.label = "iarsee protected mailbox preferences";
    }
    Ok(p)
}

fn run(owner: Owner, request: Request) -> State {
    let result = profile(&crate::platform::data_dir()).and_then(|p| {
        vault::Native
            .with_profile(&p, || operate(&vault::Native, &p, owner, request))
            .map_err(|_| UNAVAILABLE)?
    });
    result.unwrap_or_else(State::closed)
}

fn tag(p: &Profile, owner: Owner) -> [u8; 32] {
    Sha256::new()
        .chain_update(SERVICE.as_bytes())
        .chain_update(p.account.as_bytes())
        .chain_update(owner)
        .finalize()
        .into()
}

fn encode(owner: Owner, mode: Mode, paused: bool) -> Checked<Zeroizing<Vec<u8>>> {
    if mode == Mode::Off && paused {
        return Err("Mailbox off. Resume applies only to an enabled mode. Review the settings.");
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(HEADER.len() + owner.len() + 2));
    bytes.extend_from_slice(HEADER);
    bytes.extend_from_slice(&owner);
    bytes.extend_from_slice(&[mode as u8, u8::from(paused)]);
    Ok(bytes)
}

fn decode(owner: Owner, revision: u64, bytes: &[u8]) -> Checked<State> {
    let body = bytes
        .strip_prefix(HEADER)
        .and_then(|b| b.strip_prefix(&owner[..]))
        .ok_or(REPAIR)?;
    let [mode, paused] = body else {
        return Err(REPAIR);
    };
    let mode = match *mode {
        0 if *paused == 0 => Mode::Off,
        1 => Mode::LocalOnly,
        2 => Mode::ReceiveOnly,
        3 => Mode::Manual,
        _ => return Err(REPAIR),
    };
    if *paused > 1 || revision == 0 {
        return Err(REPAIR);
    }
    Ok(State::verified(revision, mode, *paused == 1))
}

// Do not let SQLite recover a hot journal or initialize a foreign file.
fn current(v: &impl Vault, p: &Profile, owner: Owner) -> Checked<Snapshot> {
    if owner == [0; 32] || has_sidecars(&p.directory, FILE).map_err(|_| REPAIR)? {
        return Err(REPAIR);
    }
    let path = p.directory.join(FILE);
    let length = file_len(&path).map_err(|_| REPAIR)?;
    match (length, v.load(p)) {
        (None, Err(IdentityError::Missing)) => Ok((State::verified(0, Mode::Off, false), None)),
        (Some(1..), Ok(entry)) if entry[32..] == tag(p, owner) && entry[..32] != [0; 32] => {
            let store = open_published(&path, &entry).map_err(|_| REPAIR)?;
            let (revision, bytes) = store.read().map_err(|_| REPAIR)?.ok_or(REPAIR)?;
            let state = decode(owner, revision, &Zeroizing::new(bytes))?;
            Ok((state, Some((store, entry))))
        }
        (_, Err(IdentityError::Vault | IdentityError::Busy)) => Err(UNAVAILABLE),
        _ => Err(REPAIR),
    }
}

// Caller holds the namespace's profile lock across lookup, commit and readback.
fn operate(v: &impl Vault, p: &Profile, owner: Owner, request: Request) -> Checked<State> {
    let (state, existing) = current(v, p, owner)?;
    let Request::Write(expected, mode, paused) = request else {
        return Ok(state);
    };
    if state.revision != Some(expected) {
        return Err(STALE);
    }
    let bytes = encode(owner, mode, paused)?;
    if expected == 0 && mode == Mode::Off {
        return Ok(state);
    }
    let (mut store, entry) = match existing {
        Some(pair) => pair,
        None => {
            let entry = tagged_entry(&tag(p, owner)).map_err(|_| UNAVAILABLE)?;
            if entry[..32] == [0; 32] {
                return Err(UNAVAILABLE);
            }
            // Reserve exclusively. A crash at any point leaves either a valid
            // pair or a blocked slot. Never replace, truncate or adopt leftovers.
            let path = p.directory.join(FILE);
            File::create_new(&path)
                .and_then(|f| f.sync_all())
                .map_err(|_| UNCERTAIN)?;
            sync_directory(&p.directory).map_err(|_| UNCERTAIN)?;
            let store = open_with_key(&path, &entry).map_err(|_| UNCERTAIN)?;
            (store, entry)
        }
    };
    let next = store.commit(expected, &bytes).map_err(|e| match e {
        iarsee_private_store::Error::Conflict { .. } => STALE,
        _ => UNCERTAIN,
    })?;
    drop(store);
    if expected == 0 {
        v.save_new(p, &entry).map_err(|_| UNCERTAIN)?;
    }
    let (saved, pair) = current(v, p, owner).map_err(|_| UNCERTAIN)?;
    if Some(next) != expected.checked_add(1)
        || saved != State::verified(next, mode, paused)
        || !pair.is_some_and(|(_, key)| key == entry)
    {
        return Err(UNCERTAIN);
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use Mode::*;
    use Request::*;

    const OWNER: Owner = [7; 32];

    fn blocked(v: &impl Vault, p: &Profile, owner: Owner) {
        for request in [Read, Write(0, Manual, false), Write(1, Off, false)] {
            let state = operate(v, p, owner, request).unwrap_or_else(State::closed);
            assert_eq!(state.mode, Off);
            assert!(!state.paused);
            assert!(state.revision.is_none() && state.error.is_some());
        }
    }

    #[test]
    fn clean_reads_and_disabling_an_unused_slot_never_provision() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let v = FakeVault::default();
        for request in [Read, Write(0, Off, false)] {
            assert_eq!(
                operate(&v, &p, OWNER, request),
                Ok(State::verified(0, Off, false))
            );
        }
        blocked(&v, &p, [0; 32]);
        assert_eq!(operate(&v, &p, OWNER, Write(1, Manual, false)), Err(STALE));
        assert!(operate(&v, &p, OWNER, Write(0, Off, true)).is_err());
        assert!(matches!(v.load(&p), Err(IdentityError::Missing)));
        assert!(fs::read_dir(&p.directory).unwrap().next().is_none());
    }

    #[test]
    fn restart_pause_resume_and_off_keep_one_guarded_encrypted_slot() {
        let dir = TestDirectory::new();
        let rooms = dir.profile();
        let p = profile(&rooms.directory).unwrap();
        let v = FakeVault::default();
        assert_ne!(p.service, rooms.service);
        assert_ne!(p.account, rooms.account);
        assert_ne!(p.service, "com.mojomast.iarsee.native-mailbox.v1");
        for (revision, (mode, paused)) in (0_u64..).zip([
            (LocalOnly, false),
            (ReceiveOnly, true),
            (ReceiveOnly, false),
            (Manual, false),
            (Off, false),
        ]) {
            let saved = State::verified(revision + 1, mode, paused);
            assert_eq!(
                operate(&v, &p, OWNER, Write(revision, mode, paused)),
                Ok(saved)
            );
            let reopened = profile(&rooms.directory).unwrap();
            assert_eq!(
                operate(&v, &reopened, OWNER, Write(revision, Manual, false)),
                Err(STALE)
            );
            assert_eq!(operate(&v, &reopened, OWNER, Read), Ok(saved));
            let disk = fs::read(p.directory.join(FILE)).unwrap();
            assert!(!disk.windows(OWNER.len()).any(|w| w == OWNER));
        }
        assert!(matches!(v.load(&rooms), Err(IdentityError::Missing)));
        assert_eq!(fs::read_dir(&p.directory).unwrap().count(), 1);
    }

    #[test]
    fn changing_owner_profile_or_vault_cannot_adopt_the_old_settings() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let v = FakeVault::default();
        let saved = operate(&v, &p, OWNER, Write(0, Manual, true)).unwrap();
        let key = v.load(&p).unwrap();
        blocked(&v, &p, [8; 32]);
        v.set_unavailable(true);
        blocked(&v, &p, OWNER);
        v.set_unavailable(false);
        let other = TestDirectory::new();
        let q = profile(&other.profile().directory).unwrap();
        v.save_new(&q, &key).unwrap();
        blocked(&v, &q, OWNER);
        fs::copy(p.directory.join(FILE), q.directory.join(FILE)).unwrap();
        blocked(&v, &q, OWNER);
        assert_eq!(operate(&v, &p, OWNER, Read), Ok(saved));
        v.forget(&p).unwrap();
        blocked(&v, &p, OWNER);
        v.save_new(&p, &tagged_entry(&tag(&p, OWNER)).unwrap())
            .unwrap();
        blocked(&v, &p, OWNER);
    }

    #[test]
    fn record_requires_exact_owner_version_and_canonical_flags() {
        let mut bytes = encode(OWNER, Manual, true).unwrap();
        assert_eq!(decode([8; 32], 1, &bytes), Err(REPAIR));
        assert_eq!(decode(OWNER, 0, &bytes), Err(REPAIR));
        let flags = HEADER.len() + OWNER.len();
        for pair in [[0, 1], [4, 0], [3, 2]] {
            bytes[flags..].copy_from_slice(&pair);
            assert_eq!(decode(OWNER, 1, &bytes), Err(REPAIR));
        }
        bytes[flags..].copy_from_slice(&[3, 0]);
        bytes[HEADER.len() - 1] += 1;
        assert_eq!(decode(OWNER, 1, &bytes), Err(REPAIR));
    }

    #[test]
    fn interrupted_or_damaged_storage_requires_explicit_repair() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let v = FakeVault::default();
        let path = p.directory.join(FILE);
        let journal = p.directory.join(format!("{FILE}-journal"));
        fs::write(&journal, b"interrupted").unwrap();
        blocked(&v, &p, OWNER);
        assert_eq!(fs::read(&journal).unwrap(), b"interrupted");
        fs::remove_file(journal).unwrap();
        let key = tagged_entry(&tag(&p, OWNER)).unwrap();
        File::create_new(&path).unwrap();
        blocked(&v, &p, OWNER);
        v.save_new(&p, &key).unwrap();
        let store = open_with_key(&path, &key).unwrap();
        drop(store);
        blocked(&v, &p, OWNER);
        let mut invalid = encode(OWNER, Manual, false).unwrap();
        invalid.push(1); // extra fields (including any grant) are forbidden
        open_published(&path, &key)
            .unwrap()
            .commit(0, &invalid)
            .unwrap();
        blocked(&v, &p, OWNER);
        fs::write(&path, b"damaged").unwrap();
        blocked(&v, &p, OWNER);
        assert_eq!(fs::read(path).unwrap(), b"damaged");
    }

    #[test]
    fn ambiguous_first_vault_write_never_returns_an_enabled_mode() {
        struct Denied(FakeVault);
        impl Vault for Denied {
            fn load(&self, p: &Profile) -> Result<Entry, IdentityError> {
                self.0.load(p)
            }
            fn save_new(&self, _: &Profile, _: &Entry) -> Result<(), IdentityError> {
                Err(IdentityError::Vault)
            }
            fn forget(&self, _: &Profile) -> Result<(), IdentityError> {
                panic!("preferences must never remove credentials")
            }
        }
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let v = Denied(FakeVault::default());
        let result = operate(&v, &p, OWNER, Write(0, Manual, false));
        assert_eq!(
            result.unwrap_or_else(State::closed),
            State::closed(UNCERTAIN)
        );
        blocked(&v, &p, OWNER);
    }
}
