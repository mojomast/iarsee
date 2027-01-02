//! A fresh native test process owns Bob's Recovery handle on every attempt.
//! The supervisor survives, retaining the witness, disposable keys, Alice and
//! Carol. The operator reopens its own encrypted store after response loss.
//! All parties share one OS account. Power loss, independent administration,
//! supervisor recovery and external delivery are outside this test.
#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]

#[path = "recovery_process/worker.rs"]
mod worker;

use iarsee_direct::Device;
use iarsee_private_store::Store;
use irc_mls_feasibility::{
    active::verified_roster,
    durable::Vault,
    membership::{Action, Head, Pin, Role},
    ordering::{Client, Operator, Proposal, View},
    recovery::Anchor,
};
use openmls::prelude::{tls_codec::Deserialize as _, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use ring::rand::{SecureRandom, SystemRandom};
use std::{net::Ipv4Addr, path::Path, time::Duration};
use tokio::time::timeout;
use worker::{Attempt, Fault, Job, Reply};
use zeroize::Zeroizing;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
const DEADLINE: Duration = Duration::from_secs(20);
const FIRST: &[u8] = b"before the change";
const SECOND: &[u8] = b"sent from the recovered epoch";
const INBOUND: &[u8] = b"recover the accepted inbox";

fn random_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(key.as_mut()).unwrap();
    key
}

fn identity(name: &[u8]) -> (SignatureKeyPair, Pin, CredentialWithKey) {
    let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
    let pin = Pin::new(name, signer.public()).unwrap();
    let credential = CredentialWithKey {
        credential: BasicCredential::new(name.to_vec()).into(),
        signature_key: signer.to_public_vec().into(),
    };
    (signer, pin, credential)
}

fn join(p: &impl OpenMlsProvider, wire: &[u8]) -> MlsGroup {
    let MlsMessageBodyIn::Welcome(w) = MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
    else {
        panic!("expected Welcome")
    };
    let config = MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .build();
    StagedWelcome::new_from_welcome(p, &config, w, None)
        .unwrap()
        .into_group(p)
        .unwrap()
}

// Only provisioning runs in the supervisor. No live copy of Bob's signer,
// group or provider is retained for recovery.
fn provision_bob(path: &Path, key: [u8; 32]) -> (Pin, KeyPackage) {
    Vault::create(path, key)
        .unwrap()
        .transact(|p, _| {
            let (signer, pin, credential) = identity(b"bob");
            signer.store(p.storage()).unwrap();
            let bundle = KeyPackage::builder()
                .build(SUITE, p, &signer, credential)
                .unwrap();
            Ok((pin, bundle.key_package().clone()))
        })
        .unwrap()
}

fn decode(wire: &[u8]) -> ProtocolMessage {
    let msg = MlsMessageIn::tls_deserialize_exact(wire)
        .unwrap()
        .try_into_protocol_message()
        .unwrap();
    assert!(matches!(msg, ProtocolMessage::PrivateMessage(_)));
    msg
}

fn aad(policy: u64, id: u64) -> Vec<u8> {
    let mut bytes = b"MLSAPP01".to_vec();
    bytes.extend(policy.to_be_bytes());
    bytes.extend(id.to_be_bytes());
    bytes
}

fn accept(
    group: &mut MlsGroup,
    p: &OpenMlsRustCrypto,
    bob: &Pin,
    wire: &[u8],
    policy: u64,
    id: u64,
    expected: &[u8],
) {
    let msg = decode(wire);
    assert_eq!(msg.epoch(), group.epoch());
    let processed = group.process_message(p, msg).unwrap();
    let Sender::Member(index) = processed.sender() else {
        panic!("external sender")
    };
    let leaf = group.member_at(*index).unwrap();
    assert!(leaf.signature_key.as_slice() == bob.signing_key());
    assert!(processed.credential() == &leaf.credential);
    assert!(
        BasicCredential::try_from(leaf.credential)
            .unwrap()
            .identity()
            == bob.identity()
    );
    assert!(processed.aad() == aad(policy, id).as_slice());
    let ProcessedMessageContent::ApplicationMessage(text) = processed.into_content() else {
        panic!("expected application message");
    };
    assert!(text.into_bytes() == expected);
}

struct Supervisor {
    key: Zeroizing<[u8; 32]>,
    operator_key: Zeroizing<[u8; 32]>,
    host: Device,
    bob: Device,
    record: Anchor,
    operator: Operator,
    // Close the operator's SQLite connection before removing its directory.
    folder: tempfile::TempDir,
}

