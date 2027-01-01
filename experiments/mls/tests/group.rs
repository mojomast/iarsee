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
        let package = KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.credential.clone())
            .unwrap();
        let wire = MlsMessageOut::from(package.key_package().clone())
            .to_bytes()
            .unwrap();
        let MlsMessageBodyIn::KeyPackage(package) =
            MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
        else {
            panic!("expected KeyPackage");
        };
        let package = package
            .validate(inviter.provider.crypto(), ProtocolVersion::Mls10)
            .unwrap();
        assert_eq!(
            package.leaf_node().credential(),
            &self.credential.credential
        );
        assert_eq!(
            package.leaf_node().signature_key(),
            &self.credential.signature_key
        );
        package
    }

    fn join(&self, wire: &[u8]) -> MlsGroup {
        let MlsMessageBodyIn::Welcome(welcome) =
            MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
        else {
            panic!("expected Welcome");
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None)
            .unwrap()
            .into_group(&self.provider)
            .unwrap()
    }

    fn send(&self, group: &mut MlsGroup, text: &[u8]) -> Vec<u8> {
        group
            .create_message(&self.provider, &self.signer, text)
            .unwrap()
            .to_bytes()
            .unwrap()
    }

    fn receive(&self, group: &mut MlsGroup, wire: &[u8], sender: &Self, text: &[u8]) {
        let ProtocolMessage::PrivateMessage(message) = protocol_message(wire) else {
            panic!("expected encrypted application message");
        };
        let processed = group.process_message(&self.provider, message).unwrap();
        assert_eq!(processed.credential(), &sender.credential.credential);
        let ProcessedMessageContent::ApplicationMessage(message) = processed.into_content() else {
            panic!("expected application payload");
        };
        assert_eq!(message.into_bytes(), text);
    }

    fn apply_commit(&self, group: &mut MlsGroup, wire: &[u8], sender: &Self) {
        let processed = group
            .process_message(&self.provider, protocol_message(wire))
            .unwrap();
        assert_eq!(processed.credential(), &sender.credential.credential);
        let ProcessedMessageContent::StagedCommitMessage(commit) = processed.into_content() else {
            panic!("expected staged Commit");
        };
        group.merge_staged_commit(&self.provider, *commit).unwrap();
    }
}

fn protocol_message(wire: &[u8]) -> ProtocolMessage {
    MlsMessageIn::tls_deserialize_exact(wire)
        .unwrap()
        .try_into_protocol_message()
        .unwrap()
}

#[test]
fn three_devices_exchange_and_change_membership_with_creator_offline() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let carol = Device::new("carol");
    let dana = Device::new("dana");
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
        .add_members(
            &alice.provider,
            &alice.signer,
            &[bob.key_package_for(&alice), carol.key_package_for(&alice)],
        )
        .unwrap();
    alice_group.merge_pending_commit(&alice.provider).unwrap();
    let welcome = welcome.to_bytes().unwrap();
    let mut bob_group = bob.join(&welcome);
    let mut carol_group = carol.join(&welcome);
    assert_eq!(bob_group.epoch(), alice_group.epoch());
    assert_eq!(carol_group.epoch(), alice_group.epoch());
    assert_eq!(bob_group.members().count(), 3);

    let initial = b"three-member epoch";
    let wire = bob.send(&mut bob_group, initial);
    alice.receive(&mut alice_group, &wire, &bob, initial);
    carol.receive(&mut carol_group, &wire, &bob, initial);

    // Alice remains a member, but has no involvement in what follows.
    drop((alice_group, alice));
    let offline = b"the creator is offline";
    let wire = carol.send(&mut carol_group, offline);
    bob.receive(&mut bob_group, &wire, &carol, offline);

    let (commit, welcome, _) = bob_group
        .add_members(&bob.provider, &bob.signer, &[dana.key_package_for(&bob)])
        .unwrap();
    bob_group.merge_pending_commit(&bob.provider).unwrap();
    carol.apply_commit(&mut carol_group, &commit.to_bytes().unwrap(), &bob);
    let mut dana_group = dana.join(&welcome.to_bytes().unwrap());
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
    carol_group.merge_pending_commit(&carol.provider).unwrap();
    let commit = commit.to_bytes().unwrap();
    bob.apply_commit(&mut bob_group, &commit, &carol);
    dana.apply_commit(&mut dana_group, &commit, &carol);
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
}
