//! Single-writer, clean checkpoints for disposable test devices only. The
//! witness lives outside SQLite and is consumed before returning live state.

use super::*;
use iarsee_private_store::Store;
use ring::{
    digest::{self, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::ChildStdin,
};
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RecoveryError {
    StoreFailed,
    MissingWitness,
    FreshnessMismatch,
    InvalidSnapshot,
    WrongGroupOrEpoch,
    WrongDevice,
    UnpinnedRoster,
    InactiveOrPending,
}

use RecoveryError::*;

// The cursor in this Commit-only log is the next Commit's source epoch.
// Keep provider entries opaque; the format is specific to this dependency lock.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T, S = ()> {
    version: u8,
    group_id: Vec<u8>,
    cursor: u64,
    entries: T,
    workspace: S,
}

type Records = Vec<(Vec<u8>, Vec<u8>)>;

pub(super) struct Checkpoint<D = tempfile::TempDir> {
    directory: D,
    key: Zeroizing<[u8; 32]>,
    revision: u64,
    witness: Option<[u8; 32]>,
}

fn fingerprint(bytes: &[u8]) -> [u8; 32] {
    digest::digest(&SHA256, bytes).as_ref().try_into().unwrap()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handoff {
    directory: PathBuf,
    revision: u64,
    digest: [u8; 32],
}

fn scratch() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target")
}

pub(super) fn checkpoint_directory() -> tempfile::TempDir {
    let scratch = scratch();
    std::fs::create_dir_all(&scratch).unwrap();
    tempfile::tempdir_in(scratch).unwrap()
}

impl<D: AsRef<std::path::Path>> Checkpoint<D> {
    fn empty(directory: D) -> Self {
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(key.as_mut()).unwrap();
        Self {
            directory,
            key,
            revision: 0,
            witness: None,
        }
    }

    fn transfer(mut self, pipe: &mut impl Write) -> Result<(D, Handoff), RecoveryError> {
        let handoff = Handoff {
            directory: self.directory.as_ref().to_owned(),
            revision: self.revision,
            digest: self.witness.take().ok_or(MissingWitness)?,
        };
        pipe.write_all(self.key.as_ref()).map_err(|_| StoreFailed)?;
        Ok((self.directory, handoff))
    }
}

impl Checkpoint {
    pub(super) fn new() -> Self {
        Self::empty(checkpoint_directory())
    }

    // Move the only restore authority out of the parent before the first
    // write. A failed transfer drops it too. Only the cleanup guard stays.
    pub(super) fn handoff(
        self,
        pipe: &mut ChildStdin,
    ) -> Result<(tempfile::TempDir, Handoff), RecoveryError> {
        self.transfer(pipe)
    }

    pub(super) fn save(&mut self, device: Device, group: MlsGroup) -> Result<(), RecoveryError> {
        self.save_with(device, group, ())
    }

    // Bind application history and transport identity to the same atomic
    // snapshot and one-use freshness check as the OpenMLS provider.
    pub(super) fn save_with<S: Serialize>(
        &mut self,
        device: Device,
        group: MlsGroup,
        workspace: S,
    ) -> Result<(), RecoveryError> {
        self.persist(device, group, workspace)
    }
}

impl<D: AsRef<std::path::Path>> Checkpoint<D> {
    fn persist<S: Serialize>(
        &mut self,
        device: Device,
        group: MlsGroup,
        workspace: S,
    ) -> Result<(), RecoveryError> {
        if self.witness.is_some() {
            return Err(FreshnessMismatch);
        }
        check_state(&group, &device.credential)?;
        let storage = device.provider.storage();
        device.signer.store(storage).map_err(|_| InvalidSnapshot)?;
        let values = storage.values.read().map_err(|_| InvalidSnapshot)?;
        let snapshot = Snapshot {
            version: 2,
            group_id: group.group_id().as_slice().to_vec(),
            cursor: group.epoch().as_u64(),
            entries: values.iter().collect::<Vec<_>>(),
            workspace,
        };
        let mut bytes = Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *bytes, &snapshot).map_err(|_| InvalidSnapshot)?;
        let mut store = if self.revision == 0 {
            Store::open(&self.path(), *self.key)
        } else {
            Store::open_existing(&self.path(), *self.key)
        }
        .map_err(|_| StoreFailed)?;
        self.revision = store
            .commit(self.revision, &bytes)
            .map_err(|_| StoreFailed)?;
        self.witness = Some(fingerprint(&bytes));
        Ok(())
    }
}

