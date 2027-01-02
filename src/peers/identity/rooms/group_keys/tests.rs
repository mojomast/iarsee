//! Disposable MLS files and in-memory credentials only. Exercise storage
//! below the native dispatch boundary; no OS credential or operator calls.
use super::*;
use crate::peers::identity::tests::FakeVault;
use irc_mls_feasibility::membership::{Head, Roster};
use irc_mls_feasibility::ordering::View;

fn material(device: &Device, group: Group) -> Material {
    Material {
        key: random().unwrap(),
        reference: Reference {
            version: 1,
            owner: [1; 32],
            device: device.fingerprint(),
            group,
            operator: [2; 32],
            locator: *random().unwrap(),
            marked_revision: 4,
            members: vec![
                (
                    b"creator".to_vec(),
                    [3; 32],
                    device.fingerprint(),
                    Role::Admin,
                ),
                (b"recipient".to_vec(), [4; 32], [5; 32], Role::Member),
            ],
        },
    }
}

#[test]
fn exclusive_claim_and_interrupted_reservation_are_never_adopted() {
    let root = tempfile::tempdir().unwrap();
    let v = FakeVault::default();
    let group = [10; 32];
    let slot = Slot::new(root.path(), group).unwrap();
    let device = Device::generate().unwrap();
    let keys = material(&device, group);
    assert!(matches!(slot.read(&v, ACTIVE), Err(Failure::Missing)));
    slot.claim(&v).unwrap();
    let restarted = Slot::new(root.path(), group).unwrap();
    assert_eq!(restarted.claim(&v), Err(Failure::Occupied));
    assert!(matches!(restarted.read(&v, ACTIVE), Err(Failure::Changed)));
    slot.reserve(&v, &keys).unwrap();
    assert_eq!(restarted.reserve(&v, &keys), Err(Failure::Occupied));
    assert!(matches!(restarted.read(&v, ACTIVE), Err(Failure::Changed)));
    let mut wrong = material(&device, group);
    wrong.reference.locator = keys.reference.locator;
    assert_eq!(slot.activate(&v, &wrong), Err(Failure::Changed));
    slot.verify(&v, RESERVED, &keys).unwrap();
    v.set_unavailable(true);
    assert!(matches!(slot.read(&v, RESERVED), Err(Failure::Locked)));
    v.set_unavailable(false);
    v.forget(&slot.profile).unwrap();
    assert!(matches!(slot.read(&v, ACTIVE), Err(Failure::Changed)));
    assert_eq!(slot.claim(&v), Err(Failure::Occupied));
    assert_eq!(slot.reserve(&v, &keys), Err(Failure::Occupied));
}

#[test]
fn authenticated_phase_and_pinned_assignments_survive_reopen_but_not_rollback() {
    let root = tempfile::tempdir().unwrap();
    let v = FakeVault::default();
    let device = Device::generate().unwrap();
    let group = [11; 32];
    let keys = material(&device, group);
    let slot = Slot::new(root.path(), group).unwrap();
    slot.claim(&v).unwrap();
    slot.reserve(&v, &keys).unwrap();
    let entry = v.load(&slot.profile).unwrap();
    assert!(entry[..32] != keys.key[..]);
    let path = slot.path().unwrap();
    let reserved = fs::read(&path).unwrap();
    assert!(!reserved.windows(32).any(|window| window == &keys.key[..]));
    slot.activate(&v, &keys).unwrap();
    assert!(slot.activate(&v, &keys).is_err());
    let reopened = Slot::new(root.path(), group).unwrap();
    let saved = reopened.read(&v, ACTIVE).unwrap();
    let (plan, pin, _) = saved.binding([1; 32], &device, group).unwrap();
    assert!(plan == keys.reference.assignments().unwrap());
    assert!(pin == plan.members()[0].pin);
    assert!(saved.key == keys.key);
    assert!(saved.binding([8; 32], &device, group).is_err());
    assert!(saved.binding([1; 32], &device, [12; 32]).is_err());
    assert!(
        saved
            .binding([1; 32], &Device::generate().unwrap(), group)
            .is_err()
    );
    fs::write(path, reserved).unwrap();
    assert!(matches!(reopened.read(&v, ACTIVE), Err(Failure::Changed)));
}

