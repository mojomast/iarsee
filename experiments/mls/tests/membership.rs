//! Independent OpenMLS providers, synthetic pins and one in-process policy.
#![cfg(not(target_family = "wasm"))]

use iarsee_private_store::Store;
use irc_mls_feasibility::active::verified_roster;
use irc_mls_feasibility::membership::*;
use openmls::prelude::{self as mls, OpenMlsProvider, tls_codec::Deserialize as _};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

const SUITE: mls::Ciphersuite = mls::Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

struct Device {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    credential: mls::CredentialWithKey,
    pin: Pin,
}

impl Device {
    fn new(name: &str) -> Self {
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        // The operator records the pairing locally, before any MLS traffic.
        let pin = Pin::new(name.as_bytes(), &signer.to_public_vec()).unwrap();
        let credential = mls::CredentialWithKey {
            credential: mls::BasicCredential::new(name.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Self {
            provider: OpenMlsRustCrypto::default(),
            signer,
            credential,
            pin,
        }
    }

    fn package(&self, inviter: &Self) -> mls::KeyPackage {
        let bundle = mls::KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.credential.clone())
            .unwrap();
        let wire = mls::MlsMessageOut::from(bundle.key_package().clone())
            .to_bytes()
            .unwrap();
        let mls::MlsMessageBodyIn::KeyPackage(package) =
            mls::MlsMessageIn::tls_deserialize_exact(wire)
                .unwrap()
                .extract()
        else {
            panic!("expected KeyPackage")
        };
        let package = package
            .validate(inviter.provider.crypto(), mls::ProtocolVersion::Mls10)
            .unwrap();
        assert!(leaf_pin(package.leaf_node()) == self.pin);
        package
    }

    fn stage_welcome(&self, welcome: &mls::MlsMessageOut) -> mls::StagedWelcome {
        let mls::MlsMessageBodyIn::Welcome(welcome) =
            mls::MlsMessageIn::tls_deserialize_exact(welcome.to_bytes().unwrap())
                .unwrap()
                .extract()
        else {
            panic!("expected Welcome")
        };
        let config = mls::MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        mls::StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None).unwrap()
    }

    fn join(&self, welcome: &mls::MlsMessageOut, expected: &[&Pin]) -> mls::MlsGroup {
        let staged = self.stage_welcome(welcome);
        let pins: Vec<_> = staged
            .members()
            .map(|m| pin(&m.credential, &m.signature_key))
            .collect();
        assert_eq!(pins.len(), expected.len());
        assert!(expected.iter().all(|p| pins.contains(p)));
        staged.into_group(&self.provider).unwrap()
    }

    // Review the selected Add and the intended local device before installing
    // a group. A different approved leaf in the same Welcome cannot stand in.
    fn review(
        &self,
        staged: &mls::StagedWelcome,
        policy: &Membership,
        accepted: &mls::MlsGroup,
        intended: &Pin,
    ) -> Result<(), Error> {
        policy.check_roster(&roster(accepted))?;
        let admission = policy.history().back().ok_or(Error::ApprovalRequired)?;
        let head = policy.head();
        if admission.action != Action::Admitted || admission.revision != head.revision() {
            return Err(Error::StaleHead);
        }
        let local = staged
            .members()
            .find(|m| m.index == staged.own_leaf_index())
            .ok_or(Error::WrongDevice)?;
        if intended != &self.pin
            || intended != &admission.subject
            || pin(&local.credential, &local.signature_key) != *intended
            || leaf_pin(staged.welcome_sender().map_err(|_| Error::WrongDevice)?) != admission.actor
        {
            return Err(Error::WrongDevice);
        }
        let context = staged.group_context();
        if context.group_id() != accepted.group_id() || context.epoch() != accepted.epoch() {
            return Err(Error::WrongEpoch);
        }
        if !staged.members().eq(accepted.members()) {
            return Err(Error::WrongRoster);
        }
        Ok(())
    }
}

fn pin(credential: &mls::Credential, key: &[u8]) -> Pin {
    let basic = mls::BasicCredential::try_from(credential.clone()).unwrap();
    Pin::new(basic.identity(), key).unwrap()
}

fn leaf_pin(leaf: &mls::LeafNode) -> Pin {
    pin(leaf.credential(), leaf.signature_key().as_slice())
}

fn roster(group: &mls::MlsGroup) -> Roster {
    assert!(group.is_active());
    assert_eq!(group.ciphersuite(), SUITE);
    Roster::new(
        group.group_id().as_slice(),
        group.epoch().as_u64(),
        group.epoch_authenticator().as_slice(),
        group
            .members()
            .map(|m| pin(&m.credential, &m.signature_key)),
    )
    .unwrap()
}

fn bootstrap([alice, bob, carol]: [&Device; 3]) -> (Membership, [mls::MlsGroup; 3]) {
    let config = mls::MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut a = mls::MlsGroup::new(
        &alice.provider,
        &alice.signer,
        &config,
        alice.credential.clone(),
    )
    .unwrap();
    let (_, welcome, _) = a
        .add_members(
            &alice.provider,
            &alice.signer,
            &[bob.package(alice), carol.package(alice)],
        )
        .unwrap();
    a.merge_pending_commit(&alice.provider).unwrap();
    let pins = [&alice.pin, &bob.pin, &carol.pin];
    let b = bob.join(&welcome, &pins);
    let c = carol.join(&welcome, &pins);
    let policy = Membership::new(
        VERSION,
        roster(&a),
        &[
            (alice.pin.clone(), Role::Admin),
            (bob.pin.clone(), Role::Admin),
            (carol.pin.clone(), Role::Member),
        ],
    )
    .unwrap();
    policy.check_roster(&roster(&b)).unwrap();
    policy.check_roster(&roster(&c)).unwrap();
    (policy, [a, b, c])
}

