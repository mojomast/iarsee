//! One mutable delivery checkpoint per profile, independent of saved copies.
use super::*;
use iarsee_delivery::{Binding, Delivery};
use iarsee_native::exchange::Lease;

const FILE: &str = "native-outbox.sqlite3";
const TEMP: &str = "native-outbox.pending.sqlite3";
const MARKER: &str = "native-outbox.lock";
const TAG: &[u8; 32] = b"iarsee-native-outbox-store-key-1";

const INVALID: &str = "The protected outbox could not be verified. No replacement was made.";
const BUSY: &str = "The protected outbox is in use. Close it before trying again.";
const OCCUPIED: &str = "An outbox is already saved. Review it in LAN Rooms first.";
const MISSING: &str = "No completed outbox was found for this profile.";
const UNAVAILABLE: &str = "The system vault is unavailable for the protected outbox.";
const UNCERTAIN: &str = "Could not confirm outbox setup. Check LAN Rooms before trying again.";

fn profile(directory: &Path) -> Result<Profile, String> {
    let mut p = Profile::open(directory).map_err(|_| PROFILE_ERROR)?;
    p.service = "com.mojomast.iarsee.native-outbox.v1";
    p.account.push_str(".native-outbox");
    #[cfg(target_os = "linux")]
    {
        p.label = "iarsee protected LAN outbox";
    }
    Ok(p)
}

struct Slot<'a> {
    vault: &'a dyn Vault,
    profile: &'a Profile,
    local: [u8; 32],
}

