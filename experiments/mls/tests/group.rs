//! Native fixture: preverified device pins and a single trusted sequencer.
//! Only serialized Commits with inline membership changes are logged for replay.
//! The journey test adds loopback transport and scripted application replay.
//! No durable delivery, rollback protection, role policy or pin replacement.
//! A bad Commit selected by the sequencer would stall this fixture; it does not
//! model consensus, a malicious relay, or recovery from invalid selections.

#![cfg(not(target_family = "wasm"))]

#[path = "group/creator_exit.rs"]
mod creator_exit;
#[path = "group/journey.rs"]
mod journey;
#[path = "group/restart.rs"]
mod restart;
include!("group/contention.rs");

use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

// Each device has independent state and a distinct signing key. Names are fixture labels.
struct Device {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    credential: CredentialWithKey,
}

impl Device {
    fn new(name: &str) -> Self {
        let provider = OpenMlsRustCrypto::default();
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Self {
            provider,
            signer,
            credential,
        }
    }

    fn key_package_for(&self, inviter: &Self) -> KeyPackage {
        inviter.validate_package(&self.public_package(), &self.credential)
    }

    fn public_package(&self) -> Vec<u8> {
        let package = KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.credential.clone())
            .unwrap();
        MlsMessageOut::from(package.key_package().clone())
            .to_bytes()
            .unwrap()
    }

    fn validate_package(&self, wire: &[u8], pin: &CredentialWithKey) -> KeyPackage {
        let MlsMessageBodyIn::KeyPackage(package) =
            MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
        else {
            panic!("expected KeyPackage");
        };
        let package = package
            .validate(self.provider.crypto(), ProtocolVersion::Mls10)
            .unwrap();
        assert_eq!(package.leaf_node().credential(), &pin.credential);
        assert_eq!(package.leaf_node().signature_key(), &pin.signature_key);
        package
    }

    fn join(&self, wire: &[u8], pins: &[&CredentialWithKey]) -> MlsGroup {
        let MlsMessageBodyIn::Welcome(welcome) =
            MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
        else {
            panic!("expected Welcome");
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged =
            StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None).unwrap();
        assert!(staged.members().all(|member| is_pinned(
            pins,
            &member.credential,
            &member.signature_key
        )));
        staged.into_group(&self.provider).unwrap()
    }

    fn send(&self, group: &mut MlsGroup, text: &[u8]) -> Vec<u8> {
        group
            .create_message(&self.provider, &self.signer, text)
            .unwrap()
            .to_bytes()
            .unwrap()
    }

    fn receive(&self, group: &mut MlsGroup, wire: &[u8], sender: &Self, text: &[u8]) {
        let payload = self
            .open_application(group, wire, &sender.credential)
            .unwrap();
        assert_eq!(payload, text);
    }

    fn open_application(
        &self,
        group: &mut MlsGroup,
        wire: &[u8],
        expected: &CredentialWithKey,
    ) -> Result<Vec<u8>, Rejection> {
        let message = decode(wire)?;
        // The sender index must refer to the very roster we check below.
        if message.group_id() != group.group_id() || message.epoch() != group.epoch() {
            return Err(Rejection::WrongGroupOrEpoch);
        }
        if message.content_type() != ContentType::Application
            || !matches!(message, ProtocolMessage::PrivateMessage(_))
        {
            return Err(Rejection::InvalidMessage);
        }
        let processed = group
            .process_message(&self.provider, message)
            .map_err(|_| Rejection::InvalidMessage)?;
        if !pinned_sender(group, &processed, &[expected]) {
            return Err(Rejection::UnpinnedSender);
        }
        let ProcessedMessageContent::ApplicationMessage(message) = processed.into_content() else {
            return Err(Rejection::InvalidMessage);
        };
        Ok(message.into_bytes())
    }

    fn apply_commit(
        &self,
        group: &mut MlsGroup,
        wire: &[u8],
        pins: &[&CredentialWithKey],
    ) -> Result<(), Rejection> {
        let message = decode(wire)?;
        if message.group_id() != group.group_id() || message.epoch() != group.epoch() {
            return Err(Rejection::WrongGroupOrEpoch);
        }
        if message.content_type() != ContentType::Commit {
            return Err(Rejection::InvalidMessage);
        }
        let processed = group
            .process_message(&self.provider, message)
            .map_err(|_| Rejection::InvalidMessage)?;
        if !pinned_sender(group, &processed, pins) {
            return Err(Rejection::UnpinnedSender);
        }
        let sender_credential = processed.credential().clone();
        let ProcessedMessageContent::StagedCommitMessage(commit) = processed.into_content() else {
            return Err(Rejection::InvalidMessage);
        };
        // This fixture handles inline adds/removes and self-updates. It has no
        // policy for accepting separately proposed updates or changing pins.
        if commit.update_proposals().next().is_some() {
            return Err(Rejection::UnsupportedProposal);
        }
        if let Some(leaf) = commit.update_path_leaf_node()
            && (leaf.credential() != &sender_credential
                || !is_pinned(pins, leaf.credential(), leaf.signature_key().as_slice()))
        {
            return Err(Rejection::UnpinnedLeaf);
        }
        for add in commit.add_proposals() {
            let leaf = add.add_proposal().key_package().leaf_node();
            if !is_pinned(pins, leaf.credential(), leaf.signature_key().as_slice()) {
                return Err(Rejection::UnpinnedLeaf);
            }
        }
        group
            .merge_staged_commit(&self.provider, *commit)
            .map_err(|_| Rejection::MergeFailed)
    }
}