fn decode(wire: &mls::MlsMessageOut) -> mls::ProtocolMessage {
    mls::MlsMessageIn::tls_deserialize_exact(wire.to_bytes().unwrap())
        .unwrap()
        .try_into_protocol_message()
        .unwrap()
}

fn process(
    reader: &Device,
    group: &mut mls::MlsGroup,
    wire: &mls::MlsMessageOut,
) -> mls::ProcessedMessage {
    let msg = decode(wire);
    assert_eq!(msg.group_id(), group.group_id());
    assert_eq!(msg.epoch(), group.epoch());
    let processed = group.process_message(&reader.provider, msg).unwrap();
    let mls::Sender::Member(index) = processed.sender() else {
        panic!("unexpected external sender")
    };
    let member = group.member_at(*index).unwrap();
    assert_eq!(processed.credential(), &member.credential);
    processed
}

fn sender(group: &mls::MlsGroup, sender: &mls::Sender) -> Pin {
    let mls::Sender::Member(index) = sender else {
        panic!("expected group member")
    };
    let m = group.member_at(*index).unwrap();
    pin(&m.credential, &m.signature_key)
}

// One trusted selection at a surviving receiver. Abort this fixture on
// unexpected MLS input. The local policy never parses a wire assertion.
fn select(
    policy: &mut Membership,
    base: &Head,
    reader: &Device,
    group: &mut mls::MlsGroup,
    wire: &mls::MlsMessageOut,
    invitation: Option<&Invitation>,
) -> Result<(), Error> {
    let source = roster(group);
    policy.check_roster(&source)?;
    let processed = process(reader, group, wire);
    let actor = sender(group, processed.sender());
    let origin = processed.sender().clone();
    let mls::ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
        panic!("expected Commit")
    };
    if staged.queued_proposals().count() != 1 {
        return Err(Error::InvalidChange);
    }
    if let Some(leaf) = staged.update_path_leaf_node() {
        assert!(leaf_pin(leaf) == actor);
    }
    let subject;
    let proposer;
    let change = if let Some(add) = staged.add_proposals().next() {
        assert_eq!(add.sender(), &origin);
        subject = leaf_pin(add.add_proposal().key_package().leaf_node());
        Change::Admit {
            invitation: invitation.ok_or(Error::ApprovalRequired)?,
            added: &subject,
        }
    } else {
        let remove = staged.remove_proposals().next().unwrap();
        subject = sender(
            group,
            &mls::Sender::Member(remove.remove_proposal().removed()),
        );
        proposer = sender(group, remove.sender());
        if remove.sender() == &origin {
            Change::Remove { removed: &subject }
        } else {
            Change::Leave {
                proposer: &proposer,
                removed: &subject,
            }
        }
    };
    // A removed receiver cannot attest to the successor epoch.
    let next_authenticator = staged
        .epoch_authenticator()
        .ok_or(Error::WrongEpoch)?
        .as_slice()
        .try_into()
        .unwrap();
    let pending = policy.authorize(
        &source,
        Commit {
            base,
            committer: &actor,
            change,
            next_authenticator,
        },
        10,
    )?;
    group
        .merge_staged_commit(&reader.provider, *staged)
        .unwrap();
    policy.accept(pending, roster(group), 10)
}

// MLS application traffic is group-wide. Check both local views and the
// authenticated original sender before handing plaintext to the test.
fn deliver(
    policy: &Membership,
    (author, sending): (&Device, &mut mls::MlsGroup),
    (reader, receiving): (&Device, &mut mls::MlsGroup),
    body: &[u8],
) -> Result<mls::MlsMessageOut, Error> {
    for (device, group) in [(author, &*sending), (reader, &*receiving)] {
        policy.check_roster(&roster(group))?;
        if sender(group, &mls::Sender::Member(group.own_leaf_index())) != device.pin {
            return Err(Error::WrongDevice);
        }
    }
    let wire = sending
        .create_message(&author.provider, &author.signer, body)
        .unwrap();
    let msg = process(reader, receiving, &wire);
    assert!(sender(receiving, msg.sender()) == author.pin);
    let mls::ProcessedMessageContent::ApplicationMessage(payload) = msg.into_content() else {
        panic!("expected application message")
    };
    assert_eq!(payload.into_bytes(), body);
    Ok(wire)
}

// Only the local policy restarts. MLS providers and the host's trusted
// inputs stay live; the encrypted store cannot establish freshness.
fn reopen_checkpoint(policy: Membership, current: &Roster) -> Zeroizing<Vec<u8>> {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&scratch).unwrap();
    let directory = tempfile::tempdir_in(scratch).unwrap();
    let path = directory.path().join("membership.db");
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(key.as_mut()).unwrap();
    {
        let bytes = Zeroizing::new(policy.encode_checkpoint(current).unwrap());
        let mut store = Store::open(&path, *key).unwrap();
        assert_eq!(store.commit(0, &bytes).unwrap(), 1);
    }
    drop(policy);

    let mut wrong = Zeroizing::new(*key);
    wrong[0] ^= 1;
    assert!(matches!(
        Store::open_existing(&path, *wrong),
        Err(iarsee_private_store::Error::AuthenticationFailed)
    ));
    let store = Store::open_existing(&path, *key).unwrap();
    let (revision, bytes) = store.read().unwrap().unwrap();
    let bytes = Zeroizing::new(bytes);
    assert_eq!(revision, 1);
    bytes
}

