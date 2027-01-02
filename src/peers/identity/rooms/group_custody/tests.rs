use super::*;
use crate::peers::identity::tests::FakeVault;
use irc_mls_feasibility::membership::Role;
use std::sync::Arc;

struct Fixture {
    root: tempfile::TempDir,
    vault: Arc<FakeVault>,
    device: Device,
    binding: Binding,
    initial: Anchor,
}

impl Fixture {
    fn new() -> Self {
        let device = Device::generate().unwrap();
        let local = Pin::new(b"one", &[1; 32]).unwrap();
        let peer = Pin::new(b"two", &[2; 32]).unwrap();
        let group = [3; 32];
        let operator = [4; 32];
        let auth = [5; 32];
        let binding = Binding::new([6; 32], &device, operator, group, &local).unwrap();
        let roster = Roster::new(&group, 1, &auth, [local.clone(), peer.clone()]).unwrap();
        let view = View::initial(
            &Head::from_roster(&roster, 0),
            &[(local.clone(), Role::Admin), (peer, Role::Member)],
        )
        .unwrap();
        let initial = Anchor::initial(&device, operator, &local, view, auth, 1, 7).unwrap();
        Self {
            root: tempfile::tempdir().unwrap(),
            vault: Arc::default(),
            device,
            binding,
            initial,
        }
    }

    fn acquire(&self, binding: Binding, initial: Option<&Anchor>) -> Result<Lease, Failure> {
        Lease::acquire(
            self.root.path(),
            binding,
            initial,
            Backend::Mock(self.vault.clone()),
        )
    }

    fn install(&self) -> Result<Lease, Failure> {
        self.acquire(self.binding.clone(), Some(&self.initial))
    }

    fn open(&self) -> Result<Lease, Failure> {
        self.acquire(self.binding.clone(), None)
    }
}

// Synthetic local transitions only. No MLS operator, transport or native vault.
fn changed(anchor: &Anchor, edit: impl FnOnce(&mut serde_json::Value)) -> Anchor {
    let mut value = serde_json::to_value(anchor).unwrap();
    edit(&mut value);
    serde_json::from_value(value).unwrap()
}

fn staged(anchor: &Anchor) -> Anchor {
    changed(anchor, |v| {
        v["revision"] = (anchor.revision() + 1).into();
        v["awaiting"] = true.into();
        v["seal"] = serde_json::to_value([7u8; 32]).unwrap();
    })
}

#[test]
fn exclusive_restart_preserves_the_whole_pending_then_confirmed_anchor() {
    let f = Fixture::new();
    assert!(matches!(f.open(), Err(Failure::Missing)));
    assert!(matches!(
        f.acquire(f.binding.clone(), Some(&staged(&f.initial))),
        Err(Failure::Changed)
    ));
    let mut lease = f.install().unwrap();
    assert!(matches!(f.open(), Err(Failure::Busy)));
    assert!(matches!(f.install(), Err(Failure::Occupied)));
    assert!(lease.bound(&f.initial, &f.device, &f.binding.local));
    let observed = changed(&f.initial, |v| v["generation"] = 2u64.into());
    lease.replace(&f.initial, &observed).unwrap();
    let pending = staged(&observed);
    lease.replace(&observed, &pending).unwrap();
    drop(lease);
    let mut reopened = f.open().unwrap();
    assert!(reopened.load().unwrap() == pending);
    let ready = changed(&pending, |v| {
        v["generation"] = 3u64.into();
        v["awaiting"] = false.into();
    });
    reopened.replace(&pending, &ready).unwrap();
    drop(reopened);
    assert!(f.open().unwrap().load().unwrap() == ready);
}

