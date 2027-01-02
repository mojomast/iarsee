//! Real MLS groups and disposable encrypted stores. No sockets. Inject the
//! observation at the private post-TLS check, never via the production API.
use super::*;
use crate::recovery::{self, Recovery};
use iarsee_private_store::Store;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::random::OpenMlsRand;
use std::path::PathBuf;

struct DeviceSlot {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    device: Device,
}

impl DeviceSlot {
    fn new(dir: &Path, name: &str) -> Self {
        Self {
            path: dir.join(name),
            key: Zeroizing::new(RustCrypto::default().random_array().unwrap()),
            device: Device::generate().unwrap(),
        }
    }

    fn member(&self, pin: &Pin, role: Role) -> Member {
        Member {
            pin: pin.clone(),
            device: self.device.fingerprint(),
            role,
        }
    }
}

struct Reviews {
    plan: Assignments,
    approval: Option<OperatorApproval>,
    receipts: Vec<Acceptance>,
}

impl Review for Reviews {
    fn assignments(&mut self, group: Group, local: &Pin) -> Option<Assignments> {
        (group == self.plan.group && self.plan.members.iter().any(|m| &m.pin == local))
            .then(|| self.plan.clone())
    }

    fn operator_approval(&mut self, group: Group, _: &Pin) -> Option<OperatorApproval> {
        assert!(group == self.plan.group);
        let a = self.approval.as_ref()?;
        Some(OperatorApproval {
            assignments: a.assignments.clone(),
            view: a.view.clone(),
            minimum_generation: a.minimum_generation,
        })
    }

    fn acceptance(&mut self, group: Group, peer: Fingerprint) -> Option<Acceptance> {
        assert!(group == self.plan.group);
        let a = self.receipts.iter().find(|r| r.from == peer)?;
        Some(Acceptance {
            from: a.from,
            assignments: a.assignments.clone(),
            view: a.view.clone(),
            welcome: a.welcome.clone(),
        })
    }

    fn preserve_floor(
        &mut self,
        group: Group,
        operator: Fingerprint,
        generation: u64,
    ) -> Result<(), Error> {
        assert!(group == self.plan.group && operator == self.plan.operator);
        let a = self.approval.as_mut().unwrap();
        assert!(generation >= a.minimum_generation);
        a.minimum_generation = generation;
        Ok(())
    }
}

#[derive(Default)]
struct Keeper {
    anchor: Option<Anchor>,
    reserved: Option<u64>,
}

impl Witness for Keeper {
    fn load(&self) -> Result<Anchor, recovery::Error> {
        self.anchor.clone().ok_or(recovery::Error::Witness)
    }
    fn replace(&mut self, _: &Anchor, _: &Anchor) -> Result<(), recovery::Error> {
        panic!("setup cannot replace a witness")
    }
}

impl Custody for Keeper {
    fn reserve(&mut self, _: &Assignments, _: &Pin, marked_revision: u64) -> Result<(), Error> {
        if self.reserved.is_some() || self.anchor.is_some() {
            return Err(Error::Uncertain);
        }
        self.reserved = Some(marked_revision);
        Ok(())
    }

    fn initialize(
        &mut self,
        plan: &Assignments,
        local: &Pin,
        anchor: &Anchor,
    ) -> Result<(), Error> {
        if self.anchor.is_some() || self.reserved != anchor.revision().checked_sub(1) {
            return Err(Error::Uncertain);
        }
        assert!(anchor.view().group_id() == plan.group && anchor.view().role(local).is_some());
        self.anchor = Some(anchor.clone());
        self.reserved = None;
        Ok(())
    }
}

struct Setup {
    slots: Vec<DeviceSlot>,
    creator: Creator,
    recipients: Vec<Recipient>,
    operator: DeviceSlot,
    reviews: Reviews,
    _dir: tempfile::TempDir,
}

fn setup(count: usize) -> Setup {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let slots: Vec<_> = (0..count)
        .map(|i| DeviceSlot::new(dir.path(), &i.to_string()))
        .collect();
    let a = &slots[0];
    let creator = Creator::begin(&a.path, *a.key, &a.device, b"creator").unwrap();
    let mut members = vec![a.member(creator.pin(), Role::Admin)];
    let mut recipients = vec![];
    for (i, slot) in slots.iter().enumerate().skip(1) {
        let r = Recipient::begin(
            &slot.path,
            *slot.key,
            &slot.device,
            &[i as u8],
            creator.group(),
        )
        .unwrap();
        members.push(slot.member(r.pin(), Role::Member));
        recipients.push(r);
    }
    let operator = DeviceSlot::new(dir.path(), "operator");
    let plan = Assignments::new(creator.group(), operator.device.fingerprint(), &members).unwrap();
    let reviews = Reviews {
        plan,
        approval: None,
        receipts: vec![],
    };
    Setup {
        slots,
        creator,
        recipients,
        operator,
        reviews,
        _dir: dir,
    }
}

