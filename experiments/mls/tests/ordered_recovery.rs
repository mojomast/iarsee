//! Real MLS and pinned loopback TLS. The in-memory witness models a host
//! durability boundary and injected failure, not independent infrastructure.
#![cfg(not(target_family = "wasm"))]

use iarsee_direct::Device;
use iarsee_private_store::Store;
use irc_mls_feasibility::{
    active::verified_roster,
    durable::{self, Vault},
    membership::{Action, Head, Pin, Role},
    ordering::{self, Client, Operator, Transition, View},
    recovery::{Anchor, Approval, Command, Error, Output, Recovery, Witness},
};
use openmls::prelude::{tls_codec::Deserialize as _, *};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

struct Evidence {
    record: Anchor,
    interrupt_after_acceptance: bool,
}

impl Witness for Evidence {
    fn load(&self) -> Result<Anchor, Error> {
        Ok(self.record.clone())
    }
    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error> {
        if self.record != *expected {
            return Err(Error::Witness);
        }
        if self.interrupt_after_acceptance
            && expected.awaiting_registration()
            && !next.awaiting_registration()
        {
            self.interrupt_after_acceptance = false;
            return Err(Error::Witness);
        }
        self.record = next.clone();
        Ok(())
    }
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

struct Guest {
    path: PathBuf,
    key: [u8; 32],
    pin: Pin,
    device: Device,
}

impl Guest {
    fn prepare(root: &Path, name: &str, key: [u8; 32]) -> (Self, KeyPackage) {
        let path = root.join(name);
        let (signer, pin, credential) = identity(name.as_bytes());
        let package = Vault::create(&path, key)
            .unwrap()
            .transact(|p, _| {
                signer.store(p.storage()).unwrap();
                Ok(KeyPackage::builder()
                    .build(SUITE, p, &signer, credential)
                    .unwrap()
                    .key_package()
                    .clone())
            })
            .unwrap();
        (
            Self {
                path,
                key,
                pin,
                device: Device::generate().unwrap(),
            },
            package,
        )
    }