impl Supervisor {
    async fn run(&mut self, job: Job, fault: Fault) -> Reply {
        let query = self
            .operator
            .listen(&self.host, Ipv4Addr::LOCALHOST, &self.bob.card())
            .await
            .unwrap();
        let register = self
            .operator
            .listen(&self.host, Ipv4Addr::LOCALHOST, &self.bob.card())
            .await
            .unwrap();
        let attempt = Attempt {
            folder: self
                .folder
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            record: self.record.clone(),
            query: query.invitation(),
            register: register.invitation(),
            job,
            fault,
        };
        let old = self.record.revision();
        let mut child = worker::Child::start(&attempt, &self.key, &self.bob);
        timeout(DEADLINE, query.serve(&mut self.operator))
            .await
            .unwrap()
            .unwrap();
        if let Some(refusal) = child.staged(&mut self.record) {
            assert_eq!(self.record.revision(), old);
            return refusal;
        }
        assert!(self.record.awaiting_registration());
        assert_eq!(self.record.revision(), old + 1);
        let floor = self.operator.generation();
        if fault == Fault::BeforeRequest {
            child.terminate();
            return Reply::Stopped;
        }
        if fault == Fault::LoseReply {
            child.lose_response(register, &mut self.operator).await;
            assert_eq!(self.operator.generation(), floor + 1);
            assert!(self.record.awaiting_registration());
            return Reply::Stopped;
        }
        child.proceed();
        timeout(DEADLINE, register.serve(&mut self.operator))
            .await
            .unwrap()
            .unwrap();
        let output = child.completed(&mut self.record);
        assert!(!self.record.awaiting_registration());
        assert_eq!(self.record.generation(), self.operator.generation());
        assert_eq!(self.record.revision(), old + 1);
        output
    }

    async fn normal(&mut self, job: Job) -> Reply {
        self.run(job, Fault::None).await
    }

    // The supervisor keeps the live service floor separately from both files.
    fn reopen_operator(self) -> Self {
        let floor = self.operator.generation();
        drop(self.operator);
        let store =
            Store::open_existing(&self.folder.path().join("operator"), *self.operator_key).unwrap();
        let operator =
            Operator::resume(store, &self.host, self.record.view().group_id(), floor).unwrap();
        assert_eq!(operator.generation(), floor);
        Self { operator, ..self }
    }

    async fn select(
        &mut self,
        admin: &Device,
        actor: &Pin,
        base: &View,
        proposal: Proposal,
    ) -> View {
        let mut client = Client::new(
            admin.clone(),
            self.host.fingerprint(),
            base.group_id(),
            actor.clone(),
            self.operator.generation(),
        )
        .unwrap();
        let listener = self
            .operator
            .listen(&self.host, Ipv4Addr::LOCALHOST, &admin.card())
            .await
            .unwrap();
        let invitation = listener.invitation();
        let (served, selected) = tokio::join!(
            timeout(DEADLINE, listener.serve(&mut self.operator)),
            client.select(&invitation, base, proposal)
        );
        served.unwrap().unwrap();
        selected.unwrap().current
    }
}