impl Checkpoint {
    pub(super) fn restore(
        &mut self,
        expected_group: &GroupId,
        own: &CredentialWithKey,
        pins: &[&CredentialWithKey],
    ) -> Result<(Device, MlsGroup), RecoveryError> {
        self.restore_with(expected_group, own, pins)
            .map(|(device, group, ())| (device, group))
    }
}

impl Checkpoint<PathBuf> {
    // Save once into an empty scratch directory owned by the supervisor.
    // The read end goes directly to the replacement process after reaping.
    pub(super) fn save_for_successor(
        directory: PathBuf,
        device: Device,
        group: MlsGroup,
        pipe: &mut impl Write,
    ) -> Result<(), RecoveryError> {
        if directory.parent() != Some(scratch().as_path())
            || directory.file_name().is_none()
            || std::fs::read_dir(&directory)
                .map_err(|_| StoreFailed)?
                .next()
                .is_some()
        {
            return Err(InvalidSnapshot);
        }
        let mut checkpoint = Self::empty(directory);
        checkpoint.persist(device, group, ())?;
        // No reader until this process exits. Keep the entire handoff at
        // 72 bytes regardless of path length; the host supplies the path.
        let (_, handoff) = checkpoint.transfer(pipe)?;
        pipe.write_all(&handoff.revision.to_be_bytes())
            .and_then(|()| pipe.write_all(&handoff.digest))
            .and_then(|()| pipe.flush())
            .map_err(|_| StoreFailed)
    }

    pub(super) fn from_predecessor(
        directory: PathBuf,
        pipe: &mut impl Read,
    ) -> Result<Self, RecoveryError> {
        let mut key = Zeroizing::new([0; 32]);
        let mut revision = [0; 8];
        let mut digest = [0; 32];
        pipe.read_exact(key.as_mut())
            .and_then(|()| pipe.read_exact(&mut revision))
            .and_then(|()| pipe.read_exact(&mut digest))
            .map_err(|_| MissingWitness)?;
        if pipe.read(&mut [0]).map_err(|_| StoreFailed)? != 0 {
            return Err(InvalidSnapshot);
        }
        Self::from_parent(
            Handoff {
                directory,
                revision: u64::from_be_bytes(revision),
                digest,
            },
            key,
        )
    }

    // A reopened handle still has no public save operation.
    pub(super) fn from_parent(
        handoff: Handoff,
        key: Zeroizing<[u8; 32]>,
    ) -> Result<Self, RecoveryError> {
        if handoff.directory.parent() != Some(scratch().as_path())
            || handoff.directory.file_name().is_none()
            || handoff.revision == 0
        {
            return Err(InvalidSnapshot);
        }
        Ok(Self {
            directory: handoff.directory,
            key,
            revision: handoff.revision,
            witness: Some(handoff.digest),
        })
    }
}

impl<D: AsRef<std::path::Path>> Checkpoint<D> {
    fn path(&self) -> PathBuf {
        self.directory.as_ref().join("device.sqlite")
    }

