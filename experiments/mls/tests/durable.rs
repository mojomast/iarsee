//! One outbound transition in a disposable three-member group. The child
//! owns the only sender state; neither the database nor the parent can load it.
//! A live parent reviews the exact candidate over a private pipe. Losing that
//! evidence requires a new session. There is no independent durable freshness,
//! protection against joint rollback, or claim about power loss.

#![cfg(not(target_family = "wasm"))]

use iarsee_private_store::{Error, Store};
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
const TEXT: &[u8] = b"one confirmed group send";
const ID: u64 = 17;
const LIMIT: usize = 16 * 1024;
const MARKED: u64 = 1;
const PUBLISHED: u64 = 2;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Binding {
    group: GroupId,
    epoch: u64,
    pins: [CredentialWithKey; 3],
    id: u64,
}

#[derive(Serialize, Deserialize)]
enum Phase {
    Processing,
    Published(Vec<u8>),
    Retired,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    version: u8,
    binding: Binding,
    phase: Phase,
}

impl Guard {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(serde_json::to_vec(self).unwrap())
    }

    // One slot per fresh session. Only the winner of the first commit may
    // call create_message. No path resumes a Processing slot.
    fn begin(&self, store: &mut Store) -> Result<u64, Error> {
        assert!(matches!(self.phase, Phase::Processing));
        store.commit(0, &self.encode())
    }
}

type Key = [u8; 32];

fn fingerprint(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().unwrap()
}

// The witness binds the complete proposed publication, including the
// ciphertext, before the writer can lose the result of the second commit.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    binding: Binding,
    candidate: Option<[u8; 32]>,
}

#[derive(Debug, PartialEq)]
enum Stop {
    NeedsNewSession,
    StaleReview,
    Unavailable,
}

impl Review {
    fn retry(&self, path: &Path, key: Option<&Key>) -> Result<Vec<u8>, Stop> {
        let store = Store::open_existing(path, *key.ok_or(Stop::Unavailable)?)
            .map_err(|_| Stop::Unavailable)?;
        let (revision, bytes) = store
            .read()
            .map_err(|_| Stop::Unavailable)?
            .ok_or(Stop::NeedsNewSession)?;
        let bytes = Zeroizing::new(bytes);
        let saved: Guard = serde_json::from_slice(&bytes).map_err(|_| Stop::NeedsNewSession)?;
        if saved.version != 1 || saved.binding != self.binding {
            return Err(Stop::StaleReview);
        }
        let wire = match saved.phase {
            Phase::Processing => return Err(Stop::NeedsNewSession),
            Phase::Retired => return Err(Stop::StaleReview),
            Phase::Published(wire) => wire,
        };
        let expected = self.candidate.ok_or(Stop::NeedsNewSession)?;
        if revision != PUBLISHED || fingerprint(&bytes) != expected {
            return Err(Stop::StaleReview);
        }
        if !(1..=LIMIT).contains(&wire.len()) {
            return Err(Stop::NeedsNewSession);
        }
        Ok(wire)
    }
}

// The group integration target's Device is private to that test binary.
// Exchange serialized KeyPackages and a Welcome with two live parent peers.
struct Peer {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    pin: CredentialWithKey,
}

#[derive(Serialize, Deserialize)]
struct Invitation {
    pin: CredentialWithKey,
    package: Vec<u8>,
}

impl Invitation {
    fn validate(&self, creator: &Peer) -> KeyPackage {
        let MlsMessageBodyIn::KeyPackage(package) =
            MlsMessageIn::tls_deserialize_exact(&self.package)
                .unwrap()
                .extract()
        else {
            panic!("expected KeyPackage");
        };
        let package = package
            .validate(creator.provider.crypto(), ProtocolVersion::Mls10)
            .unwrap();
        assert!(package.leaf_node().credential() == &self.pin.credential);
        assert!(package.leaf_node().signature_key() == &self.pin.signature_key);
        package
    }
}