    fn join(&self, wire: &[u8], host: &Device, view: &View, auth: [u8; 32]) -> Evidence {
        let mut vault = Vault::open_existing(&self.path, self.key, 2).unwrap();
        vault
            .transact(|p, _| {
                let MlsMessageBodyIn::Welcome(w) =
                    MlsMessageIn::tls_deserialize_exact(wire).unwrap().extract()
                else {
                    panic!()
                };
                let config = MlsGroupJoinConfig::builder()
                    .use_ratchet_tree_extension(true)
                    .build();
                let group = StagedWelcome::new_from_welcome(p, &config, w, None)
                    .unwrap()
                    .into_group(p)
                    .unwrap();
                assert!(group.epoch_authenticator().as_slice() == auth);
                assert_eq!(group.members().count(), 3);
                Ok(())
            })
            .unwrap();
        Evidence {
            record: Anchor::initial(
                &self.device,
                host.fingerprint(),
                &self.pin,
                view.clone(),
                auth,
                1,
                vault.revision(),
            )
            .unwrap(),
            interrupt_after_acceptance: false,
        }
    }
}

struct Service {
    host: Device,
    operator: Operator,
}

macro_rules! exchange {
    ($service:ident,$device:expr,|$invite:ident| $call:expr) => {{
        let listener = $service
            .operator
            .listen(&$service.host, Ipv4Addr::LOCALHOST, &$device.card())
            .await
            .unwrap();
        let $invite = listener.invitation();
        let server = tokio::time::timeout(
            Duration::from_secs(10),
            listener.serve(&mut $service.operator),
        );
        let (served, result) = tokio::join!(server, $call);
        served.unwrap().unwrap();
        result
    }};
}

async fn run(
    service: &mut Service,
    guest: &Guest,
    proof: &mut Evidence,
    command: Command<'_>,
    review: impl FnMut(&Head, &Transition) -> Approval,
) -> Result<Output, Error> {
    let recovery = Recovery::open_existing(&guest.path, guest.key, &guest.device, proof)?;
    let pending = exchange!(service, guest.device, |invite| recovery
        .stage(&invite, command, 10, review))?;
    exchange!(service, guest.device, |invite| pending.register(&invite))
}

fn reject(_: &Head, _: &Transition) -> Approval {
    Approval::Reject
}

#[tokio::test(flavor = "current_thread")]
async fn registered_delivery_restart_and_membership_catch_up() {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (bob, b) = Guest::prepare(dir.path(), "bob", [31; 32]);
    let (carol, c) = Guest::prepare(dir.path(), "carol", [32; 32]);
    let p = OpenMlsRustCrypto::default();
    let (signer, alice, credential) = identity(b"alice");
    let admin = Device::generate().unwrap();
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut group = MlsGroup::new(&p, &signer, &config, credential).unwrap();
    let (_, welcome, _) = group.add_members(&p, &signer, &[b, c]).unwrap();
    group.merge_pending_commit(&p).unwrap();
    let wire = welcome.to_bytes().unwrap();
    let auth = group.epoch_authenticator().as_slice().try_into().unwrap();
    let head = Head::from_roster(&verified_roster(&group, &alice).unwrap(), 0);
    let view = View::initial(
        &head,
        &[
            (alice.clone(), Role::Admin),
            (bob.pin.clone(), Role::Member),
            (carol.pin.clone(), Role::Member),
        ],
    )
    .unwrap();
    let host = Device::generate().unwrap();
    let mut sender = bob.join(&wire, &host, &view, auth);
    let mut receiver = carol.join(&wire, &host, &view, auth);
    let operator = Operator::provision(
        Store::open(&dir.path().join("operator"), [33; 32]).unwrap(),
        &host,
        view.clone(),
        &[
            (alice.clone(), admin.fingerprint()),
            (bob.pin.clone(), bob.device.fingerprint()),
            (carol.pin.clone(), carol.device.fingerprint()),
        ],
    )
    .unwrap();
    let mut client = Client::new(
        admin.clone(),
        host.fingerprint(),
        view.group_id(),
        alice.clone(),
        1,
    )
    .unwrap();
    let mut service = Service { host, operator };
    run(&mut service, &bob, &mut sender, Command::Sync, reject)
        .await
        .unwrap();
    run(&mut service, &carol, &mut receiver, Command::Sync, reject)
        .await
        .unwrap();

    let stale = sender.record.clone();
    let fork = Guest {
        path: dir.path().join("stale"),
        key: bob.key,
        pin: bob.pin.clone(),
        device: bob.device.clone(),
    };
    std::fs::copy(&bob.path, &fork.path).unwrap();
    let body = b"confirmed only after registration";
    let Output::Outgoing { id, wire } = run(
        &mut service,
        &bob,
        &mut sender,
        Command::Send { id: 7, body },
        reject,
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(id, 7);
    let mut old = Evidence {
        record: stale,
        interrupt_after_acceptance: false,
    };
    assert_eq!(
        run(&mut service, &bob, &mut old, Command::Retry(7), reject)
            .await
            .err(),
        Some(Error::Local(durable::Error::Stale))
    );
    // Roll back both local inputs: live registration still refuses them.
    assert_eq!(
        run(&mut service, &fork, &mut old, Command::Sync, reject)
            .await
            .err(),
        Some(Error::Unconfirmed)
    );
    // Equal counters on a different branch must fail the local seal check.
    Vault::open_existing(&fork.path, fork.key, old.record.revision())
        .unwrap()
        .transact(|_, _| Ok(()))
        .unwrap();
    let mut exact = Evidence {
        record: sender.record.clone(),
        interrupt_after_acceptance: false,
    };
    assert_eq!(
        run(&mut service, &fork, &mut exact, Command::Sync, reject)
            .await
            .err(),
        Some(Error::Local(durable::Error::Aborted))
    );
    let Output::Outgoing { wire: retry, .. } =
        run(&mut service, &bob, &mut sender, Command::Retry(7), reject)
            .await
            .unwrap()
    else {
        panic!()
    };
    assert!(wire == retry);

    // Lose the final host installation immediately after the live operator
    // accepted the inbox and ratchet revision. No plaintext is returned.
    receiver.interrupt_after_acceptance = true;
    assert_eq!(
        run(
            &mut service,
            &carol,
            &mut receiver,
            Command::Receive(&wire),
            reject
        )
        .await
        .err(),
        Some(Error::Uncertain)
    );
    assert!(receiver.record.awaiting_registration());
    let Output::Incoming {
        sender: from,
        id,
        body: clear,
    } = run(&mut service, &carol, &mut receiver, Command::Inbox, reject)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(from == bob.pin && id == 7 && clear.as_slice() == body);
    run(
        &mut service,
        &carol,
        &mut receiver,
        Command::ClearInbox { sender: &from, id },
        reject,
    )
    .await
    .unwrap();
    let before = receiver.record.revision();
    assert_eq!(
        run(
            &mut service,
            &carol,
            &mut receiver,
            Command::Receive(&retry),
            reject
        )
        .await
        .err(),
        Some(Error::Local(durable::Error::Aborted))
    );
    assert_eq!(receiver.record.revision(), before);

    // A new MLS generation can still repeat an application ID. Persist the
    // sender-specific floor even after the accepted inbox entry is cleared.
    let mut aad = b"MLSAPP01".to_vec();
    aad.extend(view.revision().to_be_bytes());
    aad.extend(15u64.to_be_bytes());
    let mut incoming = || {
        group.set_aad(aad.clone());
        group
            .create_message(&p, &signer, b"same id")
            .unwrap()
            .to_bytes()
            .unwrap()
    };
    let first = incoming();
    let duplicate = incoming();
    assert!(first != duplicate);
    let accepted = run(
        &mut service,
        &bob,
        &mut sender,
        Command::Receive(&first),
        reject,
    )
    .await
    .unwrap();
    assert!(matches!(accepted,Output::Incoming { sender: ref who, id:15,.. } if who == &alice));
    run(
        &mut service,
        &bob,
        &mut sender,
        Command::ClearInbox {
            sender: &alice,
            id: 15,
        },
        reject,
    )
    .await
    .unwrap();
    assert_eq!(
        run(
            &mut service,
            &bob,
            &mut sender,
            Command::Receive(&duplicate),
            reject
        )
        .await
        .err(),
        Some(Error::Local(durable::Error::Aborted))
    );

    // Bob misses a public role change followed by Alice's encrypted update.
    let role = ordering::Proposal::role(bob.pin.clone(), Role::Admin);
    let promoted = exchange!(service, admin, |invite| client.select(&invite, &view, role)).unwrap();
    let update = group
        .self_update(&p, &signer, LeafNodeParameters::default())
        .unwrap();
    let update_wire = update.commit().to_bytes().unwrap();
    let proposal = ordering::Proposal::self_update(alice.clone(), update_wire.clone()).unwrap();
    let updated = exchange!(service, admin, |invite| client.select(
        &invite,
        &promoted.current,
        proposal
    ))
    .unwrap();
    group.merge_pending_commit(&p).unwrap();
    let updated_head = Head::from_roster(&verified_roster(&group, &alice).unwrap(), 2);
    assert!(updated.current.matches_public_head(&updated_head));
    assert!(updated.current.approved() == promoted.current.approved());
    let before = sender.record.revision();
    let deny_update = |_: &Head, step: &Transition| {
        if step.action() == Action::SelfUpdated {
            Approval::Reject
        } else {
            Approval::Accept
        }
    };
    assert_eq!(
        run(&mut service, &bob, &mut sender, Command::Sync, deny_update)
            .await
            .err(),
        Some(Error::Local(durable::Error::Aborted))
    );
    assert_eq!(sender.record.revision(), before);
    assert!(sender.record.view() == &view);

    // The operator accepts the updated epoch, but the host loses the final
    // witness write. Keep only the serialized awaiting record across restart.
    let approve_update = |base: &Head, step: &Transition| {
        assert!(step.actor() == &alice);
        match step.action() {
            Action::RoleChanged(Role::Admin) if base == &head && step.subject() == &bob.pin => {
                Approval::Accept
            }
            Action::SelfUpdated
                if promoted.current.matches_public_head(base)
                    && step.subject() == &alice
                    && step.commit() == update_wire =>
            {
                Approval::Accept
            }
            _ => Approval::Reject,
        }
    };
    sender.interrupt_after_acceptance = true;
    assert_eq!(
        run(
            &mut service,
            &bob,
            &mut sender,
            Command::Sync,
            approve_update
        )
        .await
        .err(),
        Some(Error::Uncertain)
    );
    assert!(sender.record.awaiting_registration());
    assert_eq!(sender.record.revision(), before + 1);
    assert!(sender.record.view() == &updated.current);
    let saved = zeroize::Zeroizing::new(serde_json::to_vec(&sender.record).unwrap());
    drop(sender);
    let floor = service.operator.generation();
    drop(service.operator);
    service.operator = Operator::resume(
        Store::open_existing(&dir.path().join("operator"), [33; 32]).unwrap(),
        &service.host,
        view.group_id(),
        floor,
    )
    .unwrap();
    let mut sender = Evidence {
        record: serde_json::from_slice(&saved).unwrap(),
        interrupt_after_acceptance: false,
    };

    // A subsequent removal must use the verified post-update authenticator.
    let index = group
        .members()
        .find(|m| m.signature_key.as_slice() == carol.pin.signing_key())
        .unwrap()
        .index;
    let (commit, _, _) = group.remove_members(&p, &signer, &[index]).unwrap();
    let exact = commit.to_bytes().unwrap();
    let proposal =
        ordering::Proposal::membership(carol.pin.clone(), Action::Removed, exact.clone()).unwrap();
    let removed = exchange!(service, admin, |invite| client.select(
        &invite,
        &updated.current,
        proposal
    ))
    .unwrap();
    group.merge_pending_commit(&p).unwrap();
    assert_eq!(
        run(&mut service, &carol, &mut receiver, Command::Sync, reject)
            .await
            .err(),
        Some(Error::Ordering(ordering::Error::Removed))
    );
    assert_eq!(
        run(&mut service, &bob, &mut sender, Command::Retry(7), reject)
            .await
            .err(),
        Some(Error::SyncRequired)
    );
    let before = sender.record.revision();
    assert_eq!(
        run(&mut service, &bob, &mut sender, Command::Sync, reject)
            .await
            .err(),
        Some(Error::Local(durable::Error::Aborted))
    );
    assert_eq!(sender.record.revision(), before);
    let approve = |base: &Head, step: &Transition| {
        assert!(step.actor() == &alice);
        match step.action() {
            Action::Removed
                if base == &updated_head
                    && step.subject() == &carol.pin
                    && step.commit() == exact =>
            {
                Approval::Accept
            }
            _ => Approval::Reject,
        }
    };
    run(&mut service, &bob, &mut sender, Command::Sync, approve)
        .await
        .unwrap();
    assert!(sender.record.view() == &removed.current);
    assert!(!sender.record.awaiting_registration());
    assert_eq!(sender.record.revision(), before + 1);
    assert_eq!(sender.record.view().epoch(), view.epoch() + 2);
    assert_eq!(
        run(&mut service, &bob, &mut sender, Command::Retry(7), reject)
            .await
            .err(),
        Some(Error::Local(durable::Error::Aborted))
    );
    run(
        &mut service,
        &bob,
        &mut sender,
        Command::ClearSent(7),
        reject,
    )
    .await
    .unwrap();
    let Output::Outgoing { wire, .. } = run(
        &mut service,
        &bob,
        &mut sender,
        Command::Send {
            id: 8,
            body: b"after removal",
        },
        reject,
    )
    .await
    .unwrap() else {
        panic!()
    };
    let msg = MlsMessageIn::tls_deserialize_exact(&wire)
        .unwrap()
        .try_into_protocol_message()
        .unwrap();
    let ProcessedMessageContent::ApplicationMessage(text) =
        group.process_message(&p, msg).unwrap().into_content()
    else {
        panic!()
    };
    assert!(text.into_bytes() == b"after removal");

    // Stop between the local commit and the request. No automatic repair
    // may register this unconfirmed candidate on a later resume.
    let recovery = Recovery::open_existing(&bob.path, bob.key, &bob.device, &mut sender).unwrap();
    let pending = exchange!(service, bob.device, |invite| recovery.stage(
        &invite,
        Command::Retry(8),
        10,
        reject
    ))
    .unwrap();
    drop(pending);
    assert_eq!(
        run(&mut service, &bob, &mut sender, Command::Retry(8), reject)
            .await
            .err(),
        Some(Error::Unconfirmed)
    );
}
