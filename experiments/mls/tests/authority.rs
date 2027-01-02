//! Single-writer policy reopen with an explicitly supplied, still-current review.
//! The fixture retains it outside SQLite across a close/reopen. It cannot detect
//! joint rollback of the review and database or resume a live MLS device.
#![cfg(not(target_family = "wasm"))]

use iarsee_private_store::Store;
use irc_mls_feasibility::authority::{
    Current, Refusal, ReviewedAuthority, ReviewedRecord, Unconfirmed, reconcile_reviewed,
};
use irc_mls_feasibility::membership::{
    Error, Head, MAX_CHECKPOINT_BYTES, Membership, Pin, Role, Roster, VERSION,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{fs, num::NonZeroU64, path::Path};
use zeroize::Zeroizing;

const GROUP: &[u8] = b"reviewed room";
type Key = Zeroizing<[u8; 32]>;

fn new_key() -> Key {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(key.as_mut()).unwrap();
    key
}

fn pin(id: u8) -> Pin {
    Pin::new(&[id], &[id; 32]).unwrap()
}

// Stand-in for the separately verified active roster, never decoded from disk.
fn active() -> Roster {
    Roster::new(GROUP, 7, &[5; 32], [pin(1), pin(2)]).unwrap()
}

fn checkpoint(now: u64) -> Zeroizing<Vec<u8>> {
    let admins = [(pin(1), Role::Admin), (pin(2), Role::Admin)];
    let mut policy = Membership::new(VERSION, active(), &admins).unwrap();
    policy
        .set_role(&policy.head(), &pin(1), &pin(2), Role::Member)
        .unwrap();
    // Advance only the clock. Invitations themselves do not survive restart.
    policy
        .invite(&policy.head(), &pin(1), &pin(3), now, 100)
        .unwrap();
    Zeroizing::new(policy.encode_checkpoint(&active()).unwrap())
}

struct Review {
    // One dedicated store key per lineage, never selected by the file or path.
    key: Key,
    revision: NonZeroU64,
    exact: Zeroizing<Vec<u8>>,
    head: Head,
    local: Pin,
    approved: [(Pin, Role); 2],
}

impl Review {
    fn new() -> Self {
        Self {
            key: new_key(),
            revision: NonZeroU64::new(2).unwrap(),
            exact: checkpoint(20),
            head: Head::from_roster(&active(), 1),
            local: pin(2),
            approved: [(pin(1), Role::Admin), (pin(2), Role::Member)],
        }
    }
}

impl ReviewedAuthority for Review {
    fn reviewed(&mut self, group: &[u8], local: &Pin) -> Result<ReviewedRecord<'_>, Unconfirmed> {
        if group != self.head.group_id() || local != &self.local {
            return Err(Unconfirmed::Conflicting);
        }
        Ok(ReviewedRecord {
            current: Current {
                head: &self.head,
                local: &self.local,
                approved: &self.approved,
                record_revision: self.revision,
            },
            exact: &self.exact,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Store,
    Refused(Refusal),
}

fn reopen(
    path: &Path,
    review: Option<&mut Review>,
    group: &[u8],
    local: &Pin,
) -> Result<Membership, Stop> {
    let review = review.ok_or(Stop::Refused(Refusal::Authority(Unconfirmed::Unavailable)))?;
    let store = Store::open_existing(path, *review.key).map_err(|_| Stop::Store)?;
    let (revision, bytes) = store.read().map_err(|_| Stop::Store)?.ok_or(Stop::Store)?;
    let bytes = Zeroizing::new(bytes);
    reconcile_reviewed(review, group, local, active(), (revision, &bytes)).map_err(Stop::Refused)
}

fn scratch() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

fn write_reviewed(path: &Path, key: &Key) {
    let mut store = Store::open(path, **key).unwrap();
    assert_eq!(store.commit(0, &checkpoint(10)).unwrap(), 1);
    assert_eq!(store.commit(1, &checkpoint(20)).unwrap(), 2);
}

#[test]
fn reviewed_reopen_requires_the_intended_group_device_and_current_decision() {
    let dir = scratch();
    let path = dir.path().join("policy.sqlite");
    let mut review = Review::new();
    write_reviewed(&path, &review.key);
    let missing = Stop::Refused(Refusal::Authority(Unconfirmed::Unavailable));
    assert_eq!(reopen(&path, None, GROUP, &pin(2)).err(), Some(missing));
    for (group, local) in [(b"other".as_slice(), pin(2)), (GROUP, pin(1))] {
        assert_eq!(
            reopen(&path, Some(&mut review), group, &local).err(),
            Some(Stop::Refused(Refusal::Authority(Unconfirmed::Conflicting)))
        );
    }
    let mut restored = reopen(&path, Some(&mut review), GROUP, &pin(2)).unwrap();
    assert!(restored.head() == review.head);
    assert_eq!(restored.role(&pin(2)), Some(Role::Member));
    assert_eq!(
        restored
            .invite(&review.head, &pin(1), &pin(3), 19, 100)
            .err(),
        Some(Error::ClockRegressed)
    );
    drop(restored);
    review.head = Head::from_roster(&active(), 2);
    assert_eq!(
        reopen(&path, Some(&mut review), GROUP, &pin(2)).err(),
        Some(Stop::Refused(Refusal::Policy(Error::StaleHead)))
    );
}

#[test]
fn identical_bytes_cannot_replace_the_reviewed_revision_or_lineage() {
    let dir = scratch();
    let path = dir.path().join("policy.sqlite");
    let mut review = Review::new();
    let resume = |review: &mut Review| reopen(&path, Some(review), GROUP, &pin(2));
    assert_eq!(resume(&mut review).err(), Some(Stop::Store));
    assert!(!path.exists());
    // Both sides of an interrupted update: disk behind or ahead of review.
    for previous in 0..3 {
        let mut store = Store::open(&path, *review.key).unwrap();
        assert_eq!(store.commit(previous, &review.exact).unwrap(), previous + 1);
        drop(store);
        if previous == 1 {
            assert!(resume(&mut review).is_ok());
        } else {
            assert_eq!(
                resume(&mut review).err(),
                Some(Stop::Refused(Refusal::RecordMismatch))
            );
        }
    }
    fs::remove_file(&path).unwrap();
    let other = new_key();
    write_reviewed(&path, &other);
    assert_eq!(resume(&mut review).err(), Some(Stop::Store));
    // The replacement is valid under its own independently supplied key.
    review.key = other;
    assert!(resume(&mut review).is_ok());
}

#[test]
fn same_lineage_revision_head_and_roles_still_require_the_exact_reviewed_bytes() {
    let dir = scratch();
    let path = dir.path().join("policy.sqlite");
    let fork = dir.path().join("fork.sqlite");
    let mut review = Review::new();
    {
        let mut store = Store::open(&path, *review.key).unwrap();
        assert_eq!(store.commit(0, &checkpoint(10)).unwrap(), 1);
    }
    fs::copy(&path, &fork).unwrap();
    for (file, clock) in [(&path, 20), (&fork, 15)] {
        let mut store = Store::open_existing(file, *review.key).unwrap();
        assert_eq!(store.commit(1, &checkpoint(clock)).unwrap(), 2);
    }
    // Independent positive control: the other branch is valid in its own
    // right. Its review comes from the fixture, never from the rejected file.
    let mut alternative = Review {
        key: Zeroizing::new(*review.key),
        exact: checkpoint(15),
        ..Review::new()
    };
    assert!(reopen(&fork, Some(&mut alternative), GROUP, &pin(2)).is_ok());
    assert!(reopen(&path, Some(&mut review), GROUP, &pin(2)).is_ok());
    assert_eq!(
        reopen(&fork, Some(&mut review), GROUP, &pin(2)).err(),
        Some(Stop::Refused(Refusal::RecordMismatch))
    );
}

#[test]
fn bounds_both_inputs_before_comparison_and_validates_even_matching_bytes() {
    let mut review = Review::new();
    let valid = checkpoint(20);
    let oversized = Zeroizing::new(vec![0; MAX_CHECKPOINT_BYTES + 1]);
    let check = |review: &mut Review, bytes: &[u8]| {
        reconcile_reviewed(review, GROUP, &pin(2), active(), (2, bytes)).err()
    };
    let capacity = Some(Refusal::Policy(Error::Capacity));
    assert_eq!(check(&mut review, &oversized), capacity);
    review.exact = oversized;
    assert_eq!(check(&mut review, &valid), capacity);
    review.exact.truncate(MAX_CHECKPOINT_BYTES);
    assert_eq!(check(&mut review, &valid), Some(Refusal::RecordMismatch));
    review.exact.clear();
    assert_eq!(
        check(&mut review, &[]),
        Some(Refusal::Policy(Error::InvalidCheckpoint))
    );
}