fn with_slot<T>(
    local: [u8; 32],
    work: impl FnOnce(&Slot<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let p = profile(&crate::platform::data_dir())?;
    vault::Native
        .with_profile(&p, || {
            work(&Slot {
                vault: &vault::Native,
                profile: &p,
                local,
            })
        })
        .map_err(|_| UNAVAILABLE)?
}

/// Blocking. Return only the authenticated binding for independent review.
pub(crate) fn inspect(local: [u8; 32]) -> Result<Binding, String> {
    with_slot(local, |slot| slot.inspect())
}

/// Blocking. Creation requires an unoccupied slot. Keep the lease alive
/// until the delivery handle and all writes through it have finished.
pub(crate) fn open(
    local: [u8; 32],
    expected: Binding,
    create: bool,
) -> Result<(Delivery, Lease), String> {
    with_slot(local, |slot| slot.open(expected, create))
}

/// Blocking. Call only after confirmation of the reviewed checkpoint,
/// with the caller's delivery handle and lease already released.
pub(crate) fn delete(
    local: [u8; 32],
    expected: Binding,
    revision: u64,
    digest: [u8; 32],
) -> Result<(), String> {
    with_slot(local, |slot| slot.delete(expected, revision, digest))
}

// Never unlink the empty marker: all instances must lock the same file,
// including across publication, deletion and subsequent creation.
fn lease(directory: &Path, setup: bool) -> Result<Lease, String> {
    let path = directory.join(MARKER);
    let mut options = File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    match file_len(&path)? {
        Some(0) => {}
        None if setup => {
            options.create_new(true);
        }
        _ => return Err(INVALID.into()),
    }
    let file = options.open(path).map_err(|_| PROFILE_ERROR)?;
    file.try_lock().map_err(|_| BUSY)?;
    Ok(file.into())
}

enum Access {
    Inspect,
    Create(Binding),
    Open(Binding),
    Delete,
}

impl Slot<'_> {
    fn validate(&self, binding: Binding) -> Result<(), String> {
        if binding.local_pin != self.local || binding.peer_pin == self.local {
            return Err("This outbox does not match the restored device.".into());
        }
        Ok(())
    }

    fn inspect(&self) -> Result<Binding, String> {
        let (store, _lease) = self.store(Access::Inspect)?;
        let binding = Delivery::inspect_binding(&store).map_err(|_| INVALID)?;
        self.validate(binding)?;
        Ok(binding)
    }

    fn open(&self, expected: Binding, create: bool) -> Result<(Delivery, Lease), String> {
        self.validate(expected)?;
        let (store, lease) = self.store(if create {
            Access::Create(expected)
        } else {
            Access::Open(expected)
        })?;
        let delivery = Delivery::open(store, expected, false).map_err(|_| INVALID)?;
        Ok((delivery, lease))
    }

    fn delete(&self, expected: Binding, revision: u64, digest: [u8; 32]) -> Result<(), String> {
        self.validate(expected)?;
        let (store, _lease) = self.store(Access::Delete)?;
        let delivery = Delivery::open(store, expected, false).map_err(|_| INVALID)?;
        let state = delivery.checkpoint().map_err(|_| INVALID)?;
        if state.revision != revision || state.content_digest().map_err(|_| INVALID)? != digest {
            return Err("The outbox changed. Review it again before deleting.".into());
        }
        drop(state);
        drop(delivery);
        let directory = &self.profile.directory;
        if has_sidecars(directory, FILE)? {
            return Err(INVALID.into());
        }
        // A failed vault deletion keeps the database. A residual database
        // after key removal blocks all attempts to create a replacement.
        self.vault.forget(self.profile).map_err(|_| UNAVAILABLE)?;
        fs::remove_file(directory.join(FILE))
            .map_err(|_| "Key removed. The encrypted outbox could not be removed.")?;
        sync_directory(directory)
    }

    // The profile lock serializes setup and vault operations. The separate
    // file lease also excludes writers that have left that critical section.
    fn store(&self, access: Access) -> Result<(Store, Lease), String> {
        let directory = &self.profile.directory;
        let path = directory.join(FILE);
        let temp = directory.join(TEMP);
        let published = file_len(&path)?.is_some();
        let staging = file_len(&temp)?;
        if (published && staging.is_some())
            || (!published && has_sidecars(directory, FILE)?)
            || (staging.is_none() && has_sidecars(directory, TEMP)?)
        {
            return Err(INVALID.into());
        }
        if published && matches!(access, Access::Create(_)) {
            return Err(OCCUPIED.into());
        }
        if !published && matches!(access, Access::Delete) {
            return Err(MISSING.into());
        }
        let entry = match self.vault.load(self.profile) {
            Ok(entry) if &entry[32..] == TAG => Some(entry),
            Ok(_) | Err(IdentityError::Invalid) => return Err(INVALID.into()),
            Err(IdentityError::Missing) => None,
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        if !published && staging.is_none() {
            if entry.is_some() {
                return Err(INVALID.into());
            }
            if !matches!(access, Access::Create(_)) {
                return Err(MISSING.into());
            }
        }
        let lease = lease(directory, !published)?;
        let entry = match entry {
            Some(entry) => entry,
            None if matches!(access, Access::Create(_)) => self.provision(staging)?,
            None => return Err(INVALID.into()),
        };
        if !published {
            if let Access::Create(binding) = access {
                let store = open_with_key(&temp, &entry).map_err(|_| INVALID)?;
                // Delivery::open(create=true) also accepts a matching binding.
                // Only a pristine staging store may reach that call.
                match Delivery::inspect_binding(&store) {
                    Err(iarsee_delivery::Error::NotInitialized) => {}
                    Ok(_) => return Err(OCCUPIED.into()),
                    Err(_) => return Err(INVALID.into()),
                }
                drop(Delivery::open(store, binding, true).map_err(|_| UNCERTAIN)?);
            } else {
                // A crash after binding can leave a complete staging file.
                // Check the pins before recovering it, even on direct reopen.
                let store = open_published(&temp, &entry).map_err(|_| INVALID)?;
                let binding = Delivery::inspect_binding(&store).map_err(|_| INVALID)?;
                self.validate(binding)?;
                if matches!(access, Access::Open(expected) if binding != expected) {
                    return Err(INVALID.into());
                }
            }
            if has_sidecars(directory, TEMP)? || file_len(&path)?.is_some() {
                return Err(UNCERTAIN.into());
            }
            publish(&temp, &path).map_err(|_| UNCERTAIN)?;
            sync_directory(directory).map_err(|_| UNCERTAIN)?;
        }
        let store = open_published(&path, &entry).map_err(|_| INVALID)?;
        Ok((store, lease))
    }

    fn provision(&self, staging: Option<u64>) -> Result<Entry, String> {
        let directory = &self.profile.directory;
        if staging.is_some_and(|n| n != 0) || has_sidecars(directory, TEMP)? {
            return Err(INVALID.into());
        }
        if staging.is_none() {
            File::create_new(directory.join(TEMP))
                .and_then(|file| file.sync_all())
                .map_err(|_| PROFILE_ERROR)?;
        }
        sync_directory(directory)?;
        let entry = tagged_entry(TAG)?;
        self.vault
            .save_new(self.profile, &entry)
            .map_err(|_| UNAVAILABLE)?;
        Ok(entry)
    }
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod native_vault;

#[cfg(test)]
mod tests {
    use super::super::tests::TestDirectory;
    use super::*;
    use crate::peers::identity::tests::FakeVault;

    pub(super) const SESSION: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };
    pub(super) const TEXT: &[u8] = b"private message queued before restart";

    fn slot<'a>(vault: &'a dyn Vault, profile: &'a Profile) -> Slot<'a> {
        Slot {
            vault,
            profile,
            local: SESSION.local_pin,
        }
    }

    #[test]
    fn queued_message_survives_restart_with_an_independent_key_and_exclusive_lease() {
        let dir = TestDirectory::new();
        let device = dir.profile();
        let vault = FakeVault::default();
        drop(open_store(&vault, &device, true).unwrap());
        let device_key = vault.load(&device).unwrap();
        let p = profile(&device.directory).unwrap();
        let first = slot(&vault, &p);
        assert!(first.inspect().is_err());
        assert!(first.open(SESSION, false).is_err());
        assert!(vault.load(&p).is_err());
        assert!(!p.directory.join(MARKER).exists());

        let (mut delivery, lease) = first.open(SESSION, true).unwrap();
        let key = vault.load(&p).unwrap();
        assert!(key[..32] != device_key[..32] && key[32..] != device_key[32..]);
        let initial = delivery.checkpoint().unwrap();
        assert!(initial.pending.is_empty());
        delivery
            .enqueue(initial.next_sequence, [7; 16], TEXT, false)
            .unwrap();
        let current = delivery.checkpoint().unwrap();
        let revision = current.revision;
        let digest = current.content_digest().unwrap();
        drop(delivery);
        let reopened = profile(&device.directory).unwrap();
        let second = slot(&vault, &reopened);
        assert_eq!(second.open(SESSION, false).err().as_deref(), Some(BUSY));
        assert_eq!(second.delete(SESSION, revision, digest).unwrap_err(), BUSY);
        drop(lease);

        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        for secret in [
            TEXT,
            &SESSION.room,
            &SESSION.local_pin,
            &SESSION.peer_pin,
            &key[..32],
        ] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret));
        }
        assert_eq!(file_len(&p.directory.join(MARKER)).unwrap(), Some(0));
        assert!(second.open(SESSION, true).is_err());
        assert!(second.delete(SESSION, initial.revision, digest).is_err());
        assert!(
            second
                .delete(SESSION, revision, initial.content_digest().unwrap())
                .is_err()
        );
        let binding = second.inspect().unwrap();
        assert!(binding == SESSION);
        let (delivery, lease) = second.open(binding, false).unwrap();
        let saved = delivery.checkpoint().unwrap();
        assert_eq!(saved.revision, revision);
        assert_eq!(saved.pending.len(), 1);
        assert!(saved.pending[0].body.as_bytes() == TEXT);
        assert!(saved.pending[0].attempt == [7; 16]);
        drop((delivery, lease));

        vault.set_unavailable(true);
        assert!(second.delete(binding, revision, digest).is_err());
        assert!(path.exists());
        vault.set_unavailable(false);
        second.delete(binding, revision, digest).unwrap();
        assert!(!path.exists() && vault.load(&p).is_err());
        drop(second.open(binding, true).unwrap());
        assert!(key[..32] != vault.load(&p).unwrap()[..32]);
        assert!(*device_key == *vault.load(&device).unwrap());
    }

    struct FailingRemoval<'a> {
        vault: &'a FakeVault,
        remove_first: bool,
    }

    impl Vault for FailingRemoval<'_> {
        fn save_new(&self, p: &Profile, key: &Entry) -> Result<(), IdentityError> {
            self.vault.save_new(p, key)
        }

        fn load(&self, p: &Profile) -> Result<Entry, IdentityError> {
            self.vault.load(p)
        }

        fn forget(&self, p: &Profile) -> Result<(), IdentityError> {
            if self.remove_first {
                self.vault.forget(p)?;
            }
            Err(IdentityError::Vault)
        }
    }

    #[test]
    fn deletion_refuses_a_different_queue_at_the_same_revision() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let slot = slot(&vault, &p);
        drop(slot.open(SESSION, true).unwrap());
        let path = p.directory.join(FILE);
        let empty = fs::read(&path).unwrap();
        let (mut first, lease) = slot.open(SESSION, false).unwrap();
        first.enqueue(1, [7; 16], TEXT, false).unwrap();
        let reviewed = first.checkpoint().unwrap();
        drop((first, lease));
        fs::write(&path, empty).unwrap();
        let (mut other, lease) = slot.open(SESSION, false).unwrap();
        other.enqueue(1, [7; 16], b"other history", false).unwrap();
        let current = other.checkpoint().unwrap();
        assert_eq!(current.revision, reviewed.revision);
        assert_eq!(current.next_sequence, reviewed.next_sequence);
        drop((other, lease));
        assert!(
            slot.delete(
                SESSION,
                reviewed.revision,
                reviewed.content_digest().unwrap()
            )
            .is_err()
        );
        let (retained, _lease) = slot.open(SESSION, false).unwrap();
        assert_eq!(
            retained.checkpoint().unwrap().pending[0].body.as_bytes(),
            b"other history"
        );
    }

    #[test]
    fn denied_key_removal_releases_lease_and_keeps_reviewed_checkpoint() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let denied = FailingRemoval {
            vault: &vault,
            remove_first: false,
        };
        let first = slot(&denied, &p);
        let (mut delivery, lease) = first.open(SESSION, true).unwrap();
        delivery.enqueue(1, [7; 16], TEXT, false).unwrap();
        let reviewed = delivery.checkpoint().unwrap();
        let revision = reviewed.revision;
        let digest = reviewed.content_digest().unwrap();
        drop((delivery, lease));
        let key = vault.load(&p).unwrap();
        assert_eq!(
            first.delete(SESSION, revision, digest).unwrap_err(),
            UNAVAILABLE
        );
        assert!(*vault.load(&p).unwrap() == *key);

        let next = slot(&vault, &p);
        let (delivery, lease) = next.open(SESSION, false).unwrap();
        let restored = delivery.checkpoint().unwrap();
        assert_eq!(restored.revision, revision);
        assert!(restored.pending[0].body.as_bytes() == TEXT);
        drop((delivery, lease));
        next.delete(SESSION, revision, digest).unwrap();
    }

    #[test]
    fn ambiguous_key_removal_blocks_reuse_and_preserves_ciphertext_and_other_slots() {
        use iarsee_delivery::transcript::{self, Line, Source};

        let dir = TestDirectory::new();
        let device = dir.profile();
        let vault = FakeVault::default();
        open_store(&vault, &device, true)
            .unwrap()
            .commit(0, b"saved device")
            .unwrap();

        // Seed the independent copy formats directly, without resolving the app profile.
        let create_copy = |name: &str, service: &'static str, tag: &[u8; 32]| {
            let mut p = Profile::open(&device.directory).unwrap();
            p.service = service;
            p.account.push_str(&format!(".native-{name}"));
            let path = p.directory.join(format!("native-{name}.sqlite3"));
            let entry = tagged_entry(tag).unwrap();
            vault.save_new(&p, &entry).unwrap();
            let store = open_with_key(&path, &entry).unwrap();
            (store, p, path)
        };
        let (draft, draft_profile, draft_path) = create_copy(
            "draft",
            "com.mojomast.iarsee.native-draft.v1",
            b"iarsee-native-draft-store-key-v1",
        );
        drop(Delivery::create_with_draft(draft, SESSION, b"saved draft").unwrap());
        let (chat, chat_profile, chat_path) = create_copy(
            "chat",
            "com.mojomast.iarsee.native-chat.v1",
            b"iarsee-native-chat-store-key-v01",
        );
        let lines = [Line {
            source: Source::Peer,
            text: Zeroizing::new("saved chat".into()),
        }];
        transcript::create(chat, SESSION, &lines).unwrap();

        let p = profile(&device.directory).unwrap();
        let first = slot(&vault, &p);
        let (mut delivery, lease) = first.open(SESSION, true).unwrap();
        delivery.enqueue(1, [7; 16], TEXT, false).unwrap();
        let reviewed = delivery.checkpoint().unwrap();
        let revision = reviewed.revision;
        let digest = reviewed.content_digest().unwrap();
        drop((delivery, lease));
        let path = p.directory.join(FILE);
        let ciphertext = fs::read(&path).unwrap();
        assert!(vault.load(&p).is_ok());
        let check_retained = || {
            assert!(matches!(vault.load(&p), Err(IdentityError::Missing)));
            assert!(fs::read(&path).unwrap() == ciphertext);
            assert_eq!(file_len(&p.directory.join(MARKER)).unwrap(), Some(0));
            assert_eq!(file_len(&p.directory.join(TEMP)).unwrap(), None);
            assert!(!has_sidecars(&p.directory, FILE).unwrap());
            assert!(!has_sidecars(&p.directory, TEMP).unwrap());
        };
        let ambiguous = FailingRemoval {
            vault: &vault,
            remove_first: true,
        };
        let result = slot(&ambiguous, &p).delete(SESSION, revision, digest);
        assert_eq!(result.unwrap_err(), UNAVAILABLE);
        check_retained();

        // The vault is healthy again. A missing key cannot authorize cleanup or setup.
        let reopened = profile(&device.directory).unwrap();
        let next = slot(&vault, &reopened);
        assert_eq!(next.inspect().unwrap_err(), INVALID);
        assert_eq!(next.open(SESSION, false).err().as_deref(), Some(INVALID));
        assert_eq!(next.delete(SESSION, revision, digest).unwrap_err(), INVALID);
        let replacement = Binding {
            room: [9; 32],
            ..SESSION
        };
        for binding in [SESSION, replacement] {
            assert_eq!(next.open(binding, true).err().as_deref(), Some(OCCUPIED));
        }
        check_retained();

        let identity = open_store(&vault, &device, false).unwrap();
        assert_eq!(
            identity.read().unwrap(),
            Some((1, b"saved device".to_vec()))
        );
        let read_copy =
            |p: &Profile, path: &Path| open_published(path, &vault.load(p).unwrap()).unwrap();
        let draft = Delivery::open(read_copy(&draft_profile, &draft_path), SESSION, false).unwrap();
        assert!(draft.checkpoint().unwrap().draft.unwrap().as_bytes() == b"saved draft");
        let chat = read_copy(&chat_profile, &chat_path);
        assert!(transcript::read(chat, SESSION).unwrap() == lines);
    }

    #[test]
    fn invalid_or_missing_lease_marker_never_replaces_a_published_outbox() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let slot = slot(&vault, &p);
        let (delivery, lease) = slot.open(SESSION, true).unwrap();
        let revision = delivery.checkpoint().unwrap().revision;
        drop((delivery, lease));
        let key = vault.load(&p).unwrap();
        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        let marker = p.directory.join(MARKER);
        fs::remove_file(&marker).unwrap();
        for content in [None, Some(b"occupied")] {
            if let Some(content) = content {
                fs::write(&marker, content).unwrap();
            }
            assert_eq!(slot.inspect().unwrap_err(), INVALID);
            assert_eq!(slot.open(SESSION, false).err().as_deref(), Some(INVALID));
            assert_eq!(slot.open(SESSION, true).err().as_deref(), Some(OCCUPIED));
            assert_eq!(
                slot.delete(SESSION, revision, [0; 32]).unwrap_err(),
                INVALID
            );
            assert_eq!(
                fs::read(&marker).ok().as_deref(),
                content.map(|b| b.as_slice())
            );
            assert!(fs::read(&path).unwrap() == bytes);
            assert!(*vault.load(&p).unwrap() == *key);
        }
    }

    #[test]
    fn interrupted_publication_requires_matching_pins_and_cannot_be_overwritten() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let slot = slot(&vault, &p);
        let other_device = Slot {
            local: SESSION.peer_pin,
            ..slot
        };
        let self_peer = Binding {
            peer_pin: SESSION.local_pin,
            ..SESSION
        };
        assert!(slot.open(self_peer, true).is_err());
        assert!(other_device.open(SESSION, true).is_err());
        assert!(vault.load(&p).is_err());
        drop(slot.open(SESSION, true).unwrap());
        let path = p.directory.join(FILE);
        let temp = p.directory.join(TEMP);
        for staged in [false, true] {
            if staged {
                fs::rename(&path, &temp).unwrap();
            }
            assert!(other_device.inspect().is_err());
            assert!(other_device.open(SESSION, false).is_err());
            assert!(other_device.delete(SESSION, 1, [0; 32]).is_err());
            for wrong in [
                Binding {
                    room: [4; 32],
                    ..SESSION
                },
                Binding {
                    peer_pin: [5; 32],
                    ..SESSION
                },
                Binding {
                    local_pin: [6; 32],
                    ..SESSION
                },
                self_peer,
            ] {
                assert!(slot.open(wrong, false).is_err());
                assert!(slot.delete(wrong, 1, [0; 32]).is_err());
            }
            assert!(slot.open(SESSION, true).is_err());
            assert_eq!(temp.exists(), staged);
            assert!(slot.inspect().unwrap() == SESSION);
            assert!(path.exists() && !temp.exists());
        }
        fs::rename(&path, &temp).unwrap();
        drop(slot.open(SESSION, false).unwrap());
        assert!(path.exists() && !temp.exists());
    }

    #[test]
    fn only_explicit_creation_can_resume_unbound_setup() {
        for step in 0..3 {
            let dir = TestDirectory::new();
            let p = profile(&dir.profile().directory).unwrap();
            let vault = FakeVault::default();
            let slot = slot(&vault, &p);
            let temp = p.directory.join(TEMP);
            File::create_new(&temp).unwrap();
            let entry = tagged_entry(TAG).unwrap();
            if step > 0 {
                vault.save_new(&p, &entry).unwrap();
            }
            if step > 1 {
                drop(open_with_key(&temp, &entry).unwrap());
            }
            assert!(slot.inspect().is_err());
            assert!(slot.open(SESSION, false).is_err());
            assert!(!p.directory.join(FILE).exists());
            drop(slot.open(SESSION, true).unwrap());
            assert!(!temp.exists());
            assert!(slot.inspect().unwrap() == SESSION);
            if step > 0 {
                assert!(*entry == *vault.load(&p).unwrap());
            }
        }
    }

    #[test]
    fn orphaned_files_missing_keys_and_wrong_tags_block_replacement() {
        let dir = TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let slot = slot(&vault, &p);
        let journal = p.directory.join(format!("{FILE}-journal"));
        fs::write(&journal, b"orphan").unwrap();
        assert!(slot.open(SESSION, true).is_err());
        fs::remove_file(journal).unwrap();
        drop(slot.open(SESSION, true).unwrap());
        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        let mut wrong_tag = vault.load(&p).unwrap();
        wrong_tag[32..].copy_from_slice(KEY_TAG);
        fs::remove_file(&path).unwrap();
        assert!(slot.open(SESSION, true).is_err());
        assert!(!path.exists());
        fs::write(&path, &bytes).unwrap();
        for entry in [Some(wrong_tag), Some(tagged_entry(TAG).unwrap()), None] {
            vault.forget(&p).unwrap();
            if let Some(entry) = entry {
                vault.save_new(&p, &entry).unwrap();
            }
            assert!(slot.inspect().is_err());
            assert!(slot.open(SESSION, false).is_err());
            assert!(slot.open(SESSION, true).is_err());
            assert!(slot.delete(SESSION, 1, [0; 32]).is_err());
            assert!(fs::read(&path).unwrap() == bytes);
        }
    }
}