#[test]
fn ordered_member_self_update_survives_restart_and_admin_removal() {
    let [alice, bob, carol] = ["Alice", "Bob", "Carol"].map(Device::new);
    let (mut policy, [a, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let base = policy.head();
    policy
        .check_roster(&verified_roster(&b, &bob.pin).unwrap())
        .unwrap();
    let update = c
        .self_update(
            &carol.provider,
            &carol.signer,
            mls::LeafNodeParameters::default(),
        )
        .unwrap();
    // The fixture orders Carol's exact proposal-free Commit at this head.
    let msg = process(&bob, &mut b, update.commit());
    let actor = sender(&b, msg.sender());
    assert!(actor == carol.pin && policy.head() == base);
    let mls::ProcessedMessageContent::StagedCommitMessage(staged) = msg.into_content() else {
        panic!("expected self-update")
    };
    assert_eq!(staged.queued_proposals().count(), 0);
    assert!(leaf_pin(staged.update_path_leaf_node().unwrap()) == actor);
    let selected = staged.epoch_authenticator().unwrap().as_slice().to_vec();
    b.merge_staged_commit(&bob.provider, *staged).unwrap();
    assert!(b.epoch_authenticator().as_slice() == selected.as_slice());
    let next = verified_roster(&b, &bob.pin).unwrap();
    assert_eq!(policy.check_roster(&next), Err(Error::WrongEpoch));
    policy.advance_epoch(&base, &actor, next, 5).unwrap();
    c.merge_pending_commit(&carol.provider).unwrap();
    let expected = Head::from_roster(&verified_roster(&c, &carol.pin).unwrap(), 1);
    assert!(policy.head() == expected);
    assert_eq!(policy.check_roster(&roster(&a)), Err(Error::WrongEpoch));

    let saved = reopen_checkpoint(policy, &roster(&b));
    drop(b);
    let mut b = mls::MlsGroup::load(bob.provider.storage(), c.group_id())
        .unwrap()
        .unwrap();
    let approved = [
        (alice.pin.clone(), Role::Admin),
        (bob.pin.clone(), Role::Admin),
        (carol.pin.clone(), Role::Member),
    ];
    let mut policy = Membership::restore_checkpoint(
        &saved,
        verified_roster(&b, &bob.pin).unwrap(),
        &approved,
        &expected,
    )
    .unwrap();
    let event = &policy.history()[0];
    assert_eq!(event.action, Action::SelfUpdated);
    assert!(event.actor == carol.pin && event.subject == carol.pin);
    assert_eq!(event.previous_role, Some(Role::Member));
    assert_eq!(
        policy.set_role(&expected, &carol.pin, &carol.pin, Role::Admin),
        Err(Error::NotAdmin)
    );
    let (remove, _, _) = b
        .remove_members(&bob.provider, &bob.signer, &[a.own_leaf_index()])
        .unwrap();
    select(&mut policy, &expected, &carol, &mut c, &remove, None).unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();
    assert_eq!(policy.role(&alice.pin), None);
    assert_eq!(policy.head().revision(), 2);
    assert_eq!(policy.history()[1].action, Action::Removed);
    policy.encode_checkpoint(&roster(&b)).unwrap();
    deliver(&policy, (&carol, &mut c), (&bob, &mut b), b"resumed").unwrap();
}

#[test]
fn returning_creator_must_catch_up_to_send_and_keeps_the_current_role() {
    let [alice, bob, carol, dana] = ["Alice", "Bob", "Carol", "Dana"].map(Device::new);
    let (mut policy, [a, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let creator = alice.pin.clone();
    let offline = (alice, a);

    let offer = policy
        .invite(&policy.head(), &bob.pin, &dana.pin, 1, 20)
        .unwrap();
    policy.approve(&offer, &dana.pin, 2).unwrap();
    let (add, welcome, _) = b
        .add_members(&bob.provider, &bob.signer, &[dana.package(&bob)])
        .unwrap();
    select(
        &mut policy,
        offer.base(),
        &carol,
        &mut c,
        &add,
        Some(&offer),
    )
    .unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();

    let staged = dana.stage_welcome(&welcome);
    assert_eq!(
        dana.review(&staged, &policy, &c, &carol.pin),
        Err(Error::WrongDevice)
    );
    dana.review(&staged, &policy, &c, offer.candidate())
        .unwrap();
    let mut d = staged.into_group(&dana.provider).unwrap();
    // StagedWelcome exposes the context and members; check the actual epoch
    // authenticator immediately after installation, before exchanging data.
    policy.check_roster(&roster(&d)).unwrap();
    deliver(&policy, (&carol, &mut c), (&dana, &mut d), b"ready?").unwrap();
    deliver(&policy, (&dana, &mut d), (&carol, &mut c), b"ready").unwrap();

    // Bob changes Alice's authority between the two MLS commits. This
    // advances the policy revision without changing the admission epoch.
    policy
        .set_role(&policy.head(), &bob.pin, &creator, Role::Member)
        .unwrap();
    let base = policy.head();
    assert_eq!(base.epoch(), offer.base().epoch() + 1);
    let (remove, _, _) = b
        .remove_members(&bob.provider, &bob.signer, &[d.own_leaf_index()])
        .unwrap();
    select(&mut policy, &base, &carol, &mut c, &remove, None).unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();
    assert_eq!(policy.head().epoch(), base.epoch() + 1);

    // Even withholding the removal from Dana cannot give her the next
    // epoch. Feed OpenMLS the exact ciphertext a survivor just opened.
    let later = deliver(&policy, (&carol, &mut c), (&bob, &mut b), b"still here?").unwrap();
    assert_eq!(policy.check_roster(&roster(&d)), Err(Error::WrongEpoch));
    assert!(d.process_message(&dana.provider, decode(&later)).is_err());

    // The original and final pins match. Neither that old view nor the
    // intermediate view (which still includes Dana) may send. Replay only
    // the selected commits, checking each against its accepted MLS state.
    let (alice, mut a) = offline;
    assert_eq!(a.epoch().as_u64(), offer.base().epoch());
    for (wire, accepted) in [(&add, &d), (&remove, &c)] {
        assert_eq!(
            deliver(&policy, (&alice, &mut a), (&bob, &mut b), b"early").err(),
            Some(Error::WrongEpoch)
        );
        let msg = process(&alice, &mut a, wire);
        assert!(sender(&a, msg.sender()) == bob.pin);
        let mls::ProcessedMessageContent::StagedCommitMessage(commit) = msg.into_content() else {
            panic!("expected selected Commit")
        };
        assert!(
            commit.epoch_authenticator().unwrap().as_slice()
                == accepted.epoch_authenticator().as_slice()
        );
        a.merge_staged_commit(&alice.provider, *commit).unwrap();
        assert_eq!(a.epoch(), accepted.epoch());
        assert!(a.members().eq(accepted.members()));
    }
    for group in [&a, &b, &c] {
        policy.check_roster(&roster(group)).unwrap();
        assert!(group.pending_commit().is_none() && group.pending_proposals().next().is_none());
    }

    // The host reviewed three decisions: admission, demotion and removal.
    // Bob supplies the epoch; the approved roles are independent of the file.
    let expected = Head::from_roster(&roster(&b), 3);
    let approved = [
        (alice.pin.clone(), Role::Member),
        (bob.pin.clone(), Role::Admin),
        (carol.pin.clone(), Role::Member),
    ];
    let [erin, frank] = ["Erin", "Frank"].map(Device::new);
    let open = policy
        .invite(&expected, &bob.pin, &erin.pin, 11, 20)
        .unwrap();
    let accepted = policy
        .invite(&expected, &bob.pin, &frank.pin, 11, 20)
        .unwrap();
    policy.approve(&accepted, &frank.pin, 12).unwrap();
    let mut policy = {
        let bytes = reopen_checkpoint(policy, &roster(&c));
        let restore =
            |head: &Head| Membership::restore_checkpoint(&bytes, roster(&a), &approved, head);
        // Vary the MLS epoch and policy revision independently.
        for stale in [
            Head::from_roster(&roster(&d), expected.revision()),
            Head::from_roster(&roster(&b), base.revision()),
        ] {
            assert_eq!(restore(&stale).err(), Some(Error::StaleHead));
        }
        restore(&expected).unwrap()
    };
    assert!(policy.head() == expected);
    // Both offers are unexpired and still match the head. Reissuing the
    // same terms must neither revive the handles nor carry over consent.
    for old in [&open, &accepted] {
        let fresh = policy
            .invite(&expected, &bob.pin, old.candidate(), 13, 20)
            .unwrap();
        assert_eq!(
            policy.approve(old, old.candidate(), 13),
            Err(Error::InactiveInvitation)
        );
        policy.approve(&fresh, old.candidate(), 13).unwrap();
    }
    let demotion = &policy.history()[1];
    assert_eq!(demotion.action, Action::RoleChanged(Role::Member));
    assert!(demotion.actor == bob.pin && demotion.subject == alice.pin);
    let decision = policy.history().back().unwrap();
    assert_eq!(decision.action, Action::Removed);
    assert!(decision.actor == bob.pin && decision.subject == dana.pin);
    assert_eq!(policy.role(&dana.pin), None);
    assert_eq!(policy.role(&alice.pin), Some(Role::Member));
    assert_eq!(
        policy.set_role(&policy.head(), &alice.pin, &alice.pin, Role::Admin),
        Err(Error::NotAdmin)
    );
    let resumed = deliver(&policy, (&alice, &mut a), (&bob, &mut b), b"back").unwrap();
    assert!(d.process_message(&dana.provider, decode(&resumed)).is_err());

    let mls::ProcessedMessageContent::StagedCommitMessage(removal) =
        process(&dana, &mut d, &remove).into_content()
    else {
        panic!("missing removal")
    };
    d.merge_staged_commit(&dana.provider, *removal).unwrap();
    assert!(!d.is_active());
    assert!(
        d.create_message(&dana.provider, &dana.signer, b"removed")
            .is_err()
    );
    let reply = deliver(&policy, (&bob, &mut b), (&carol, &mut c), b"yes").unwrap();
    assert!(d.process_message(&dana.provider, decode(&reply)).is_err());
    deliver(&policy, (&carol, &mut c), (&alice, &mut a), b"welcome back").unwrap();
}

#[test]
fn one_approved_recipient_cannot_cover_a_bundled_add_or_its_traffic() {
    let [alice, bob, carol, dana, extra] =
        ["Alice", "Bob", "Carol", "Dana", "Extra"].map(Device::new);
    let (mut policy, [_, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let offer = policy
        .invite(&policy.head(), &bob.pin, &dana.pin, 1, 20)
        .unwrap();
    policy.approve(&offer, &dana.pin, 2).unwrap();
    let (add, _, _) = b
        .add_members(
            &bob.provider,
            &bob.signer,
            &[dana.package(&bob), extra.package(&bob)],
        )
        .unwrap();
    assert_eq!(
        select(
            &mut policy,
            offer.base(),
            &carol,
            &mut c,
            &add,
            Some(&offer)
        ),
        Err(Error::InvalidChange)
    );
    assert!(policy.head() == *offer.base());
    policy.check_roster(&roster(&c)).unwrap();

    // Fault injection: the committer installs its rejected branch locally.
    // Neither sending nor receiving on that branch passes the policy gate.
    b.merge_pending_commit(&bob.provider).unwrap();
    assert_eq!(
        deliver(&policy, (&bob, &mut b), (&carol, &mut c), b"fork").err(),
        Some(Error::WrongEpoch)
    );
    assert_eq!(
        deliver(&policy, (&carol, &mut c), (&bob, &mut b), b"private").err(),
        Some(Error::WrongEpoch)
    );
}

#[test]
fn approved_admission_then_creator_leaves_by_authenticated_proposal() {
    let [alice, bob, carol, dana] = ["Alice", "Bob", "Carol", "Dana"].map(Device::new);
    let (mut policy, [mut a, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let invitation = policy
        .invite(&policy.head(), &bob.pin, &dana.pin, 1, 20)
        .unwrap();
    policy.approve(&invitation, &dana.pin, 2).unwrap();
    let (add, welcome, _) = b
        .add_members(&bob.provider, &bob.signer, &[dana.package(&bob)])
        .unwrap();
    select(
        &mut policy,
        invitation.base(),
        &carol,
        &mut c,
        &add,
        Some(&invitation),
    )
    .unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();
    let mut d = dana.join(&welcome, &[&alice.pin, &bob.pin, &carol.pin, &dana.pin]);
    let mls::ProcessedMessageContent::StagedCommitMessage(add) =
        process(&alice, &mut a, &add).into_content()
    else {
        panic!("missing Add")
    };
    a.merge_staged_commit(&alice.provider, *add).unwrap();
    for group in [&a, &b, &d] {
        policy.check_roster(&roster(group)).unwrap();
    }
    assert_eq!(policy.role(&dana.pin), Some(Role::Member));
    assert_eq!(
        policy.approve(&invitation, &dana.pin, 10),
        Err(Error::StaleHead)
    );

    // Carol is a regular member. Alice signs her own Remove proposal;
    // Carol can commit it but cannot unilaterally remove Alice.
    let departure = policy.head();
    assert!(matches!(
        verified_roster(&b, &carol.pin),
        Err(Error::WrongDevice)
    ));
    let proposal = a.leave_group(&alice.provider, &alice.signer).unwrap();
    for (device, group) in [(&bob, &mut b), (&carol, &mut c), (&dana, &mut d)] {
        let msg = process(device, group, &proposal);
        assert!(sender(group, msg.sender()) == alice.pin);
        let mls::ProcessedMessageContent::ProposalMessage(proposal) = msg.into_content() else {
            panic!("missing proposal")
        };
        group
            .store_pending_proposal(device.provider.storage(), *proposal)
            .unwrap();
        assert!(matches!(
            verified_roster(group, &device.pin),
            Err(Error::InvalidChange)
        ));
    }
    let (leave, _, _) = c
        .commit_to_pending_proposals(&carol.provider, &carol.signer)
        .unwrap();
    assert!(matches!(
        verified_roster(&c, &carol.pin),
        Err(Error::InvalidChange)
    ));
    select(&mut policy, &departure, &bob, &mut b, &leave, None).unwrap();
    c.merge_pending_commit(&carol.provider).unwrap();
    let mls::ProcessedMessageContent::StagedCommitMessage(leave) =
        process(&dana, &mut d, &leave).into_content()
    else {
        panic!("missing departure")
    };
    d.merge_staged_commit(&dana.provider, *leave).unwrap();
    for (device, group) in [(&bob, &b), (&carol, &c), (&dana, &d)] {
        policy
            .check_roster(&verified_roster(group, &device.pin).unwrap())
            .unwrap();
    }
    assert_eq!(policy.role(&alice.pin), None);
    assert_eq!(policy.role(&bob.pin), Some(Role::Admin));
    assert_eq!(policy.history().back().unwrap().action, Action::Left);
    // Review before closing the policy store. The supervisor retains the
    // exact observation; the candidate bytes come from a separate reopen.
    use irc_mls_feasibility::active::reconcile_active;
    use irc_mls_feasibility::authority::{
        Current, Refusal, ReviewedAuthority, ReviewedRecord, Unconfirmed,
    };
    struct Review {
        head: Head,
        members: [(Pin, Role); 3],
        bytes: Zeroizing<Vec<u8>>,
    }
    impl ReviewedAuthority for Review {
        fn reviewed(
            &mut self,
            group: &[u8],
            local: &Pin,
        ) -> Result<ReviewedRecord<'_>, Unconfirmed> {
            if group != self.head.group_id() || local != &self.members[0].0 {
                return Err(Unconfirmed::Conflicting);
            }
            Ok(ReviewedRecord {
                current: Current {
                    head: &self.head,
                    approved: &self.members,
                    local: &self.members[0].0,
                    record_revision: 1.try_into().unwrap(),
                },
                exact: &self.bytes,
            })
        }
    }
    let mut review = Review {
        head: policy.head(),
        members: [
            (bob.pin.clone(), Role::Admin),
            (carol.pin.clone(), Role::Member),
            (dana.pin.clone(), Role::Member),
        ],
        bytes: Zeroizing::new(policy.encode_checkpoint(&roster(&b)).unwrap()),
    };
    let saved = reopen_checkpoint(policy, &roster(&b));
    let id = b.group_id().as_slice();
    assert!(matches!(
        reconcile_active(&mut review, id, &bob.pin, &c, (1, &saved)),
        Err(Refusal::Policy(Error::WrongDevice))
    ));
    assert!(matches!(
        reconcile_active(&mut review, id, &bob.pin, &b, (2, &saved)),
        Err(Refusal::RecordMismatch)
    ));
    let policy = reconcile_active(&mut review, id, &bob.pin, &b, (1, &saved)).unwrap();
    assert_eq!(policy.role(&alice.pin), None);
    policy.check_roster(&roster(&c)).unwrap();
    let reply = b
        .create_message(&bob.provider, &bob.signer, b"after departure")
        .unwrap();
    for (recipient, group) in [(&carol, &mut c), (&dana, &mut d)] {
        let msg = process(recipient, group, &reply);
        assert!(sender(group, msg.sender()) == bob.pin);
        let mls::ProcessedMessageContent::ApplicationMessage(body) = msg.into_content() else {
            panic!("missing application message")
        };
        assert_eq!(body.into_bytes(), b"after departure");
    }
}

#[test]
fn winning_removal_voids_the_creators_pending_admission() {
    let [alice, bob, carol, dana] = ["Alice", "Bob", "Carol", "Dana"].map(Device::new);
    let (mut policy, [mut a, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let base = policy.head();
    let invitation = policy.invite(&base, &alice.pin, &dana.pin, 1, 20).unwrap();
    policy.approve(&invitation, &dana.pin, 2).unwrap();
    let package = dana.package(&alice);
    let added = leaf_pin(package.leaf_node());
    let (_, losing_welcome, _) = a
        .add_members(&alice.provider, &alice.signer, &[package])
        .unwrap();
    let pending = policy
        .authorize(
            &roster(&a),
            Commit {
                base: &base,
                committer: &alice.pin,
                change: Change::Admit {
                    invitation: &invitation,
                    added: &added,
                },
                next_authenticator: a
                    .pending_commit()
                    .unwrap()
                    .epoch_authenticator()
                    .unwrap()
                    .as_slice()
                    .try_into()
                    .unwrap(),
            },
            3,
        )
        .unwrap();
    let (remove, _, _) = b
        .remove_members(&bob.provider, &bob.signer, &[a.own_leaf_index()])
        .unwrap();
    select(&mut policy, &base, &carol, &mut c, &remove, None).unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();
    policy.check_roster(&roster(&b)).unwrap();
    assert_eq!(
        policy.accept(pending, roster(&b), 10),
        Err(Error::StaleHead)
    );
    drop(losing_welcome);
    a.clear_pending_commit(alice.provider.storage()).unwrap();
    let mls::ProcessedMessageContent::StagedCommitMessage(removal) =
        process(&alice, &mut a, &remove).into_content()
    else {
        panic!("missing removal")
    };
    a.merge_staged_commit(&alice.provider, *removal).unwrap();
    assert!(!a.is_active());
    assert!(
        a.create_message(&alice.provider, &alice.signer, b"removed")
            .is_err()
    );
    assert_eq!(policy.history().len(), 1);
    assert_eq!(policy.history()[0].action, Action::Removed);
    assert_eq!(policy.role(&dana.pin), None);
    assert_eq!(
        policy
            .invite(&policy.head(), &alice.pin, &dana.pin, 10, 20)
            .err(),
        Some(Error::NotMember)
    );

    // Re-pairing the same label needs fresh approvals; admin rights lapse.
    let replacement = Device::new("Alice");
    let fresh = policy
        .invite(&policy.head(), &bob.pin, &replacement.pin, 10, 20)
        .unwrap();
    assert_eq!(
        policy.approve(&fresh, &alice.pin, 10),
        Err(Error::WrongDevice)
    );
    policy.approve(&fresh, &replacement.pin, 10).unwrap();
    let (add, welcome, _) = b
        .add_members(&bob.provider, &bob.signer, &[replacement.package(&bob)])
        .unwrap();
    select(
        &mut policy,
        fresh.base(),
        &carol,
        &mut c,
        &add,
        Some(&fresh),
    )
    .unwrap();
    b.merge_pending_commit(&bob.provider).unwrap();
    let rejoined = replacement.join(&welcome, &[&bob.pin, &carol.pin, &replacement.pin]);
    policy.check_roster(&roster(&rejoined)).unwrap();
    assert_eq!(policy.role(&replacement.pin), Some(Role::Member));
    assert_eq!(policy.role(&alice.pin), None);
}

#[test]
fn valid_mls_signatures_do_not_grant_admin_or_replace_an_approved_key() {
    let [alice, bob, carol, dana, other] =
        ["Alice", "Bob", "Carol", "Dana", "Dana"].map(Device::new);
    let (mut policy, [mut a, mut b, mut c]) = bootstrap([&alice, &bob, &carol]);
    let before = policy.head();
    let invitation = policy.invite(&before, &bob.pin, &dana.pin, 1, 20).unwrap();
    policy.approve(&invitation, &dana.pin, 2).unwrap();
    let (add, _, _) = b
        .add_members(&bob.provider, &bob.signer, &[other.package(&bob)])
        .unwrap();
    let (remove, _, _) = c
        .remove_members(&carol.provider, &carol.signer, &[a.own_leaf_index()])
        .unwrap();
    b.clear_pending_commit(bob.provider.storage()).unwrap();
    assert_eq!(
        select(
            &mut policy,
            &before,
            &alice,
            &mut a,
            &add,
            Some(&invitation)
        ),
        Err(Error::WrongDevice)
    );
    assert_eq!(
        select(&mut policy, &before, &bob, &mut b, &remove, None),
        Err(Error::NotAdmin)
    );
    assert!(policy.head() == before);
    assert_eq!(a.epoch(), c.epoch());
    assert_eq!(b.epoch(), c.epoch());
}

// Deterministic observations for policy boundary tests only.
fn device(id: u8) -> Pin {
    Pin::new(&[id], &[id; 32]).unwrap()
}

fn view(epoch: u64, auth: u8, members: &[u8]) -> Roster {
    Roster::new(
        b"group",
        epoch,
        &[auth; 32],
        members.iter().copied().map(device),
    )
    .unwrap()
}

fn fixture() -> (Membership, Roster, [Pin; 4]) {
    let pins = [1, 2, 3, 4].map(device);
    let policy = Membership::new(
        VERSION,
        view(1, 1, &[1, 2, 3]),
        &[
            (pins[0].clone(), Role::Admin),
            (pins[1].clone(), Role::Admin),
            (pins[2].clone(), Role::Member),
        ],
    )
    .unwrap();
    (policy, view(1, 1, &[3, 2, 1]), pins)
}

fn admission<'a>(invitation: &'a Invitation) -> Commit<'a> {
    Commit {
        base: invitation.base(),
        committer: invitation.inviter(),
        change: Change::Admit {
            invitation,
            added: invitation.candidate(),
        },
        next_authenticator: [2; 32],
    }
}

#[test]
fn bootstrap_needs_an_exact_independent_roster_and_supported_version() {
    let approved = [(device(1), Role::Admin), (device(1), Role::Member)];
    assert_eq!(
        Membership::new(VERSION, view(1, 1, &[1, 2]), &approved).err(),
        Some(Error::WrongRoster)
    );
    assert_eq!(
        Membership::new(2, view(1, 1, &[1]), &approved[..1]).err(),
        Some(Error::UnsupportedVersion)
    );
    assert_eq!(
        Membership::new(1, view(1, 1, &[1]), &approved[1..]).err(),
        Some(Error::LastAdmin)
    );
    for duplicate in [
        Pin::new(&[1], &[9; 32]).unwrap(),
        Pin::new(&[9], &[1; 32]).unwrap(),
    ] {
        assert_eq!(
            Roster::new(b"x", 1, &[1; 32], [device(1), duplicate]).err(),
            Some(Error::DuplicateDevice)
        );
    }
    assert_eq!(Pin::new(b"", &[1; 32]).err(), Some(Error::InvalidPin));
    assert_eq!(Pin::new(b"name", &[1; 31]).err(), Some(Error::InvalidPin));
    assert_eq!(
        Roster::new(b"x", 1, &[1; 32], (0..=MAX_MEMBERS as u8).map(device)).err(),
        Some(Error::Capacity)
    );
    let (mut policy, _, [a, _, c, d]) = fixture();
    let mut base = policy.head();
    base.version = 0;
    assert_eq!(
        policy.invite(&base, &a, &d, 1, 2).err(),
        Some(Error::UnsupportedVersion)
    );
    assert_eq!(
        policy.set_role(&base, &a, &c, Role::Admin),
        Err(Error::UnsupportedVersion)
    );
}

#[test]
fn both_approvals_are_scoped_and_revocable_until_acceptance() {
    let (mut policy, source, [a, b, c, d]) = fixture();
    let base = policy.head();
    assert_eq!(
        policy.invite(&base, &c, &d, 1, 10).err(),
        Some(Error::NotAdmin)
    );
    assert_eq!(
        policy.invite(&base, &a, &b, 1, 10).err(),
        Some(Error::DuplicateDevice)
    );
    let offer = policy.invite(&base, &a, &d, 1, 10).unwrap();
    let request = admission(&offer);
    assert_eq!(
        policy.authorize(&source, request, 1).err(),
        Some(Error::ApprovalRequired)
    );
    assert_eq!(policy.approve(&offer, &c, 2), Err(Error::WrongDevice));
    policy.approve(&offer, &d, 2).unwrap();
    assert_eq!(policy.approve(&offer, &d, 2), Err(Error::AlreadyApproved));
    assert_eq!(
        policy
            .authorize(
                &source,
                Commit {
                    committer: &b,
                    ..request
                },
                2
            )
            .err(),
        Some(Error::WrongDevice)
    );
    let staged = policy.authorize(&source, request, 2).unwrap();
    assert_eq!(policy.revoke(&offer, &c), Err(Error::NotAdmin));
    policy.revoke(&offer, &b).unwrap();
    let renewed = policy.invite(&base, &a, &d, 2, 10).unwrap();
    assert_eq!(
        policy.approve(&offer, &d, 2),
        Err(Error::InactiveInvitation)
    );
    assert_eq!(
        policy.accept(staged, view(2, 2, &[1, 2, 3, 4]), 2),
        Err(Error::InactiveInvitation)
    );
    assert_eq!(
        policy.authorize(&source, admission(&renewed), 2).err(),
        Some(Error::ApprovalRequired)
    );
    let (mut independent, _, _) = fixture();
    independent.invite(&base, &a, &d, 2, 10).unwrap();
    assert_eq!(
        independent.approve(&renewed, &d, 2),
        Err(Error::InactiveInvitation)
    );
    assert!(policy.history().is_empty());
}

#[test]
fn expiration_reclaims_capacity_without_clock_rollback_or_replay() {
    let (mut policy, source, [a, _, _, d]) = fixture();
    let base = policy.head();
    for expiry in [0, 1, 2 + MAX_LIFETIME_SECONDS, u64::MAX] {
        assert_eq!(
            policy.invite(&base, &a, &d, 1, expiry).err(),
            Some(Error::InvalidLifetime)
        );
    }
    let offer = policy.invite(&base, &a, &d, 1, 10).unwrap();
    for i in 1..MAX_INVITATIONS {
        policy
            .invite(&base, &a, &device(4 + i as u8), 1, 10)
            .unwrap();
    }
    assert_eq!(
        policy.invite(&base, &a, &device(200), 1, 10).err(),
        Some(Error::Capacity)
    );
    policy.approve(&offer, &d, 9).unwrap();
    let pending = policy.authorize(&source, admission(&offer), 9).unwrap();
    assert_eq!(
        policy.accept(pending, view(2, 2, &[1, 2, 3, 4]), 10),
        Err(Error::Expired)
    );
    assert_eq!(policy.approve(&offer, &d, 9), Err(Error::ClockRegressed));
    assert_eq!(policy.approve(&offer, &d, 10), Err(Error::Expired));
    policy
        .invite(&base, &a, &d, 10, 10 + MAX_LIFETIME_SECONDS)
        .unwrap();
}

#[test]
fn self_update_requires_exact_head_and_pins_and_voids_pending_work() {
    let (mut policy, source, [a, b, c, d]) = fixture();
    let base = policy.head();
    let offer = policy.invite(&base, &a, &d, 1, 20).unwrap();
    policy.approve(&offer, &d, 2).unwrap();
    let add = policy.authorize(&source, admission(&offer), 3).unwrap();
    let remove = policy
        .authorize(
            &source,
            Commit {
                base: &base,
                committer: &a,
                change: Change::Remove { removed: &b },
                next_authenticator: [3; 32],
            },
            3,
        )
        .unwrap();
    let next = || view(2, 4, &[3, 1, 2]);
    let fork = Head::from_roster(&view(1, 9, &[1, 2, 3]), 0);
    assert_eq!(
        policy.advance_epoch(&fork, &c, next(), 3),
        Err(Error::StaleHead)
    );
    assert_eq!(
        policy.advance_epoch(&base, &d, next(), 3),
        Err(Error::NotMember)
    );
    assert_eq!(
        policy.advance_epoch(&base, &c, next(), 2),
        Err(Error::ClockRegressed)
    );
    let replacement = Pin::new(c.identity(), d.signing_key()).unwrap();
    for (wrong, error) in [
        (
            Roster::new(b"other", 2, &[4; 32], [1, 2, 3].map(device)).unwrap(),
            Error::WrongGroup,
        ),
        (view(1, 4, &[1, 2, 3]), Error::WrongEpoch),
        (view(3, 4, &[1, 2, 3]), Error::WrongEpoch),
        (view(2, 1, &[1, 2, 3]), Error::WrongEpoch),
        (view(2, 4, &[1, 2]), Error::WrongRoster),
        (view(2, 4, &[1, 2, 3, 4]), Error::WrongRoster),
        (
            Roster::new(b"group", 2, &[4; 32], [a.clone(), b.clone(), replacement]).unwrap(),
            Error::WrongRoster,
        ),
    ] {
        assert_eq!(policy.advance_epoch(&base, &c, wrong, 3), Err(error));
    }
    assert!(policy.head() == base && policy.history().is_empty());
    policy.advance_epoch(&base, &c, next(), 4).unwrap();
    assert_eq!(
        policy.advance_epoch(&base, &b, next(), 4),
        Err(Error::StaleHead)
    );
    assert_eq!(
        policy.accept(add, view(2, 2, &[1, 2, 3, 4]), 4),
        Err(Error::StaleHead)
    );
    assert_eq!(
        policy.accept(remove, view(2, 3, &[1, 3]), 4),
        Err(Error::StaleHead)
    );
    assert_eq!(policy.approve(&offer, &d, 4), Err(Error::StaleHead));
    let fresh = policy.invite(&policy.head(), &a, &d, 4, 20).unwrap();
    assert_eq!(
        policy.authorize(&next(), admission(&fresh), 4).err(),
        Some(Error::ApprovalRequired)
    );
}

#[test]
fn accepted_epoch_must_match_the_selected_branch_and_exact_delta() {
    let (mut policy, source, [a, _, _, d]) = fixture();
    let offer = policy.invite(&policy.head(), &a, &d, 1, 10).unwrap();
    policy.approve(&offer, &d, 2).unwrap();
    let request = admission(&offer);
    assert_eq!(
        policy.authorize(&view(1, 9, &[1, 2, 3]), request, 3).err(),
        Some(Error::WrongEpoch)
    );
    assert_eq!(
        policy.authorize(&view(1, 1, &[1, 2, 5]), request, 3).err(),
        Some(Error::WrongRoster)
    );
    for (observed, error) in [
        (
            Roster::new(b"other", 2, &[2; 32], [1, 2, 3, 4].map(device)).unwrap(),
            Error::WrongGroup,
        ),
        (view(1, 2, &[1, 2, 3, 4]), Error::WrongEpoch),
        (view(3, 2, &[1, 2, 3, 4]), Error::WrongEpoch),
        (view(2, 8, &[1, 2, 3, 4]), Error::WrongEpoch),
        (view(2, 2, &[1, 2, 4]), Error::WrongRoster),
        (view(2, 2, &[1, 2, 5, 4]), Error::WrongRoster),
    ] {
        let staged = policy.authorize(&source, request, 3).unwrap();
        assert_eq!(policy.accept(staged, observed, 3), Err(error));
        assert!(policy.head() == *offer.base());
    }
    let staged = policy.authorize(&source, request, 4).unwrap();
    let duplicate = policy.authorize(&source, request, 4).unwrap();
    policy.accept(staged, view(2, 2, &[4, 1, 2, 3]), 4).unwrap();
    assert_eq!(
        policy.accept(duplicate, view(2, 2, &[1, 2, 3, 4]), 4),
        Err(Error::StaleHead)
    );
    assert_eq!(policy.history().len(), 1);
    assert_eq!(policy.role(&d), Some(Role::Member));
}

#[test]
fn role_changes_order_against_pending_work_and_preserve_the_last_admin() {
    let (mut policy, source, [a, b, c, d]) = fixture();
    let base = policy.head();
    let offer = policy.invite(&base, &a, &d, 1, 10).unwrap();
    policy.approve(&offer, &d, 1).unwrap();
    let staged = policy.authorize(&source, admission(&offer), 1).unwrap();
    assert_eq!(
        policy.set_role(&base, &c, &c, Role::Admin),
        Err(Error::NotAdmin)
    );
    policy.set_role(&base, &b, &a, Role::Member).unwrap();
    assert_eq!(
        policy.accept(staged, view(2, 2, &[1, 2, 3, 4]), 2),
        Err(Error::StaleHead)
    );
    assert_eq!(
        policy.set_role(&base, &a, &c, Role::Admin),
        Err(Error::StaleHead)
    );
    let current = policy.head();
    assert_eq!(
        policy.set_role(&current, &b, &b, Role::Member),
        Err(Error::LastAdmin)
    );
    assert_eq!(
        policy.set_role(&current, &a, &c, Role::Admin),
        Err(Error::NotAdmin)
    );
    for (proposer, error) in [(&a, Error::WrongDevice), (&b, Error::LastAdmin)] {
        let leave = Commit {
            base: &current,
            committer: &c,
            change: Change::Leave {
                proposer,
                removed: &b,
            },
            next_authenticator: [2; 32],
        };
        assert_eq!(policy.authorize(&source, leave, 2).err(), Some(error));
    }
    for i in 0..HISTORY_LIMIT {
        let role = if i % 2 == 0 {
            Role::Admin
        } else {
            Role::Member
        };
        policy.set_role(&policy.head(), &b, &c, role).unwrap();
    }
    assert_eq!(policy.history().len(), HISTORY_LIMIT);
    assert_eq!(policy.history()[0].revision, 2);
    assert_eq!(policy.head().epoch(), 1);
    assert_eq!(policy.head().revision(), HISTORY_LIMIT as u64 + 1);
    assert_eq!(policy.approve(&offer, &d, 2), Err(Error::StaleHead));
}