fn observation(stage: &Staged, generation: u64) -> Observation {
    Observation {
        current: stage.view().clone(),
        suffix: vec![],
        outcome: Outcome::Observed,
        generation,
        checkpoint: None,
    }
}

fn approve(stage: Staged, slot: &DeviceSlot, host: &mut Reviews) -> Pending {
    let floor = stage.approval(&slot.device, host, 0).unwrap();
    let live = observation(&stage, floor);
    let generation = stage
        .check_observation(&slot.device, host, floor, live)
        .unwrap();
    stage.authorized(generation).unwrap()
}

fn staged(count: usize) -> (tempfile::TempDir, Vec<DeviceSlot>, Reviews, Vec<Pending>) {
    let Setup {
        slots,
        creator,
        recipients,
        operator,
        mut reviews,
        _dir,
    } = setup(count);
    let inputs: Vec<_> = recipients
        .iter()
        .zip(&slots[1..])
        .map(|(r, s)| Package {
            from: s.device.fingerprint(),
            bytes: r.key_package(),
        })
        .collect();
    let created = creator.prepare(&mut reviews, &inputs).unwrap();
    assert_eq!(
        created.approval(&slots[0].device, &mut reviews, 0),
        Err(Error::Unapproved)
    );
    let service = ordering::Operator::provision(
        Store::open(&operator.path, *operator.key).unwrap(),
        &operator.device,
        created.view().clone(),
        &reviews.plan.directory(),
    )
    .unwrap();
    reviews.approval = Some(OperatorApproval {
        assignments: reviews.plan.clone(),
        view: created.view().clone(),
        minimum_generation: service.generation(),
    });
    let creator = approve(created, &slots[0], &mut reviews);
    let mut all = vec![creator];
    for (recipient, slot) in recipients.into_iter().zip(&slots[1..]) {
        let joined = recipient
            .prepare(
                &mut reviews,
                slots[0].device.fingerprint(),
                all[0].welcome(),
            )
            .unwrap();
        assert!(joined.head == all[0].staged.head);
        all.push(approve(joined, slot, &mut reviews));
    }
    for (pending, slot) in all.iter().zip(&slots) {
        reviews.receipts.push(Acceptance {
            from: slot.device.fingerprint(),
            assignments: pending.assignments().clone(),
            view: pending.view().clone(),
            welcome: Zeroizing::new(pending.welcome().to_vec()),
        });
    }
    (_dir, slots, reviews, all)
}

#[test]
fn two_and_three_member_vaults_install_and_reopen() {
    for n in [2, 3] {
        let (_dir, slots, mut reviews, all) = staged(n);
        for (pending, slot) in all.into_iter().zip(&slots) {
            let mut keeper = Keeper::default();
            let live = observation(&pending.staged, 2);
            let generation = pending
                .staged
                .check_observation(&slot.device, &mut reviews, pending.generation, live)
                .unwrap();
            let anchor = pending
                .finish(&slot.device, &mut reviews, generation, &mut keeper)
                .unwrap();
            assert!(keeper.load().unwrap() == anchor);
            assert_eq!(anchor.view().revision(), 0);
            assert_eq!(anchor.view().epoch(), 1);
            assert_eq!(anchor.generation(), 2);
            assert!(!anchor.awaiting_registration());
            let _attempt =
                Recovery::open_existing(&slot.path, *slot.key, &slot.device, &mut keeper).unwrap();
        }
    }
}

#[test]
fn creator_rejects_crossed_packages_and_duplicate_pairings() {
    let Setup {
        slots,
        creator,
        recipients,
        mut reviews,
        _dir,
        ..
    } = setup(3);
    let mut bad = reviews.plan.members.clone();
    bad[2].device = bad[1].device;
    assert!(Assignments::new(creator.group(), reviews.plan.operator, &bad).is_err());
    assert!(
        Assignments::new(
            creator.group(),
            slots[0].device.fingerprint(),
            &reviews.plan.members
        )
        .is_err()
    );
    let crossed = [
        Package {
            from: slots[1].device.fingerprint(),
            bytes: recipients[1].key_package(),
        },
        Package {
            from: slots[2].device.fingerprint(),
            bytes: recipients[0].key_package(),
        },
    ];
    assert!(matches!(
        creator.prepare(&mut reviews, &crossed),
        Err(Error::InvalidPackage)
    ));
    assert!(Creator::begin(&slots[0].path, *slots[0].key, &slots[0].device, b"creator").is_err());
}