    pub(super) fn restore_with<S: serde::de::DeserializeOwned>(
        &mut self,
        expected_group: &GroupId,
        own: &CredentialWithKey,
        pins: &[&CredentialWithKey],
    ) -> Result<(Device, MlsGroup, S), RecoveryError> {
        let witness = self.witness.take().ok_or(MissingWitness)?;
        let store = Store::open_existing(&self.path(), *self.key).map_err(|_| StoreFailed)?;
        let (revision, bytes) = store
            .read()
            .map_err(|_| StoreFailed)?
            .ok_or(InvalidSnapshot)?;
        let bytes = Zeroizing::new(bytes);
        if revision != self.revision || fingerprint(&bytes) != witness {
            return Err(FreshnessMismatch);
        }
        let snapshot: Snapshot<Records, S> =
            serde_json::from_slice(&bytes).map_err(|_| InvalidSnapshot)?;
        if snapshot.version != 2 {
            return Err(InvalidSnapshot);
        }
        if snapshot.group_id != expected_group.as_slice() {
            return Err(WrongGroupOrEpoch);
        }
        let provider = OpenMlsRustCrypto::default();
        let storage = provider.storage();
        {
            let mut values = storage.values.write().map_err(|_| InvalidSnapshot)?;
            for (key, value) in snapshot.entries {
                if values.insert(key, value).is_some() {
                    return Err(InvalidSnapshot);
                }
            }
        }
        let group = MlsGroup::load(storage, expected_group)
            .map_err(|_| InvalidSnapshot)?
            .ok_or(InvalidSnapshot)?;
        if group.group_id() != expected_group || group.epoch().as_u64() != snapshot.cursor {
            return Err(WrongGroupOrEpoch);
        }
        check_state(&group, own)?;
        if !group
            .members()
            .all(|m| is_pinned(pins, &m.credential, &m.signature_key))
        {
            return Err(UnpinnedRoster);
        }
        let signer = SignatureKeyPair::read(
            storage,
            own.signature_key.as_slice(),
            SUITE.signature_algorithm(),
        )
        .ok_or(WrongDevice)?;
        if signer.public() != own.signature_key.as_slice()
            || signer.signature_scheme() != SUITE.signature_algorithm()
        {
            return Err(WrongDevice);
        }
        Ok((
            Device {
                provider,
                signer,
                credential: own.clone(),
            },
            group,
            snapshot.workspace,
        ))
    }
}

fn check_state(group: &MlsGroup, own: &CredentialWithKey) -> Result<(), RecoveryError> {
    if !group.is_active()
        || group.pending_commit().is_some()
        || group.pending_proposals().next().is_some()
    {
        return Err(InactiveOrPending);
    }
    let member = group.member_at(group.own_leaf_index()).ok_or(WrongDevice)?;
    if group.ciphersuite() != SUITE || !is_pinned(&[own], &member.credential, &member.signature_key)
    {
        return Err(WrongDevice);
    }
    Ok(())
}

#[test]
fn restart_preserves_send_and_receive_ratchets_and_rejects_same_epoch_restore() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let (mut a, mut b, mut c) = three_member_group(&alice, &bob, &carol);
    let own = alice.credential.clone();
    let pins = [&own, &bob.credential, &carol.credential];
    let id = a.group_id().clone();
    let mut checkpoint = Checkpoint::new();
    let sent = alice.send(&mut a, b"first");
    bob.receive(&mut b, &sent, &alice, b"first");
    let incoming = carol.send(&mut c, b"once");
    alice.receive(&mut a, &incoming, &carol, b"once");
    checkpoint.save(alice, a).unwrap();
    let previous = std::fs::read(checkpoint.path()).unwrap();

    let (alice, mut a) = checkpoint.restore(&id, &own, &pins).unwrap();
    assert!(matches!(
        checkpoint.restore(&id, &own, &pins),
        Err(MissingWitness)
    ));
    assert_eq!(
        alice.open_application(&mut a, &incoming, &carol.credential),
        Err(Rejection::InvalidMessage)
    );
    let next = alice.send(&mut a, b"second");
    bob.receive(&mut b, &next, &alice, b"second");
    checkpoint.save(alice, a).unwrap();
    std::fs::write(checkpoint.path(), previous).unwrap();
    assert!(matches!(
        checkpoint.restore(&id, &own, &pins),
        Err(FreshnessMismatch)
    ));
}

