#![cfg(not(target_family = "wasm"))]

use iarsee_private_store::Store;
use irc_mls_feasibility::durable::{Error, MAX_APPLICATION_BYTES, Provider, Vault};
use openmls::prelude::{tls_codec::Deserialize as _, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_traits::storage::StorageProvider;
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
// Disposable fixtures only.
const A: [u8; 32] = [21; 32];
const B: [u8; 32] = [22; 32];

fn scratch() -> TempDir {
    tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
}

fn identity(p: &Provider, name: &[u8]) -> (SignatureKeyPair, CredentialWithKey) {
    let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
    signer.store(p.storage()).unwrap();
    let pin = CredentialWithKey {
        credential: BasicCredential::new(name.to_vec()).into(),
        signature_key: signer.to_public_vec().into(),
    };
    (signer, pin)
}

fn load(p: &Provider, id: &GroupId) -> MlsGroup {
    MlsGroup::load(p.storage(), id).unwrap().unwrap()
}

fn send(p: &Provider, id: &GroupId, public: &[u8], text: &[u8]) -> Vec<u8> {
    let signer = SignatureKeyPair::read(p.storage(), public, SUITE.signature_algorithm()).unwrap();
    load(p, id)
        .create_message(p, &signer, text)
        .unwrap()
        .to_bytes()
        .unwrap()
}

fn receive(p: &Provider, id: &GroupId, wire: &[u8]) -> Result<Vec<u8>, Error> {
    let message = MlsMessageIn::tls_deserialize_exact(wire)
        .unwrap()
        .try_into_protocol_message()
        .unwrap();
    let processed = load(p, id)
        .process_message(p, message)
        .map_err(|_| Error::Aborted)?;
    let ProcessedMessageContent::ApplicationMessage(body) = processed.into_content() else {
        return Err(Error::Aborted);
    };
    Ok(body.into_bytes())
}

#[test]
fn both_ratchets_survive_reopen_abort_out_of_order_and_replay() {
    let dir = scratch();
    let alice = dir.path().join("alice");
    let bob = dir.path().join("bob");
    let (package, bob_public) = Vault::create(&bob, B)
        .unwrap()
        .transact(|p, _| {
            let (signer, pin) = identity(p, b"Bob");
            let bundle = KeyPackage::builder().build(SUITE, p, &signer, pin).unwrap();
            Ok((bundle.key_package().clone(), signer.to_public_vec()))
        })
        .unwrap();
    let (id, public, welcome) = Vault::create(&alice, A)
        .unwrap()
        .transact(|p, _| {
            let (signer, pin) = identity(p, b"Alice");
            let config = MlsGroupCreateConfig::builder()
                .ciphersuite(SUITE)
                .use_ratchet_tree_extension(true)
                .build();
            let mut group = MlsGroup::new(p, &signer, &config, pin).unwrap();
            let (_, welcome, _) = group.add_members(p, &signer, &[package]).unwrap();
            Ok((
                group.group_id().clone(),
                signer.to_public_vec(),
                welcome.to_bytes().unwrap(),
            ))
        })
        .unwrap();
    Vault::open_existing(&alice, A, 2)
        .unwrap()
        .transact(|p, _| {
            let mut group = load(p, &id);
            group.merge_pending_commit(p).unwrap();
            Ok(())
        })
        .unwrap();
    Vault::open_existing(&bob, B, 2)
        .unwrap()
        .transact(|p, _| {
            let MlsMessageBodyIn::Welcome(w) = MlsMessageIn::tls_deserialize_exact(&welcome)
                .unwrap()
                .extract()
            else {
                panic!()
            };
            let config = MlsGroupJoinConfig::builder()
                .use_ratchet_tree_extension(true)
                .build();
            let joined = StagedWelcome::new_from_welcome(p, &config, w, None)
                .unwrap()
                .into_group(p)
                .unwrap();
            assert_eq!(joined.group_id(), &id);
            Ok(())
        })
        .unwrap();

    let mut sender = Vault::open_existing(&alice, A, 3).unwrap();
    assert_eq!(
        sender.transact::<()>(|p, app| {
            app.replace(&send(p, &id, &public, b"discard"))?;
            Err(Error::Aborted)
        }),
        Err(Error::Aborted)
    );
    let first = sender
        .transact(|p, app| {
            assert!(app.get().is_empty());
            let wire = send(p, &id, &public, b"first");
            app.replace(&wire)?;
            Ok(wire)
        })
        .unwrap();
    let second = Vault::open_existing(&alice, A, 4)
        .unwrap()
        .transact(|p, app| {
            assert!(app.get() == first);
            let wire = send(p, &id, &public, b"second");
            app.replace(&wire)?;
            Ok(wire)
        })
        .unwrap();
    let mut receiver = Vault::open_existing(&bob, B, 3).unwrap();
    assert_eq!(
        receiver.transact::<()>(|p, app| {
            app.replace(&receive(p, &id, &second)?)?;
            Err(Error::Aborted)
        }),
        Err(Error::Aborted)
    );
    let clear = Vault::open_existing(&bob, B, 3)
        .unwrap()
        .transact(|p, app| {
            assert!(app.get().is_empty());
            let clear = receive(p, &id, &second)?;
            app.replace(b"private inbox cursor sentinel")?;
            Ok(clear)
        })
        .unwrap();
    assert_eq!(clear, b"second");
    let mut receiver = Vault::open_existing(&bob, B, 4).unwrap();
    assert_eq!(
        receiver.transact(|p, _| receive(p, &id, &second)),
        Err(Error::Aborted)
    );
    assert_eq!(receiver.revision(), 4);
    assert_eq!(
        receiver
            .transact(|p, app| {
                assert_eq!(app.get(), b"private inbox cursor sentinel");
                receive(p, &id, &first)
            })
            .unwrap(),
        b"first"
    );
    let mut receiver = Vault::open_existing(&bob, B, 5).unwrap();
    assert_eq!(
        receiver.transact(|p, _| receive(p, &id, &first)),
        Err(Error::Aborted)
    );
    let marker = b"private inbox cursor sentinel";
    assert!(
        !fs::read(&bob)
            .unwrap()
            .windows(marker.len())
            .any(|w| w == marker)
    );

    // Persist a self-update on the proposer, queue it on the peer, and
    // reload both sides before processing the commit and crossing epochs.
    let mut sender = Vault::open_existing(&alice, A, 5).unwrap();
    let proposal = sender
        .transact(|p, _| {
            let signer =
                SignatureKeyPair::read(p.storage(), &public, SUITE.signature_algorithm()).unwrap();
            let (msg, _) = load(p, &id)
                .propose_self_update(p, &signer, LeafNodeParameters::default())
                .unwrap();
            Ok(msg.to_bytes().unwrap())
        })
        .unwrap();
    receiver
        .transact(|p, _| {
            let mut group = load(p, &id);
            let msg = MlsMessageIn::tls_deserialize_exact(&proposal)
                .unwrap()
                .try_into_protocol_message()
                .unwrap();
            let ProcessedMessageContent::ProposalMessage(update) =
                group.process_message(p, msg).unwrap().into_content()
            else {
                panic!()
            };
            group.store_pending_proposal(p.storage(), *update).unwrap();
            Ok(())
        })
        .unwrap();
    let commit = receiver
        .transact(|p, _| {
            let signer =
                SignatureKeyPair::read(p.storage(), &bob_public, SUITE.signature_algorithm())
                    .unwrap();
            let mut group = load(p, &id);
            assert_eq!(group.pending_proposals().count(), 1);
            let (msg, _, _) = group.commit_to_pending_proposals(p, &signer).unwrap();
            group.merge_pending_commit(p).unwrap();
            Ok(msg.to_bytes().unwrap())
        })
        .unwrap();
    sender
        .transact(|p, _| {
            let mut group = load(p, &id);
            let msg = MlsMessageIn::tls_deserialize_exact(&commit)
                .unwrap()
                .try_into_protocol_message()
                .unwrap();
            let ProcessedMessageContent::StagedCommitMessage(staged) =
                group.process_message(p, msg).unwrap().into_content()
            else {
                panic!()
            };
            group.merge_staged_commit(p, *staged).unwrap();
            Ok(())
        })
        .unwrap();
    let wire = sender
        .transact(|p, _| {
            assert_eq!(load(p, &id).pending_proposals().count(), 0);
            Ok(send(p, &id, &public, b"rotated"))
        })
        .unwrap();
    assert_eq!(
        receiver.transact(|p, _| receive(p, &id, &wire)).unwrap(),
        b"rotated"
    );
}

#[test]
fn exclusive_creation_cas_and_independent_checkpoint() {
    let dir = scratch();
    let path = dir.path().join("vault");
    assert!(Vault::open_existing(&path, A, 1).is_err());
    assert!(!path.exists());
    let mut loser = Vault::create(&path, A).unwrap();
    assert!(matches!(Vault::create(&path, A), Err(Error::AlreadyExists)));
    assert!(Vault::open_existing(&path, B, 1).is_err());
    let old = fs::read(&path).unwrap();
    let mut winner = Vault::open_existing(&path, A, 1).unwrap();
    let result = loser.transact(|_, app| {
        app.replace(b"lost")?;
        winner.transact(|_, app| app.replace(b"won"))?;
        Ok(b"withheld")
    });
    assert_eq!(result, Err(Error::Stale));
    assert_eq!(loser.transact::<()>(|_, _| panic!()), Err(Error::Stale));
    assert_eq!(
        winner.transact(|_, app| {
            assert_eq!(app.get(), b"won");
            let _ = app.replace(&vec![0; MAX_APPLICATION_BYTES + 1]);
            Ok(b"must withhold despite swallowed error")
        }),
        Err(Error::TooLarge)
    );
    let current = fs::read(&path).unwrap();
    fs::write(&path, old).unwrap();
    assert_eq!(loser.transact::<()>(|_, _| panic!()), Err(Error::Stale));
    assert!(matches!(
        Vault::open_existing(&path, A, 2),
        Err(Error::Stale)
    ));
    assert_eq!(winner.transact::<()>(|_, _| panic!()), Err(Error::Stale));
    fs::write(&path, current).unwrap();
    assert_eq!(winner.transact::<()>(|_, _| panic!()), Err(Error::Stale));
    assert!(Vault::open_existing(&path, A, 2).is_ok());
}

#[test]
fn authenticated_schema_migrates_only_on_success() {
    let dir = scratch();
    let path = dir.path().join("vault");
    let mut db = Store::open(&path, A).unwrap();
    let id = GroupId::from_slice(b"migration");
    let config = MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .build();
    let fixture = serde_json::json!({
        "format":"iarsee.openmls.0.10","version":1,"storage_version":1,
        "rows":[{"kind":"Config","owner":serde_json::to_string(&id).unwrap(),
            "slot":"","value":serde_json::to_string(&config).unwrap()}]
    });
    let v1 = serde_json::to_vec(&fixture).unwrap();
    db.commit(0, &v1).unwrap();
    let mut vault = Vault::open_existing(&path, A, 1).unwrap();
    assert_eq!(
        vault.transact::<()>(|_, _| Err(Error::Aborted)),
        Err(Error::Aborted)
    );
    assert_eq!(db.read().unwrap().unwrap(), (1, v1));
    vault.transact(|_, app| app.replace(b"migrated")).unwrap();
    let (revision, bytes) = db.read().unwrap().unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 2);
    assert_eq!(json["rows"], fixture["rows"]);
    assert_eq!(
        vault.transact::<()>(|p, app| {
            assert_eq!(app.get(), b"migrated");
            let restored: MlsGroupJoinConfig = p.storage().mls_group_join_config(&id)?.unwrap();
            assert_eq!(restored, config);
            Err(Error::Aborted)
        }),
        Err(Error::Aborted)
    );
    json["version"] = 99.into();
    let next = db
        .commit(revision, &serde_json::to_vec(&json).unwrap())
        .unwrap();
    assert!(matches!(
        Vault::open_existing(&path, A, next),
        Err(Error::Unsupported)
    ));
    json["version"] = 2.into();
    json["application"] = serde_json::Value::Null;
    let next = db
        .commit(next, &serde_json::to_vec(&json).unwrap())
        .unwrap();
    assert!(matches!(
        Vault::open_existing(&path, A, next),
        Err(Error::Invalid)
    ));
}