impl Peer {
    fn new(name: &[u8]) -> Self {
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let pin = CredentialWithKey {
            credential: BasicCredential::new(name.to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Self {
            provider: OpenMlsRustCrypto::default(),
            signer,
            pin,
        }
    }

    fn invitation(&self) -> Invitation {
        let bundle = KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.pin.clone())
            .unwrap();
        Invitation {
            pin: self.pin.clone(),
            package: MlsMessageOut::from(bundle.key_package().clone())
                .to_bytes()
                .unwrap(),
        }
    }

    fn join(&self, welcome: &[u8], binding: &Binding) -> MlsGroup {
        let MlsMessageBodyIn::Welcome(welcome) = MlsMessageIn::tls_deserialize_exact(welcome)
            .unwrap()
            .extract()
        else {
            panic!("expected Welcome");
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged =
            StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None).unwrap();
        assert_eq!(staged.members().count(), 3);
        for pin in &binding.pins {
            assert!(
                staged
                    .members()
                    .any(|member| member.credential == pin.credential
                        && member.signature_key == pin.signature_key.as_slice())
            );
        }
        let group = staged.into_group(&self.provider).unwrap();
        assert_eq!(group.group_id(), &binding.group);
        assert_eq!(group.epoch().as_u64(), binding.epoch);
        group
    }
}

fn decode(wire: &[u8]) -> ProtocolMessage {
    let message = MlsMessageIn::tls_deserialize_exact(wire)
        .unwrap()
        .try_into_protocol_message()
        .unwrap();
    assert!(matches!(message, ProtocolMessage::PrivateMessage(_)));
    assert_eq!(message.content_type(), ContentType::Application);
    message
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[repr(i32)]
enum Exit {
    BeforeMls = 71,
    BeforePublish = 72,
    AfterPublish = 73,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    review: Review,
    welcome: Vec<u8>,
}

const ROLE: &str = "IARSEE_TEST_GROUP_PUBLISH";
const ARGS: [&str; 2] = ["--exact", "outbound_publication_survives_sender_exit"];

fn scratch() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target")
}

fn sender() -> ! {
    assert!(std::env::args_os().skip(1).eq(ARGS));
    let mut input = std::io::stdin().lock();
    let mut key = Zeroizing::new([0; 32]);
    input.read_exact(key.as_mut()).unwrap();
    let (folder, exit, guests): (String, Exit, [Invitation; 2]) =
        serde_json::from_reader(input.take(LIMIT as u64)).unwrap();
    assert!(folder.starts_with(".tmp") && folder[4..].bytes().all(|b| b.is_ascii_alphanumeric()));
    let directory = scratch().join(folder);
    assert!(std::fs::symlink_metadata(&directory).unwrap().is_dir());
    assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
    let path = directory.join("guard.sqlite");
    let alice = Peer::new(b"alice");
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut group =
        MlsGroup::new(&alice.provider, &alice.signer, &config, alice.pin.clone()).unwrap();
    let packages = guests.each_ref().map(|guest| guest.validate(&alice));
    let (_, welcome, _) = group
        .add_members(&alice.provider, &alice.signer, &packages)
        .unwrap();
    group.merge_pending_commit(&alice.provider).unwrap();
    let [bob, carol] = guests;
    let mut guard = Guard {
        version: 1,
        binding: Binding {
            group: group.group_id().clone(),
            epoch: group.epoch().as_u64(),
            pins: [alice.pin, bob.pin, carol.pin],
            id: ID,
        },
        phase: Phase::Processing,
    };
    let mut store = Store::open(&path, *key).unwrap();
    let marked = guard.begin(&mut store).unwrap();
    assert_eq!(marked, MARKED);
    let candidate = if matches!(exit, Exit::BeforeMls) {
        None
    } else {
        group.set_aad(ID.to_be_bytes().to_vec());
        let wire = group
            .create_message(&alice.provider, &alice.signer, TEXT)
            .unwrap()
            .to_bytes()
            .unwrap();
        assert!((1..=LIMIT).contains(&wire.len()));
        assert_eq!(decode(&wire).group_id(), group.group_id());
        guard.phase = Phase::Published(wire);
        Some(guard.encode())
    };
    // The parent gets public setup and a digest only. Never leak a candidate
    // application frame through the test pipe, even on successful publication.
    let evidence = Evidence {
        review: Review {
            binding: guard.binding,
            candidate: candidate.as_ref().map(|bytes| fingerprint(bytes)),
        },
        welcome: welcome.to_bytes().unwrap(),
    };
    let mut output = std::io::stderr().lock();
    serde_json::to_writer(&mut output, &evidence).unwrap();
    output.flush().unwrap();
    if matches!(exit, Exit::AfterPublish) {
        assert_eq!(
            store.commit(marked, &candidate.unwrap()).unwrap(),
            PUBLISHED
        );
    }
    // Bypass destructors with the store and sender provider still live.
    std::process::exit(exit as i32);
}

fn interrupt(directory: &Path, key: &Key, exit: Exit, peers: &[Peer; 2]) -> Evidence {
    let folder = directory.file_name().unwrap().to_str().unwrap();
    let guests = peers.each_ref().map(Peer::invitation);
    let key = Zeroizing::new(*key);
    let request = serde_json::to_vec(&(folder, exit, guests)).unwrap();
    assert!(request.len() <= LIMIT);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(ARGS)
        .env(ROLE, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        input.write_all(key.as_ref()).unwrap();
        drop(key);
        input.write_all(&request).unwrap();
        drop(input);
        let mut bytes = Vec::new();
        output
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        let _ = tx.send(bytes);
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(10));
            }
            panic!("sender timed out");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(exit as i32));
    let bytes = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    assert!(bytes.len() <= LIMIT);
    let evidence: Evidence = serde_json::from_slice(&bytes).unwrap();
    let binding = &evidence.review.binding;
    assert_eq!(binding.id, ID);
    assert!(binding.pins[1] == peers[0].pin && binding.pins[2] == peers[1].pin);
    assert_eq!(
        evidence.review.candidate.is_none(),
        matches!(exit, Exit::BeforeMls)
    );
    evidence
}