#[test]
fn welcome_requires_exact_framing_and_authenticated_creator() {
    let Setup {
        slots,
        creator,
        recipients,
        mut reviews,
        _dir,
        ..
    } = setup(3);
    let inputs: Vec<_> = recipients
        .iter()
        .zip(&slots[1..])
        .map(|(r, s)| Package {
            from: s.device.fingerprint(),
            bytes: r.key_package(),
        })
        .collect();
    let mut created = creator.prepare(&mut reviews, &inputs).unwrap();
    let mut guests = recipients.into_iter();
    let wrong = guests.next().unwrap().prepare(
        &mut reviews,
        slots[2].device.fingerprint(),
        &created.welcome,
    );
    assert!(matches!(wrong, Err(Error::WrongDevice)));
    created.welcome.push(0);
    let trailing = guests.next().unwrap().prepare(
        &mut reviews,
        slots[0].device.fingerprint(),
        &created.welcome,
    );
    assert!(matches!(trailing, Err(Error::InvalidWelcome)));
}

#[test]
fn conflicting_operator_or_prior_registration_stops_setup() {
    let (_dir, slots, mut host, all) = staged(2);
    let stage = &all[0].staged;
    assert_eq!(
        stage.approval(&slots[1].device, &mut host, 1),
        Err(Error::WrongDevice)
    );
    let mut registered = observation(stage, 4);
    registered.checkpoint = Some((1, 0));
    assert_eq!(
        stage.check_observation(&slots[0].device, &mut host, 1, registered),
        Err(Error::Unapproved)
    );
    assert_eq!(stage.approval(&slots[0].device, &mut host, 1), Ok(4));
    let stale = observation(stage, 3);
    assert_eq!(
        stage.check_observation(&slots[0].device, &mut host, 4, stale),
        Err(Error::Unapproved)
    );
    host.approval.as_mut().unwrap().assignments.members[1].role = Role::Admin;
    assert_eq!(
        stage.approval(&slots[0].device, &mut host, 4),
        Err(Error::Unapproved)
    );
}

#[test]
fn partial_or_divergent_acknowledgements_do_not_clear_marker() {
    let (_dir, slots, mut host, mut all) = staged(3);
    let mut keeper = Keeper::default();
    let final_peer = host.receipts.pop().unwrap();
    let pending = all.remove(0);
    let revision = pending.staged.local.vault.revision();
    assert!(matches!(
        pending.finish(&slots[0].device, &mut host, 1, &mut keeper),
        Err(Error::Unapproved)
    ));
    assert!(keeper.anchor.is_none() && keeper.reserved.is_none());
    let mut vault = Vault::open_existing(&slots[0].path, *slots[0].key, revision).unwrap();
    assert_eq!(
        vault.transact::<()>(|_, app| {
            assert!(!app.get().is_empty());
            Err(durable::Error::Aborted)
        }),
        Err(durable::Error::Aborted)
    );
    host.receipts.push(final_peer);
    host.receipts[0].welcome[0] ^= 1;
    assert!(matches!(
        all.remove(0)
            .finish(&slots[1].device, &mut host, 1, &mut keeper),
        Err(Error::Unapproved)
    ));
    assert!(keeper.anchor.is_none() && keeper.reserved.is_none());
}

#[test]
fn occupied_custody_and_concurrent_vault_writes_cannot_install() {
    let (_dir, slots, mut host, mut all) = staged(2);
    let creator = all.remove(0);
    let revision = creator.staged.local.vault.revision();
    let mut occupied = Keeper {
        anchor: None,
        reserved: Some(revision),
    };
    assert!(matches!(
        creator.finish(&slots[0].device, &mut host, 1, &mut occupied),
        Err(Error::Uncertain)
    ));
    // Refusal before the last commit keeps the creator's marked revision.
    Vault::open_existing(&slots[0].path, *slots[0].key, revision).unwrap();
    assert!(occupied.load().is_err());

    let recipient = all.remove(0);
    let revision = recipient.staged.local.vault.revision();
    let mut rival = Vault::open_existing(&slots[1].path, *slots[1].key, revision).unwrap();
    rival.transact(|_, _| Ok(())).unwrap();
    let mut blocked = Keeper::default();
    assert!(matches!(
        recipient.finish(&slots[1].device, &mut host, 1, &mut blocked),
        Err(Error::Uncertain)
    ));
    assert_eq!(blocked.reserved, Some(revision));
    assert!(blocked.load().is_err());
}