#[test]
fn process_loss_around_ratchet_write() {
    const ROLE: &str = "IARSEE_MLS_TEST_DISPOSABLE_WRITER";
    if let Ok(mode) = std::env::var(ROLE) {
        // The parent supplies a fresh empty, local tempfile directory.
        let folder = std::env::var("IARSEE_MLS_TEST_FOLDER").unwrap();
        assert!(
            folder.starts_with(".tmp") && folder[4..].bytes().all(|b| b.is_ascii_alphanumeric())
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
        assert!(fs::symlink_metadata(&dir).unwrap().is_dir());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        let mut vault = Vault::create(&dir.join("fixture"), A).unwrap();
        let (id, public) = vault
            .transact(|p, app| {
                let (signer, pin) = identity(p, b"child");
                let config = MlsGroupCreateConfig::builder().ciphersuite(SUITE).build();
                let group = MlsGroup::new(p, &signer, &config, pin).unwrap();
                app.replace(b"ready")?;
                Ok((group.group_id().clone(), signer.to_public_vec()))
            })
            .unwrap();
        vault
            .transact(|p, app| {
                let wire = send(p, &id, &public, b"pending");
                app.replace(&serde_json::to_vec(&(id, public, wire)).unwrap())?;
                if mode == "before" {
                    std::process::exit(71);
                }
                Ok(())
            })
            .unwrap();
        std::process::exit(72);
    }
    for (mode, code, revision) in [("before", 71, 2), ("after", 72, 3)] {
        let dir = scratch();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "process_loss_around_ratchet_write"])
            .env("IARSEE_MLS_TEST_FOLDER", dir.path().file_name().unwrap())
            .env(ROLE, mode)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(code));
        let path = dir.path().join("fixture");
        let mut vault = Vault::open_existing(&path, A, revision).unwrap();
        vault
            .transact(|p, app| {
                if mode == "before" {
                    assert_eq!(app.get(), b"ready");
                } else {
                    let (id, public, wire): (GroupId, Vec<u8>, Vec<u8>) =
                        serde_json::from_slice(app.get()).unwrap();
                    assert!(MlsMessageIn::tls_deserialize_exact(&wire).is_ok());
                    assert!(!send(p, &id, &public, b"next").is_empty());
                }
                Ok(())
            })
            .unwrap();
    }
}
