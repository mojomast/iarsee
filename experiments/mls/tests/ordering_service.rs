#![cfg(not(target_family = "wasm"))]

use iarsee_direct::Device;
use iarsee_private_store::Store;
use irc_mls_feasibility::authority::{
    Current, Refusal, ReviewedAuthority, ReviewedRecord, Unconfirmed,
};
use irc_mls_feasibility::membership::{
    Action, Head, Membership, Pin,
    Role::{self, Admin, Member},
    Roster, VERSION,
};
use irc_mls_feasibility::ordering::*;
use std::{net::Ipv4Addr, num::NonZeroU64};
use zeroize::Zeroizing;

const GROUP: &[u8] = b"room";
const LOOP: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn pin(n: u8) -> Pin {
    Pin::new(&[n], &[n; 32]).unwrap()
}
fn device() -> Device {
    Device::generate().unwrap()
}
fn active() -> Roster {
    Roster::new(GROUP, 5, &[88; 32], [pin(1), pin(2)]).unwrap()
}
fn initial() -> View {
    View::initial(
        &Head::from_roster(&active(), 0),
        &[(pin(1), Admin), (pin(2), Admin)],
    )
    .unwrap()
}
fn client(host: &Device, peer: &Device, local: Pin) -> Client {
    Client::new(peer.clone(), host.fingerprint(), GROUP, local, 1).unwrap()
}

// Each request opens a new pinned, single-use connection, including retries.
macro_rules! rpc {
    ($service:ident, $host:ident, $peer:ident, $client:ident, $method:ident $(, $arg:expr)* $(,)?) => {{
        let listener = $service.listen(&$host, LOOP, &$peer.card()).await.unwrap();
        let invite = listener.invitation();
        let server = tokio::time::timeout(std::time::Duration::from_secs(10), listener.serve(&mut $service));
        let (served, response) = tokio::join!(server, $client.$method(&invite $(,$arg)*));
        served.expect("loopback request timed out").unwrap();
        response
    }};
}

#[tokio::test(flavor = "current_thread")]
async fn competing_writers_reopen_replay_and_retention() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let (host, a, b) = (device(), device(), device());
    let mut service = Operator::provision(
        Store::open(&path, [1; 32]).unwrap(),
        &host,
        initial(),
        &[(pin(1), a.fingerprint()), (pin(2), b.fingerprint())],
    )
    .unwrap();
    let mut other = Operator::resume(
        Store::open_existing(&path, [1; 32]).unwrap(),
        &host,
        GROUP,
        1,
    )
    .unwrap();
    let mut alice = client(&host, &a, pin(1));
    let mut bob = client(&host, &b, pin(2));
    let base = rpc!(service, host, a, alice, current).unwrap().current;
    let change = Proposal::role(pin(2), Member);
    let winner = rpc!(service, host, a, alice, select, &base, change.clone()).unwrap();
    assert_eq!(winner.outcome, Outcome::Applied);
    assert_eq!(winner.current.epoch(), 5);
    assert_eq!(winner.current.role(&pin(2)), Some(Member));
    assert_eq!(
        rpc!(
            other,
            host,
            b,
            bob,
            select,
            &base,
            Proposal::role(pin(1), Member)
        )
        .err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        rpc!(
            other,
            host,
            b,
            bob,
            select,
            &winner.current,
            Proposal::role(pin(2), Admin)
        )
        .err(),
        Some(Error::NotAdmin)
    );
    assert_eq!(
        rpc!(
            service,
            host,
            a,
            alice,
            select,
            &winner.current,
            Proposal::role(pin(1), Member)
        )
        .err(),
        Some(Error::LastAdmin)
    );
    drop(service);
    let mut service = Operator::resume(
        Store::open_existing(&path, [1; 32]).unwrap(),
        &host,
        GROUP,
        2,
    )
    .unwrap();
    let retry = rpc!(service, host, a, alice, select, &base, change.clone()).unwrap();
    assert_eq!(retry.outcome, Outcome::Replayed);
    assert_eq!(retry.generation, 2);
    assert!(retry.suffix == winner.suffix);
    let mut cursor = retry.current;
    for i in 1..RETENTION {
        let role = if i % 2 == 1 { Admin } else { Member };
        cursor = rpc!(
            service,
            host,
            a,
            alice,
            select,
            &cursor,
            Proposal::role(pin(2), role)
        )
        .unwrap()
        .current;
    }
    let catchup = rpc!(other, host, b, bob, since, &base).unwrap();
    assert_eq!(catchup.suffix.len(), RETENTION);
    let mut replay = base.clone();
    for step in catchup.suffix {
        replay = replay.successor(&step).unwrap();
    }
    assert!(replay == cursor);
    rpc!(service, host, a, alice, select, &cursor, change.clone()).unwrap();
    assert_eq!(
        rpc!(other, host, b, bob, since, &base).err(),
        Some(Error::RetentionGap)
    );
    assert_eq!(
        rpc!(service, host, a, alice, select, &base, change).err(),
        Some(Error::RetentionGap)
    );
    assert_eq!(
        rpc!(other, host, b, bob, since, &winner.current)
            .unwrap()
            .suffix
            .len(),
        RETENTION
    );
}