// Pins model device bindings verified independently of the MLS messages. This
// fixture has exactly one pinned signing key per BasicCredential.
fn is_pinned(pins: &[&CredentialWithKey], credential: &Credential, key: &[u8]) -> bool {
    pins.iter()
        .any(|pin| &pin.credential == credential && pin.signature_key.as_slice() == key)
}

fn pinned_sender(
    group: &MlsGroup,
    processed: &ProcessedMessage,
    pins: &[&CredentialWithKey],
) -> bool {
    let Sender::Member(index) = processed.sender() else {
        return false;
    };
    group.member_at(*index).is_some_and(|member| {
        &member.credential == processed.credential()
            && is_pinned(pins, &member.credential, &member.signature_key)
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Rejection {
    InvalidMessage,
    UnsupportedProposal,
    MergeFailed,
    WrongGroupOrEpoch,
    UnpinnedSender,
    UnpinnedLeaf,
}

// One trusted, in-process sequencer for one group: first submission for the
// next open epoch wins. Clients still validate the selected bytes through MLS.
struct CommitLog {
    group_id: GroupId,
    first_epoch: u64,
    commits: Vec<Vec<u8>>,
}

impl CommitLog {
    fn new(group: &MlsGroup) -> Self {
        Self {
            group_id: group.group_id().clone(),
            first_epoch: group.epoch().as_u64(),
            commits: Vec::new(),
        }
    }

    fn accept(&mut self, wire: &[u8]) -> bool {
        let Ok(message) = decode(wire) else {
            return false;
        };
        if message.content_type() != ContentType::Commit
            || message.group_id() != &self.group_id
            || message.epoch().as_u64() != self.first_epoch + self.commits.len() as u64
        {
            return false;
        }
        self.commits.push(wire.to_vec());
        true
    }

    fn next(&self, group: &MlsGroup) -> Option<&[u8]> {
        assert_eq!(group.group_id(), &self.group_id);
        let offset = group.epoch().as_u64().checked_sub(self.first_epoch)?;
        self.commits.get(offset as usize).map(Vec::as_slice)
    }
}

fn protocol_message(wire: &[u8]) -> ProtocolMessage {
    decode(wire).unwrap()
}

fn decode(wire: &[u8]) -> Result<ProtocolMessage, Rejection> {
    MlsMessageIn::tls_deserialize_exact(wire)
        .map_err(|_| Rejection::InvalidMessage)?
        .try_into_protocol_message()
        .map_err(|_| Rejection::InvalidMessage)
}

fn invite_pair(alice: &Device, packages: [KeyPackage; 2]) -> (MlsGroup, Vec<u8>) {
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut alice_group = MlsGroup::new(
        &alice.provider,
        &alice.signer,
        &config,
        alice.credential.clone(),
    )
    .unwrap();

    let (_, welcome, _) = alice_group
        .add_members(&alice.provider, &alice.signer, &packages)
        .unwrap();
    alice_group.merge_pending_commit(&alice.provider).unwrap();
    (alice_group, welcome.to_bytes().unwrap())
}

fn three_member_group(
    alice: &Device,
    bob: &Device,
    carol: &Device,
) -> (MlsGroup, MlsGroup, MlsGroup) {
    let pins = [&alice.credential, &bob.credential, &carol.credential];
    let (alice_group, welcome) = invite_pair(
        alice,
        [bob.key_package_for(alice), carol.key_package_for(alice)],
    );
    let bob_group = bob.join(&welcome, &pins);
    let carol_group = carol.join(&welcome, &pins);
    assert_eq!(bob_group.epoch(), alice_group.epoch());
    assert_eq!(carol_group.epoch(), alice_group.epoch());
    assert_eq!(bob_group.members().count(), 3);
    (alice_group, bob_group, carol_group)
}

#[test]
fn offline_creator_replays_ordered_commits_and_rejoins_the_exchange() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let dana = Device::new("dana");
    let creator = alice.credential.clone();
    let pins = [
        &creator,
        &bob.credential,
        &carol.credential,
        &dana.credential,
    ];
    let (mut alice_group, mut bob_group, mut carol_group) =
        three_member_group(&alice, &bob, &carol);
    let offline_epoch = alice_group.epoch();
    let mut log = CommitLog::new(&alice_group);

    let initial = b"three-member epoch";
    let wire = bob.send(&mut bob_group, initial);
    alice.receive(&mut alice_group, &wire, &bob, initial);
    carol.receive(&mut carol_group, &wire, &bob, initial);

    // Neither the creator's provider, signer nor group survives going offline.
    let mut checkpoint = restart::Checkpoint::new();
    checkpoint.save(alice, alice_group).unwrap();
    let offline = b"the creator is offline";
    let wire = carol.send(&mut carol_group, offline);
    bob.receive(&mut bob_group, &wire, &carol, offline);

    let (commit, welcome, _) = bob_group
        .add_members(&bob.provider, &bob.signer, &[dana.key_package_for(&bob)])
        .unwrap();
    let add = commit.to_bytes().unwrap();
    let competing = carol_group
        .self_update(
            &carol.provider,
            &carol.signer,
            LeafNodeParameters::default(),
        )
        .unwrap();
    let competing = competing.commit().to_bytes().unwrap();
    assert_eq!(protocol_message(&competing).epoch(), offline_epoch);
    assert!(log.accept(&add));
    assert!(!log.accept(&competing));
    assert!(!log.accept(&add));
    carol_group
        .clear_pending_commit(carol.provider.storage())
        .unwrap();
    bob_group.merge_pending_commit(&bob.provider).unwrap();
    let selected = log.next(&carol_group).unwrap();
    carol
        .apply_commit(&mut carol_group, selected, &pins)
        .unwrap();
    let mut dana_group = dana.join(&welcome.to_bytes().unwrap(), &pins);
    assert_eq!(bob_group.members().count(), 4);
    assert_eq!(carol_group.epoch(), bob_group.epoch());
    assert_eq!(dana_group.epoch(), bob_group.epoch());

    // A new member does not get the preceding epoch's application keys.
    assert!(
        dana_group
            .process_message(&dana.provider, protocol_message(&wire))
            .is_err()
    );
    let joined = b"three online devices";
    let wire = dana.send(&mut dana_group, joined);
    bob.receive(&mut bob_group, &wire, &dana, joined);
    carol.receive(&mut carol_group, &wire, &dana, joined);

    let (commit, _, _) = carol_group
        .remove_members(
            &carol.provider,
            &carol.signer,
            &[dana_group.own_leaf_index()],
        )
        .unwrap();
    let remove = commit.to_bytes().unwrap();
    assert!(log.accept(&remove));
    carol_group.merge_pending_commit(&carol.provider).unwrap();
    let selected = log.next(&bob_group).unwrap();
    assert_eq!(log.next(&dana_group), Some(selected));
    bob.apply_commit(&mut bob_group, selected, &pins).unwrap();
    dana.apply_commit(&mut dana_group, selected, &pins).unwrap();
    assert_eq!(bob_group.members().count(), 3);
    assert_eq!(carol_group.epoch(), bob_group.epoch());
    assert!(!dana_group.is_active());

    let removed = b"after removal";
    let wire = bob.send(&mut bob_group, removed);
    carol.receive(&mut carol_group, &wire, &bob, removed);
    assert!(
        dana_group
            .process_message(&dana.provider, protocol_message(&wire))
            .is_err()
    );

    let (alice, mut alice_group) = checkpoint.restore(&log.group_id, &creator, &pins).unwrap();
    assert_eq!(alice_group.epoch(), offline_epoch);
    assert_eq!(
        alice.apply_commit(&mut alice_group, &remove, &pins),
        Err(Rejection::WrongGroupOrEpoch)
    );
    assert!(
        alice_group
            .process_message(&alice.provider, protocol_message(&wire))
            .is_err()
    );
    while let Some(commit) = log.next(&alice_group) {
        alice.apply_commit(&mut alice_group, commit, &pins).unwrap();
    }
    checkpoint.save(alice, alice_group).unwrap();
    let (alice, mut alice_group) = checkpoint.restore(&log.group_id, &creator, &pins).unwrap();
    assert_eq!(alice_group.epoch().as_u64(), offline_epoch.as_u64() + 2);
    let roster = alice_group.members().collect::<Vec<_>>();
    for peer_group in [&bob_group, &carol_group] {
        assert_eq!(alice_group.epoch(), peer_group.epoch());
        assert!(
            alice_group.epoch_authenticator().as_slice()
                == peer_group.epoch_authenticator().as_slice()
        );
        assert_eq!(roster, peer_group.members().collect::<Vec<_>>());
    }
    assert_eq!(
        alice.apply_commit(&mut alice_group, &add, &pins),
        Err(Rejection::WrongGroupOrEpoch)
    );
    alice.receive(&mut alice_group, &wire, &bob, removed);

    let resumed = b"alice caught up";
    let wire = alice.send(&mut alice_group, resumed);
    bob.receive(&mut bob_group, &wire, &alice, resumed);
    carol.receive(&mut carol_group, &wire, &alice, resumed);
    let reply = b"all three are back";
    let wire = carol.send(&mut carol_group, reply);
    alice.receive(&mut alice_group, &wire, &carol, reply);
    bob.receive(&mut bob_group, &wire, &carol, reply);
    let confirmed = b"bob confirms";
    let wire = bob.send(&mut bob_group, confirmed);
    alice.receive(&mut alice_group, &wire, &bob, confirmed);
    carol.receive(&mut carol_group, &wire, &bob, confirmed);
}

#[test]
fn valid_mls_commit_does_not_authorize_an_unpinned_signing_key() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let new_bob = Device::new("bob");
    let (mut alice_group, mut bob_group, mut carol_group) =
        three_member_group(&alice, &bob, &carol);
    let before = bob_group.epoch();
    let change = bob_group
        .self_update_with_new_signer(
            &bob.provider,
            &bob.signer,
            NewSignerBundle {
                signer: &new_bob.signer,
                credential_with_key: new_bob.credential.clone(),
            },
            LeafNodeParameters::default(),
        )
        .unwrap()
        .commit()
        .to_bytes()
        .unwrap();

    // OpenMLS staged the authentic Commit, but Alice still pins Bob's old key.
    let old_pins = [&alice.credential, &bob.credential, &carol.credential];
    assert_eq!(
        alice.apply_commit(&mut alice_group, &change, &old_pins),
        Err(Rejection::UnpinnedLeaf)
    );
    // Carol has independently re-paired. The signing key of the old leaf is
    // stale even though the proposed replacement matches her current pin.
    let new_pins = [&alice.credential, &new_bob.credential, &carol.credential];
    assert_eq!(
        carol.apply_commit(&mut carol_group, &change, &new_pins),
        Err(Rejection::UnpinnedSender)
    );
    assert_eq!(alice_group.epoch(), before);
    assert_eq!(carol_group.epoch(), before);
}

#[test]
fn peers_replace_a_lost_creator_and_reject_the_superseded_pin() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let (mut lost, mut b, mut c) = three_member_group(&alice, &bob, &carol);
    let mut log = CommitLog::new(&b);
    let delayed = alice.send(&mut lost, b"before device loss");

    let (remove, _, _) = b
        .remove_members(&bob.provider, &bob.signer, &[lost.own_leaf_index()])
        .unwrap();
    assert!(log.accept(&remove.to_bytes().unwrap()));
    b.merge_pending_commit(&bob.provider).unwrap();
    let survivors = [&bob.credential, &carol.credential];
    let selected = log.next(&c).unwrap();
    carol.apply_commit(&mut c, selected, &survivors).unwrap();
    let private = bob.send(&mut b, b"between memberships");
    carol.receive(&mut c, &private, &bob, b"between memberships");

    // Independent re-pairing supplies a fresh key for the same fixture label.
    let replacement = Device::new("alice");
    let pins = [&replacement.credential, &bob.credential, &carol.credential];
    let (add, welcome, _) = c
        .add_members(
            &carol.provider,
            &carol.signer,
            &[replacement.key_package_for(&carol)],
        )
        .unwrap();
    assert!(log.accept(&add.to_bytes().unwrap()));
    c.merge_pending_commit(&carol.provider).unwrap();
    let selected = log.next(&b).unwrap();
    bob.apply_commit(&mut b, selected, &pins).unwrap();
    let mut fresh = replacement.join(&welcome.to_bytes().unwrap(), &pins);
    assert_eq!(fresh.members().count(), 3);
    assert!(
        fresh
            .process_message(&replacement.provider, protocol_message(&private))
            .is_err()
    );
    assert_eq!(
        bob.open_application(&mut b, &delayed, &replacement.credential),
        Err(Rejection::WrongGroupOrEpoch)
    );
    let current = replacement.send(&mut fresh, b"new device");
    assert_eq!(
        bob.open_application(&mut b, &current, &alice.credential),
        Err(Rejection::UnpinnedSender)
    );
    carol.receive(&mut c, &current, &replacement, b"new device");
    assert_eq!(
        carol.open_application(&mut c, &current, &replacement.credential),
        Err(Rejection::InvalidMessage)
    );
    let reply = carol.send(&mut c, b"welcome back");
    bob.receive(&mut b, &reply, &carol, b"welcome back");
    replacement.receive(&mut fresh, &reply, &carol, b"welcome back");
    assert!(
        lost.process_message(&alice.provider, protocol_message(&reply))
            .is_err()
    );
}