#[test]
fn recovery_opens_only_the_witness_revision_and_device_without_network() {
    use irc_mls_feasibility::recovery::Recovery;
    let f = Fixture::new();
    let path = f.root.path().join("mls.sqlite");
    let key = [42; 32];
    let vault = durable::Vault::create(&path, key).unwrap();
    let first = changed(&f.initial, |v| v["revision"] = vault.revision().into());
    let mut lease = f.acquire(f.binding.clone(), Some(&first)).unwrap();
    let wrong = Device::generate().unwrap();
    assert!(matches!(
        Recovery::open_existing(&path, key, &wrong, &mut lease),
        Err(Error::Witness)
    ));
    // Only exercise the local opening boundary, never stage or register.
    drop(Recovery::open_existing(&path, key, &f.device, &mut lease).unwrap());
    lease.replace(&first, &staged(&first)).unwrap();
    drop(lease);
    let mut reopened = f.open().unwrap();
    assert!(matches!(
        Recovery::open_existing(&path, key, &f.device, &mut reopened),
        Err(Error::Local(durable::Error::Stale))
    ));
}

#[test]
fn identity_operator_owner_and_group_cannot_be_substituted() {
    let f = Fixture::new();
    let lease = f.install().unwrap();
    let other = Device::generate().unwrap();
    let peer = Pin::new(b"two", &[2; 32]).unwrap();
    assert!(!lease.bound(&f.initial, &other, &f.binding.local));
    assert!(!lease.bound(&f.initial, &f.device, &peer));
    drop(lease);
    for wrong in [
        Binding {
            owner: [8; 32],
            ..f.binding.clone()
        },
        Binding {
            operator: [8; 32],
            ..f.binding.clone()
        },
        Binding {
            local: peer,
            ..f.binding.clone()
        },
        Binding {
            device: other.fingerprint(),
            ..f.binding.clone()
        },
    ] {
        assert!(matches!(f.acquire(wrong, None), Err(Failure::Changed)));
    }
    let other_group = Binding {
        group: [9; 32],
        ..f.binding.clone()
    };
    assert!(matches!(
        f.acquire(other_group.clone(), None),
        Err(Failure::Missing)
    ));
    assert!(matches!(
        f.acquire(other_group, Some(&f.initial)),
        Err(Failure::Changed)
    ));
    assert!(f.open().unwrap().load().unwrap() == f.initial);
}

#[test]
fn exact_cas_rejects_an_equal_revision_with_another_seal_or_authenticator() {
    let f = Fixture::new();
    let pending = staged(&f.initial);
    f.install().unwrap().replace(&f.initial, &pending).unwrap();
    for field in ["seal", "authenticator"] {
        let other = changed(&pending, |v| {
            v[field] = serde_json::to_value([9u8; 32]).unwrap()
        });
        let next = changed(&pending, |v| v["generation"] = 2u64.into());
        let mut lease = f.open().unwrap();
        assert_eq!(lease.replace_checked(&other, &next), Err(Failure::Changed));
        assert!(lease.load_checked().is_err());
    }
    assert!(f.open().unwrap().load().unwrap() == pending);
}

#[test]
fn locked_missing_and_interrupted_setup_cannot_reinitialize() {
    let f = Fixture::new();
    let lease = f.install().unwrap();
    f.vault.set_unavailable(true);
    assert!(matches!(lease.load_checked(), Err(Failure::Locked)));
    f.vault.set_unavailable(false);
    assert!(lease.load().is_err());
    f.vault.forget(&lease.slot.profile).unwrap();
    drop(lease);
    assert!(matches!(f.open(), Err(Failure::Changed)));
    assert!(matches!(f.install(), Err(Failure::Occupied)));
}

#[test]
fn either_side_of_the_commit_gap_stops_reopening() {
    for rollback in [false, true] {
        let f = Fixture::new();
        let mut lease = f.install().unwrap();
        let path = lease.slot.directory.join(DATABASE_NAME);
        let before = fs::read(&path).unwrap();
        let next = staged(&f.initial);
        if rollback {
            lease.replace(&f.initial, &next).unwrap();
            fs::write(path, before).unwrap();
        } else {
            // Crash after the encrypted database commit but before vault CAS.
            let (entry, mut record) = lease.current(f.vault.as_ref()).unwrap();
            record.serial += 1;
            record.anchor = next;
            lease.slot.write(&entry, &record).unwrap();
        }
        assert!(lease.load().is_err());
        drop(lease);
        assert!(matches!(f.open(), Err(Failure::Changed)));
        assert!(matches!(f.install(), Err(Failure::Occupied)));
    }
}