struct Review {
    head: Head,
    approved: Vec<(Pin, Role)>,
    exact: Zeroizing<Vec<u8>>,
    local: Pin,
}

impl ReviewedAuthority for Review {
    fn reviewed(&mut self, group: &[u8], local: &Pin) -> Result<ReviewedRecord<'_>, Unconfirmed> {
        if group != GROUP || local != &self.local {
            return Err(Unconfirmed::Conflicting);
        }
        Ok(ReviewedRecord {
            current: Current {
                head: &self.head,
                approved: &self.approved,
                local: &self.local,
                record_revision: NonZeroU64::new(2).unwrap(),
            },
            exact: &self.exact,
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn exact_local_review_and_independent_remote_floors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("operator");
    let backup = dir.path().join("old");
    let (host, a, b) = (device(), device(), device());
    let base = initial();
    let mut service = Operator::provision(
        Store::open(&path, [2; 32]).unwrap(),
        &host,
        base.clone(),
        &[(pin(1), a.fingerprint()), (pin(2), b.fingerprint())],
    )
    .unwrap();
    let mut alice = client(&host, &a, pin(1));
    let mut local = Store::open(&dir.path().join("host"), [3; 32]).unwrap();
    let mut policy = Membership::new(VERSION, active(), &base.approved()).unwrap();
    let old = Zeroizing::new(policy.encode_checkpoint(&active()).unwrap());
    local.commit(0, &old).unwrap();
    rpc!(service, host, a, alice, register, &base, 1).unwrap();
    drop(service);
    std::fs::copy(&path, &backup).unwrap();
    let mut service = Operator::resume(
        Store::open_existing(&path, [2; 32]).unwrap(),
        &host,
        GROUP,
        2,
    )
    .unwrap();
    policy
        .invite(&policy.head(), &pin(1), &pin(3), 10, 60)
        .unwrap();
    let mut review = Review {
        head: policy.head(),
        approved: base.approved(),
        local: pin(1),
        exact: Zeroizing::new(policy.encode_checkpoint(&active()).unwrap()),
    };
    local.commit(1, &review.exact).unwrap();
    let (rev, bytes) = local.read().unwrap().unwrap();
    let bytes = Zeroizing::new(bytes);
    rpc!(service, host, a, alice, register, &base, rev).unwrap();
    assert_eq!(
        rpc!(service, host, a, alice, register, &base, 1).err(),
        Some(Error::StaleRecord)
    );
    assert_eq!(
        rpc!(
            service,
            host,
            a,
            alice,
            reopen,
            &mut review,
            active(),
            (1, &old)
        )
        .err(),
        Some(ReopenError::Ordering(Error::StaleRecord))
    );
    assert_eq!(
        rpc!(
            service,
            host,
            a,
            alice,
            reopen,
            &mut review,
            active(),
            (rev, &old)
        )
        .err(),
        Some(ReopenError::Review(Refusal::RecordMismatch))
    );
    rpc!(
        service,
        host,
        a,
        alice,
        reopen,
        &mut review,
        active(),
        (rev, &bytes)
    )
    .unwrap();
    let floor = alice.generation();
    assert_eq!(
        Operator::resume(
            Store::open_existing(&backup, [2; 32]).unwrap(),
            &host,
            GROUP,
            floor
        )
        .err(),
        Some(Error::Rollback)
    );
    let mut rolled = Operator::resume(
        Store::open_existing(&backup, [2; 32]).unwrap(),
        &host,
        GROUP,
        2,
    )
    .unwrap();
    assert_eq!(
        rpc!(rolled, host, a, alice, current).err(),
        Some(Error::Rollback)
    );
    rpc!(
        service,
        host,
        a,
        alice,
        select,
        &base,
        Proposal::role(pin(2), Member)
    )
    .unwrap();
    assert_eq!(
        rpc!(
            service,
            host,
            a,
            alice,
            reopen,
            &mut review,
            active(),
            (rev, &bytes)
        )
        .err(),
        Some(ReopenError::Ordering(Error::StaleRecord))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn no_implicit_pairing_or_offline_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let (host, a, b) = (device(), device(), device());
    let mut service = Operator::provision(
        Store::open(&dir.path().join("log"), [4; 32]).unwrap(),
        &host,
        initial(),
        &[(pin(1), a.fingerprint()), (pin(2), b.fingerprint())],
    )
    .unwrap();
    let mut impostor = client(&host, &b, pin(1));
    assert_eq!(
        rpc!(service, host, b, impostor, current).err(),
        Some(Error::WrongDevice)
    );
    let mut wrong = Client::new(a.clone(), host.fingerprint(), b"other", pin(1), 1).unwrap();
    assert_eq!(
        rpc!(service, host, a, wrong, current).err(),
        Some(Error::WrongGroup)
    );
    assert_eq!(
        service.listen(&host, LOOP, &device().card()).await.err(),
        Some(Error::WrongDevice)
    );
    let mut alice = client(&host, &a, pin(1));
    let rogue = iarsee_direct::Host::bind(&device(), LOOP, &a.card())
        .await
        .unwrap();
    assert_eq!(
        alice.current(&rogue.invitation()).await.err(),
        Some(Error::WrongOperator)
    );
    let expired = service
        .listen(&host, LOOP, &a.card())
        .await
        .unwrap()
        .invitation();
    assert_eq!(
        alice.current(&expired).await.err(),
        Some(Error::Unavailable)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn successor_orders_encrypted_creator_removal_then_fresh_admission() {
    use irc_mls_feasibility::active::verified_roster;
    use openmls::prelude::{self as mls, tls_codec::Deserialize as _};
    use openmls_basic_credential::SignatureKeyPair;
    use openmls_rust_crypto::OpenMlsRustCrypto;
    const SUITE: mls::Ciphersuite = mls::Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
    let participant = |name: &[u8]| {
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let credential = mls::CredentialWithKey {
            credential: mls::BasicCredential::new(name.to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        let pin = Pin::new(name, &signer.to_public_vec()).unwrap();
        (OpenMlsRustCrypto::default(), signer, credential, pin)
    };
    let (pa, sa, ca, alice_pin) = participant(b"successor");
    let (pb, sb, cb, bob_pin) = participant(b"creator");
    let config = mls::MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .build();
    let mut creator = mls::MlsGroup::new(&pb, &sb, &config, cb.clone()).unwrap();
    let package = mls::KeyPackage::builder()
        .build(SUITE, &pa, &sa, ca)
        .unwrap();
    let (_, welcome, _) = creator
        .add_members(&pb, &sb, &[package.key_package().clone()])
        .unwrap();
    creator.merge_pending_commit(&pb).unwrap();
    let mls::MlsMessageBodyIn::Welcome(welcome) =
        mls::MlsMessageIn::tls_deserialize_exact(welcome.to_bytes().unwrap())
            .unwrap()
            .extract()
    else {
        panic!("missing welcome")
    };
    let config = mls::MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .build();
    let mut group = mls::StagedWelcome::new_from_welcome(&pa, &config, welcome, None)
        .unwrap()
        .into_group(&pa)
        .unwrap();
    let head = Head::from_roster(&verified_roster(&group, &alice_pin).unwrap(), 0);
    let base = View::initial(
        &head,
        &[(alice_pin.clone(), Admin), (bob_pin.clone(), Admin)],
    )
    .unwrap();
    let (host, a, b) = (device(), device(), device());
    let dir = tempfile::tempdir().unwrap();
    let mut service = Operator::provision(
        Store::open(&dir.path().join("log"), [5; 32]).unwrap(),
        &host,
        base.clone(),
        &[
            (alice_pin.clone(), a.fingerprint()),
            (bob_pin.clone(), b.fingerprint()),
        ],
    )
    .unwrap();
    let mut alice = Client::new(
        a.clone(),
        host.fingerprint(),
        base.group_id(),
        alice_pin.clone(),
        1,
    )
    .unwrap();
    let mut bob = Client::new(
        b.clone(),
        host.fingerprint(),
        base.group_id(),
        bob_pin.clone(),
        1,
    )
    .unwrap();
    rpc!(service, host, b, bob, register, &base, 7).unwrap();
    let index = creator.own_leaf_index();
    drop(creator);
    let (remove, _, _) = group.remove_members(&pa, &sa, &[index]).unwrap();
    let wire = remove.to_bytes().unwrap();
    let remove = Proposal::membership(bob_pin.clone(), Action::Removed, wire.clone()).unwrap();
    let next = rpc!(service, host, a, alice, select, &base, remove.clone())
        .unwrap()
        .current;
    group.merge_pending_commit(&pa).unwrap();
    assert!(next.matches_public_head(&Head::from_roster(
        &verified_roster(&group, &alice_pin).unwrap(),
        1
    )));
    // The ciphertext body is opaque to the operator. A different body at
    // the same position must still conflict even when the metadata matches.
    let mut different = wire.clone();
    *different.last_mut().unwrap() ^= 1;
    let rival = Proposal::membership(bob_pin.clone(), Action::Removed, different).unwrap();
    assert_eq!(
        rpc!(service, host, a, alice, select, &base, rival).err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        rpc!(service, host, b, bob, current).err(),
        Some(Error::Removed)
    );
    assert_eq!(
        alice.select("", &next, remove.clone()).await.err(),
        Some(Error::Invalid)
    );
    let package = mls::KeyPackage::builder()
        .build(SUITE, &pb, &sb, cb)
        .unwrap();
    let (add, _, _) = group
        .add_members(&pa, &sa, &[package.key_package().clone()])
        .unwrap();
    let add =
        Proposal::membership(bob_pin.clone(), Action::Admitted, add.to_bytes().unwrap()).unwrap();
    let latest = rpc!(service, host, a, alice, select, &next, add)
        .unwrap()
        .current;
    group.merge_pending_commit(&pa).unwrap();
    assert_eq!(latest.role(&bob_pin), Some(Member));
    assert_eq!(latest.epoch(), base.epoch() + 2);
    assert_eq!(
        rpc!(service, host, b, bob, since, &base).err(),
        Some(Error::Rejoined)
    );
    assert_eq!(
        rpc!(service, host, b, bob, register, &latest, 7).err(),
        Some(Error::StaleRecord)
    );
    let replay = rpc!(service, host, a, alice, select, &base, remove).unwrap();
    assert_eq!(replay.outcome, Outcome::Replayed);
    assert_eq!(replay.suffix.len(), 2);
    assert_eq!(replay.suffix[0].commit(), wire);
    assert!(replay.current == latest);
}