#[tokio::test(flavor = "current_thread")]
async fn ordered_recovery_survives_worker_loss() {
    if worker::is_child() {
        worker::execute().await;
    }
    let folder = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let key = random_key();
    let path = folder.path().join("bob");
    let (bob_pin, b) = provision_bob(&path, *key);
    let (signer, alice, credential) = identity(b"alice");
    let (carol_signer, carol, carol_credential) = identity(b"carol");
    let (p, cp) = (OpenMlsRustCrypto::default(), OpenMlsRustCrypto::default());
    let c = KeyPackage::builder()
        .build(SUITE, &cp, &carol_signer, carol_credential)
        .unwrap();
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut group = MlsGroup::new(&p, &signer, &config, credential).unwrap();
    let (_, welcome, _) = group
        .add_members(&p, &signer, &[b, c.key_package().clone()])
        .unwrap();
    group.merge_pending_commit(&p).unwrap();
    let welcome = welcome.to_bytes().unwrap();
    let mut third = join(&cp, &welcome);
    let head = Head::from_roster(&verified_roster(&group, &alice).unwrap(), 0);
    assert!(Head::from_roster(&verified_roster(&third, &carol).unwrap(), 0) == head);
    let revision = {
        let mut vault = Vault::open_existing(&path, *key, 2).unwrap();
        vault
            .transact(|p, _| {
                let joined = join(p, &welcome);
                assert!(Head::from_roster(&verified_roster(&joined, &bob_pin).unwrap(), 0) == head);
                Ok(())
            })
            .unwrap();
        vault.revision()
    };
    let view = View::initial(
        &head,
        &[
            (alice.clone(), Role::Admin),
            (bob_pin.clone(), Role::Member),
            (carol.clone(), Role::Member),
        ],
    )
    .unwrap();
    let host = Device::generate().unwrap();
    let admin = Device::generate().unwrap();
    let bob = Device::generate().unwrap();
    let guest = Device::generate().unwrap();
    let operator_key = random_key();
    let operator = Operator::provision(
        Store::open(&folder.path().join("operator"), *operator_key).unwrap(),
        &host,
        view.clone(),
        &[
            (alice.clone(), admin.fingerprint()),
            (bob_pin.clone(), bob.fingerprint()),
            (carol.clone(), guest.fingerprint()),
        ],
    )
    .unwrap();
    let record = Anchor::initial(
        &bob,
        host.fingerprint(),
        &bob_pin,
        view.clone(),
        group.epoch_authenticator().as_slice().try_into().unwrap(),
        operator.generation(),
        revision,
    )
    .unwrap();
    let mut s = Supervisor {
        folder,
        key,
        operator_key,
        host,
        bob,
        record,
        operator,
    };
    assert!(matches!(s.normal(Job::Sync).await, Reply::Installed));

    // Lose the reply before Bob can return any ciphertext. Two subsequent
    // processes recover byte-identical pending output from the vault.
    assert!(matches!(
        s.run(Job::Send(1), Fault::LoseReply).await,
        Reply::Stopped
    ));
    s = s.reopen_operator();
    let first = s.normal(Job::Retry).await.wire(1);
    assert!(first == s.normal(Job::Retry).await.wire(1));
    accept(&mut group, &p, &bob_pin, &first, 0, 1, FIRST);
    accept(&mut third, &cp, &bob_pin, &first, 0, 1, FIRST);

    group.set_aad(aad(0, 9));
    let inbound = group
        .create_message(&p, &signer, INBOUND)
        .unwrap()
        .to_bytes()
        .unwrap();
    assert!(matches!(
        s.run(Job::Receive(inbound.clone()), Fault::LoseReply).await,
        Reply::Stopped
    ));
    s = s.reopen_operator();
    let alice_key = *alice.signing_key();
    assert!(matches!(
        s.normal(Job::Inbox(alice_key)).await,
        Reply::VerifiedInbox
    ));
    assert!(matches!(
        s.normal(Job::ClearInbox(alice_key)).await,
        Reply::Installed
    ));
    assert!(matches!(
        s.normal(Job::Receive(inbound)).await,
        Reply::Rejected
    ));

    // No returning process is alive while the two encrypted commits win.
    let update = group
        .self_update(&p, &signer, LeafNodeParameters::default())
        .unwrap()
        .commit()
        .to_bytes()
        .unwrap();
    let updated = s
        .select(
            &admin,
            &alice,
            &view,
            Proposal::self_update(alice.clone(), update.clone()).unwrap(),
        )
        .await;
    group.merge_pending_commit(&p).unwrap();
    let index = group
        .members()
        .find(|m| m.signature_key.as_slice() == carol.signing_key())
        .unwrap()
        .index;
    let (remove, _, _) = group.remove_members(&p, &signer, &[index]).unwrap();
    let remove = remove.to_bytes().unwrap();
    let final_view = s
        .select(
            &admin,
            &alice,
            &updated,
            Proposal::membership(carol.clone(), Action::Removed, remove.clone()).unwrap(),
        )
        .await;
    group.merge_pending_commit(&p).unwrap();
    for wire in [&update, &remove] {
        let processed = third.process_message(&cp, decode(wire)).unwrap();
        let ProcessedMessageContent::StagedCommitMessage(commit) = processed.into_content() else {
            panic!("expected commit")
        };
        third.merge_staged_commit(&cp, *commit).unwrap();
    }
    assert!(!third.is_active());
    let catch_up = Job::CatchUp {
        alice: alice_key,
        carol: *carol.signing_key(),
        update,
        remove,
    };
    assert!(matches!(
        s.run(catch_up, Fault::LoseReply).await,
        Reply::Stopped
    ));
    s = s.reopen_operator();
    assert!(s.record.view() == &final_view);
    assert_eq!(s.record.view().epoch(), head.epoch() + 2);
    assert!(matches!(s.normal(Job::Retry).await, Reply::Rejected));
    assert!(matches!(s.normal(Job::ClearSent).await, Reply::Installed));
    let fresh = s.normal(Job::Send(2)).await.wire(2);
    accept(&mut group, &p, &bob_pin, &fresh, 2, 2, SECOND);
    assert!(third.process_message(&cp, decode(&fresh)).is_err());

    // Opposite boundary: an unregistered local revision stays unusable.
    assert!(matches!(
        s.run(Job::Sync, Fault::BeforeRequest).await,
        Reply::Stopped
    ));
    assert!(matches!(s.normal(Job::Sync).await, Reply::Unconfirmed));
}