fn verify_delivery(peers: &[Peer; 2], evidence: &Evidence, wire: &[u8], retry: &[u8]) {
    let binding = &evidence.review.binding;
    let author = &binding.pins[0];
    for peer in peers {
        let mut group = peer.join(&evidence.welcome, binding);
        let message = group.process_message(&peer.provider, decode(wire)).unwrap();
        let Sender::Member(index) = message.sender() else {
            panic!("expected a group member");
        };
        let member = group.member_at(*index).unwrap();
        assert!(
            member.credential == author.credential && &member.credential == message.credential()
        );
        assert!(member.signature_key == author.signature_key.as_slice());
        assert_eq!(message.aad(), binding.id.to_be_bytes());
        let ProcessedMessageContent::ApplicationMessage(body) = message.into_content() else {
            panic!("expected application content");
        };
        assert!(body.into_bytes() == TEXT);
        assert!(
            group
                .process_message(&peer.provider, decode(retry))
                .is_err()
        );
    }
}

fn check_publication(path: &Path, key: &Key, peers: &[Peer; 2], evidence: Evidence) {
    let review = &evidence.review;
    assert_eq!(review.retry(path, None).err(), Some(Stop::Unavailable));
    let mut wrong = Zeroizing::new(*key);
    wrong[0] ^= 1;
    assert_eq!(
        review.retry(path, Some(&wrong)).err(),
        Some(Stop::Unavailable)
    );
    let missing = Review {
        binding: review.binding.clone(),
        candidate: None,
    };
    assert_eq!(
        missing.retry(path, Some(key)).err(),
        Some(Stop::NeedsNewSession)
    );

    let wire = review.retry(path, Some(key)).unwrap();
    let retry = review.retry(path, Some(key)).unwrap();
    assert!(wire == retry);
    verify_delivery(peers, &evidence, &wire, &retry);

    let mut store = Store::open_existing(path, *key).unwrap();
    let (revision, bytes) = store.read().unwrap().unwrap();
    let bytes = Zeroizing::new(bytes);
    assert_eq!(revision, PUBLISHED);
    let mut saved: Guard = serde_json::from_slice(&bytes).unwrap();
    let Phase::Published(frame) = &mut saved.phase else {
        panic!("publication missing");
    };
    assert!(*frame == wire);

    // A second authenticated history can have the same revision, roster,
    // epoch and application ID. Reject even a one-byte difference in the frame.
    *frame.last_mut().unwrap() ^= 1;
    let alternate = path.with_file_name("alternate.sqlite");
    let mut other = Store::open(&alternate, *key).unwrap();
    let changed = saved.encode();
    saved.phase = Phase::Processing;
    let marked = saved.begin(&mut other).unwrap();
    assert_eq!(other.commit(marked, &changed).unwrap(), revision);
    assert_eq!(
        review.retry(&alternate, Some(key)).err(),
        Some(Stop::StaleReview)
    );

    // A later decision wins. An outstanding reviewer can neither release
    // the frame again nor overwrite retirement using the old revision.
    saved.phase = Phase::Retired;
    let mut stale = Store::open_existing(path, *key).unwrap();
    let retired = store.commit(revision, &saved.encode()).unwrap();
    assert_eq!(review.retry(path, Some(key)).err(), Some(Stop::StaleReview));
    assert!(matches!(
        stale.commit(revision, &bytes),
        Err(Error::Conflict { expected: PUBLISHED, actual }) if actual == retired
    ));
    drop(stale);
    drop(store);
    std::fs::remove_file(path).unwrap();
    assert_eq!(review.retry(path, Some(key)).err(), Some(Stop::Unavailable));
    assert!(!path.exists());
}

#[test]
fn outbound_publication_survives_sender_exit() {
    if std::env::var_os(ROLE).is_some() {
        sender();
    }
    std::fs::create_dir_all(scratch()).unwrap();
    for exit in [Exit::BeforeMls, Exit::BeforePublish, Exit::AfterPublish] {
        let directory = tempfile::tempdir_in(scratch()).unwrap();
        let path = directory.path().join("guard.sqlite");
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(key.as_mut()).unwrap();
        let peers = [Peer::new(b"bob"), Peer::new(b"carol")];
        let evidence = interrupt(directory.path(), &key, exit, &peers);
        if matches!(exit, Exit::AfterPublish) {
            check_publication(&path, &key, &peers, evidence);
        } else {
            // Identical recovery on either side of successful create_message.
            // Even a surviving candidate digest cannot complete this send.
            let review = evidence.review;
            assert_eq!(
                review.retry(&path, Some(&key)).err(),
                Some(Stop::NeedsNewSession)
            );
            let mut store = Store::open_existing(&path, *key).unwrap();
            let (revision, bytes) = store.read().unwrap().unwrap();
            let saved: Guard = serde_json::from_slice(&Zeroizing::new(bytes)).unwrap();
            assert_eq!(revision, MARKED);
            assert!(saved.binding == review.binding && matches!(saved.phase, Phase::Processing));
            assert!(matches!(
                saved.begin(&mut store),
                Err(Error::Conflict {
                    expected: 0,
                    actual: MARKED
                })
            ));
            assert_eq!(
                review.retry(&path, Some(&key)).err(),
                Some(Stop::NeedsNewSession)
            );
        }
    }
}