#[test]
fn only_the_exact_ordered_first_epoch_at_the_next_revision_can_activate() {
    let device = Device::generate().unwrap();
    let group = [12; 32];
    let keys = material(&device, group);
    let (plan, local, _) = keys.binding([1; 32], &device, group).unwrap();
    let auth = [6; 32];
    let roster = Roster::new(
        &group,
        1,
        &auth,
        plan.members().iter().map(|m| m.pin.clone()),
    )
    .unwrap();
    let head = Head::from_roster(&roster, 0);
    let roles: Vec<_> = plan
        .members()
        .iter()
        .map(|m| (m.pin.clone(), m.role))
        .collect();
    let make = |roles: &[(Pin, Role)], revision| {
        Anchor::initial(
            &device,
            plan.operator(),
            &local,
            View::initial(&head, roles).unwrap(),
            auth,
            1,
            revision,
        )
        .unwrap()
    };
    assert!(keys.reference.matches_initial(&plan, &make(&roles, 5)));
    assert!(!keys.reference.matches_initial(&plan, &make(&roles, 4)));
    assert!(!keys.reference.matches_initial(&plan, &make(&roles, 6)));
    let mut reordered = roles.clone();
    reordered.reverse();
    assert!(!keys.reference.matches_initial(&plan, &make(&reordered, 5)));
    let mut promoted = roles;
    promoted[1].1 = Role::Admin;
    assert!(!keys.reference.matches_initial(&plan, &make(&promoted, 5)));
}

#[test]
fn creator_and_recipient_use_different_database_keys_and_unready_witnesses() {
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let devices = [Device::generate().unwrap(), Device::generate().unwrap()];
    let keys = [random().unwrap(), random().unwrap()];
    let locators = [*random().unwrap(), *random().unwrap()];
    let path = |i: usize| database(roots[i].path(), &locators[i]);
    let creator = Creator::begin(&path(0), *keys[0], &devices[0], b"creator").unwrap();
    let recipient = Recipient::begin(
        &path(1),
        *keys[1],
        &devices[1],
        b"recipient",
        creator.group(),
    )
    .unwrap();
    let members = [
        Member {
            pin: creator.pin().clone(),
            device: devices[0].fingerprint(),
            role: Role::Admin,
        },
        Member {
            pin: recipient.pin().clone(),
            device: devices[1].fingerprint(),
            role: Role::Member,
        },
    ];
    let plan = Assignments::new(creator.group(), [7; 32], &members).unwrap();
    assert!(keys[0] != keys[1]);
    for i in 0..2 {
        let v = FakeVault::default();
        let slot = Slot::new(roots[i].path(), creator.group()).unwrap();
        slot.claim(&v).unwrap();
        let mut setup = Setup {
            slot,
            owner: [1; 32],
            device: devices[i].clone(),
            group: creator.group(),
            local: members[i].pin.clone(),
            creator: i == 0,
            locator: locators[i],
            key: keys[i].clone(),
            phase: Phase::Fresh,
        };
        assert!(setup.load().is_err());
        assert!(setup.prepare(&plan, &members[1 - i].pin, 2).is_err());
        assert!(setup.prepare(&plan, &setup.local, 3).is_err());
        assert!(verify_database(&path(i), &keys[1 - i], 2).is_err());
        let material = setup.prepare(&plan, &setup.local, 2).unwrap();
        setup.slot.reserve(&v, &material).unwrap();
        setup.phase = Phase::Reserved(material);
        assert!(setup.load().is_err());
        assert!(setup.finish().is_err());
    }
}