fn saved_creator() -> (Checkpoint, GroupId, [CredentialWithKey; 3]) {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let (group, _, _) = three_member_group(&alice, &bob, &carol);
    let id = group.group_id().clone();
    let pins = [alice.credential.clone(), bob.credential, carol.credential];
    let mut checkpoint = Checkpoint::new();
    checkpoint.save(alice, group).unwrap();
    (checkpoint, id, pins)
}

#[test]
fn recovery_requires_the_original_group_device_and_independent_roster_pins() {
    let (mut checkpoint, _, [a, b, c]) = saved_creator();
    let other = GroupId::from_slice(b"unrelated");
    assert!(matches!(
        checkpoint.restore(&other, &a, &[&a, &b, &c]),
        Err(WrongGroupOrEpoch)
    ));

    let (mut checkpoint, id, [a, b, c]) = saved_creator();
    assert!(matches!(
        checkpoint.restore(&id, &b, &[&a, &b, &c]),
        Err(WrongDevice)
    ));

    let (mut checkpoint, id, [a, b, _]) = saved_creator();
    let changed = Device::new("carol");
    assert!(matches!(
        checkpoint.restore(&id, &a, &[&a, &b, &changed.credential]),
        Err(UnpinnedRoster)
    ));
}

#[test]
fn missing_database_wrong_key_or_divergent_witness_stops_recovery() {
    let (mut checkpoint, id, [a, b, c]) = saved_creator();
    std::fs::remove_file(checkpoint.path()).unwrap();
    assert!(matches!(
        checkpoint.restore(&id, &a, &[&a, &b, &c]),
        Err(StoreFailed)
    ));
    assert!(!checkpoint.path().exists());

    let (mut checkpoint, id, [a, b, c]) = saved_creator();
    checkpoint.key[0] ^= 1;
    assert!(matches!(
        checkpoint.restore(&id, &a, &[&a, &b, &c]),
        Err(StoreFailed)
    ));

    let (mut checkpoint, id, [a, b, c]) = saved_creator();
    checkpoint.witness = Some(fingerprint(b"different checkpoint"));
    assert!(matches!(
        checkpoint.restore(&id, &a, &[&a, &b, &c]),
        Err(FreshnessMismatch)
    ));
}

#[test]
fn even_an_authenticated_checkpoint_must_match_the_loaded_epoch() {
    let (mut checkpoint, id, [a, b, c]) = saved_creator();
    // Simulate a buggy trusted writer advancing the cursor without the MLS state.
    let mut store = Store::open_existing(&checkpoint.path(), *checkpoint.key).unwrap();
    let (revision, bytes) = store.read().unwrap().unwrap();
    let bytes = Zeroizing::new(bytes);
    let mut snapshot: Snapshot<Records> = serde_json::from_slice(&bytes).unwrap();
    snapshot.cursor += 1;
    let inconsistent = Zeroizing::new(serde_json::to_vec(&snapshot).unwrap());
    checkpoint.revision = store.commit(revision, &inconsistent).unwrap();
    checkpoint.witness = Some(fingerprint(&inconsistent));
    drop(store);
    assert!(matches!(
        checkpoint.restore(&id, &a, &[&a, &b, &c]),
        Err(WrongGroupOrEpoch)
    ));
}

#[test]
fn checkpoint_refuses_pending_and_removed_members() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let (mut a, mut b, mut c) = three_member_group(&alice, &bob, &carol);
    b.self_update(&bob.provider, &bob.signer, LeafNodeParameters::default())
        .unwrap();
    let mut checkpoint = Checkpoint::new();
    assert_eq!(checkpoint.save(bob, b), Err(InactiveOrPending));
    let (remove, _, _) = c
        .remove_members(&carol.provider, &carol.signer, &[a.own_leaf_index()])
        .unwrap();
    c.merge_pending_commit(&carol.provider).unwrap();
    alice
        .apply_commit(&mut a, &remove.to_bytes().unwrap(), &[&carol.credential])
        .unwrap();
    assert_eq!(checkpoint.save(alice, a), Err(InactiveOrPending));
    assert!(!checkpoint.path().exists());
}
