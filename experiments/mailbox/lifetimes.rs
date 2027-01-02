//! Sequential client processes with a disposable publication per direction.
use super::*;
use crate::queue::Status;
use iarsee_private_store::Error;

#[path = "service_lifetimes.rs"]
mod service_lifetimes;

const FILTER: &str =
    "queue::checkpoint::inbox::lifetimes::nonoverlapping_clients_deliver_one_prekey_message";
const FOLDER: &str = "IARSEE_TEST_MAILBOX_LIFETIMES";
const PUBLISH: u8 = 41;
const DEPOSIT: u8 = 42;
const RECEIVE: u8 = 43;
const MISSING: u8 = 44;
const WRONG_KEY: u8 = 45;
const WRONG_PIN: u8 = 46;
const PUBLISH_WITH_OTHER_PIN: u8 = 47;
const LOSE_ACK: u8 = 48;
const REQUEST: u8 = 49;
const ANSWER: u8 = 50;
const READ_REPLY: u8 = 51;
const REPLY: &[u8] = b"Confirmed: I received your message.";
type Key = [u8; 32];

// Trusted fixture provisioning uses separate stores. Neither identity comes
// from the queue, the Welcome or the sender of an unauthenticated request.
fn provision(path: &Path, key: &Key, value: &impl Serialize) {
    let mut store = Store::open(path, *key).unwrap();
    let bytes = serde_json::to_vec(value).unwrap();
    assert_eq!(store.commit(0, &bytes).unwrap(), 1);
}

fn trusted<T: serde::de::DeserializeOwned>(path: &Path, key: &Key) -> T {
    let store = Store::open_existing(path, *key).unwrap();
    let (revision, bytes) = store.read().unwrap().unwrap();
    assert_eq!(revision, 1);
    serde_json::from_slice(&bytes).unwrap()
}

fn restore(path: &Path, key: &Key, expected: &Pin) -> Result<Device, Error> {
    let mut store = Store::open_existing(path, *key)?;
    Device::take_publication(&mut store, expected)
}

fn deposit(dir: &Path, key: &Key, from: &Device, to: &Pin, package: &[u8], body: &[u8]) {
    // Both routes deliberately use ID 1.
    let wire = from.seal(to, package, 1, body).unwrap();
    let mut mailbox = Mailbox::new(from.pin(), to.clone());
    assert_eq!(mailbox.put(from.caller(), &wire), Ok(Status::Stored));
    let writer = Writer::create(&dir.join("queue.sqlite"), key, mailbox).unwrap();
    assert_eq!(writer.commit().unwrap(), 1);
}

fn accept_once(
    dir: &Path,
    private: &Key,
    transport: &Key,
    history: &Key,
    from: &Pin,
    to: &Pin,
    body: &[u8],
) -> Device {
    let queue = dir.join("queue.sqlite");
    let inbox = dir.join("inbox.sqlite");
    let checkpoint = dir.join("publication.sqlite");
    assert!(matches!(
        Writer::reopen(&queue, transport, to, from, 30),
        Err(Error::InvalidSnapshot)
    ));
    let mut writer = Writer::reopen(&queue, transport, from, to, 30).unwrap();
    assert_eq!(writer.revision, 1);
    let recipient = restore(&checkpoint, private, to).unwrap();
    assert!(recipient.pin() == *to);
    let spent = Store::open_existing(&checkpoint, *private).unwrap();
    let (revision, marker) = spent.read().unwrap().unwrap();
    assert!(revision == 2 && marker == b"spent");

    initialize(&inbox, history, &writer.mailbox);
    let ack = Inbox::accept(&inbox, history, &writer.mailbox, &recipient).unwrap();
    assert_eq!(ack.0.id, 1);
    stage_ack(&mut writer, &recipient.session(), from, &ack).unwrap();
    assert_eq!(writer.commit().unwrap(), 2);
    let reopened = Writer::reopen(&queue, transport, from, to, 31).unwrap();
    assert_eq!(reopened.revision, 2);
    assert!(reopened.mailbox.peek(recipient.caller()).unwrap().is_none());
    let store = Store::open_existing(&inbox, *history).unwrap();
    let (revision, saved) = Inbox::read(&store, from, to).unwrap();
    assert_eq!((revision, saved.records.len()), (4, 1));
    assert!(matches!(saved.receive, Receive::Ready));
    assert!(saved.records[0].wire == ack.0 && saved.records[0].body == body);
    recipient
}

fn exchange(dir: &Path, role: u8, keys: &[Key]) {
    let reverse = dir.join("return");
    let sender = dir.join("sender.sqlite");
    let offer = dir.join("offer.sqlite");
    match (role, keys) {
        (REQUEST, [public, identity, transport, return_private, return_public]) => {
            let (bob, package): (Pin, Vec<u8>) = trusted(&offer, public);
            let alice = Device::new("alice");
            let original = alice.pin();
            provision(&sender, identity, &original);
            deposit(dir, transport, &alice, &bob, &package, TEXT);

            std::fs::create_dir(&reverse).unwrap();
            let mut store =
                Store::open(&reverse.join("publication.sqlite"), *return_private).unwrap();
            let publication = alice.publish_fresh(&mut store);
            assert!(publication.0 == original);
            provision(&reverse.join("offer.sqlite"), return_public, &publication);
        }
        (
            ANSWER,
            [
                private,
                public,
                identity,
                transport,
                history,
                offer_key,
                inbound,
            ],
        ) => {
            let alice: Pin = trusted(&sender, identity);
            let (bob, _): (Pin, Vec<u8>) = trusted(&offer, public);
            let (target, package): (Pin, Vec<u8>) =
                trusted(&reverse.join("offer.sqlite"), offer_key);
            assert!(target == alice);
            // Only the restored Bob can reply, after the request and ACK are durable.
            let recipient = accept_once(dir, private, transport, history, &alice, &bob, TEXT);
            deposit(&reverse, inbound, &recipient, &alice, &package, REPLY);
        }
        (READ_REPLY, [public, identity, private, inbound, history]) => {
            // Both pins come from the original direction's trusted stores.
            let alice: Pin = trusted(&sender, identity);
            let (bob, _): (Pin, Vec<u8>) = trusted(&offer, public);
            accept_once(&reverse, private, inbound, history, &bob, &alice, REPLY);
        }
        _ => panic!("invalid exchange phase"),
    }
}

fn phase(dir: &Path, role: u8, keys: &[Key]) {
    let checkpoint = dir.join("publication.sqlite");
    let offer = dir.join("offer.sqlite");
    let sender = dir.join("sender.sqlite");
    let queue = dir.join("queue.sqlite");
    let inbox = dir.join("inbox.sqlite");
    let alternate = dir.join("other-pin.sqlite");
    match (role, keys) {
        (REQUEST | ANSWER | READ_REPLY, _) => exchange(dir, role, keys),
        (PUBLISH | PUBLISH_WITH_OTHER_PIN, [private, public, extra @ ..]) => {
            assert!(std::fs::read_dir(dir).unwrap().next().is_none());
            assert!(Store::open_existing(&checkpoint, *private).is_err());
            assert!(!checkpoint.exists());
            let mut store = Store::open(&checkpoint, *private).unwrap();
            let publication = Device::publish_once(&mut store);
            provision(&offer, public, &publication);
            if role == PUBLISH_WITH_OTHER_PIN {
                // Independently provision a different device with the same label.
                // The depositor still receives the original, valid offer.
                provision(&alternate, &extra[0], &Device::new("bob").pin());
            }
        }
        (DEPOSIT, [public, identity, transport]) => {
            assert!(matches!(
                Store::open_existing(&checkpoint, *public),
                Err(Error::AuthenticationFailed)
            ));
            let (bob, package): (Pin, Vec<u8>) = trusted(&offer, public);
            let alice = Device::new("alice");
            provision(&sender, identity, &alice.pin());
            deposit(dir, transport, &alice, &bob, &package, TEXT);
        }
        (RECEIVE | LOSE_ACK, [private, public, identity, transport, history]) => {
            let alice: Pin = trusted(&sender, identity);
            let (bob, _): (Pin, Vec<u8>) = trusted(&offer, public);
            let mut writer = Writer::reopen(&queue, transport, &alice, &bob, 30).unwrap();
            assert_eq!(writer.revision, 1);
            let recipient = restore(&checkpoint, private, &bob).unwrap();
            if role == RECEIVE {
                let mut spent = Store::open_existing(&checkpoint, *private).unwrap();
                assert!(matches!(
                    Device::take_publication(&mut spent, &bob),
                    Err(Error::InvalidSnapshot)
                ));
            }
            let head = writer.mailbox.peek(recipient.caller()).unwrap().unwrap();
            assert_eq!(head.id, 1);
            initialize(&inbox, history, &writer.mailbox);
            let ack = Inbox::accept(&inbox, history, &writer.mailbox, &recipient).unwrap();
            assert!(&ack.0 == head);
            let session = recipient.session();
            drop(recipient);
            let ack = if role == LOSE_ACK {
                // Lose the staged removal after durable inbox confirmation.
                // The broker keeps its session, but no device or ACK survives.
                stage_ack(&mut writer, &session, &alice, &ack).unwrap();
                assert!(writer.mailbox.peek(session.caller()).unwrap().is_none());
                drop(writer);
                drop(ack);

                writer = Writer::reopen(&queue, transport, &alice, &bob, 31).unwrap();
                assert_eq!(writer.revision, 1);
                assert_eq!(writer.mailbox.metrics().pending, 1);
                // A fresh recipient process gets the inbox key, pins and head
                // only. Its protected receipt must authorize this exact retry.
                restart(&inbox, history, &writer.mailbox, &session)
                    .unwrap()
                    .expect("lost ACK must leave the accepted head pending")
            } else {
                ack
            };
            stage_ack(&mut writer, &session, &alice, &ack).unwrap();
            assert_eq!(writer.commit().unwrap(), 2);

            let reopened = Writer::reopen(&queue, transport, &alice, &bob, 31).unwrap();
            assert_eq!(reopened.revision, 2);
            assert!(reopened.mailbox.peek(session.caller()).unwrap().is_none());
            let store = Store::open_existing(&inbox, *history).unwrap();
            let (revision, saved) = Inbox::read(&store, &alice, &bob).unwrap();
            assert_eq!((revision, saved.records.len()), (4, 1));
            assert!(matches!(saved.receive, Receive::Ready));
            assert!(saved.records[0].wire == ack.0 && saved.records[0].body == TEXT);
        }
        (MISSING | WRONG_KEY | WRONG_PIN, [supplied, public, identity, transport, extra @ ..]) => {
            let alice: Pin = trusted(&sender, identity);
            let (bob, _): (Pin, Vec<u8>) = trusted(&offer, public);
            let pending = || {
                let writer = Writer::reopen(&queue, transport, &alice, &bob, 30).unwrap();
                assert_eq!(writer.revision, 1);
                assert_eq!(writer.mailbox.metrics().pending, 1);
                // Inspect the fixture's durable queue without issuing a session.
                writer.mailbox.pending[0].envelope.clone()
            };
            let original = pending();
            assert_eq!(original.id, 1);
            match role {
                MISSING => {
                    assert!(matches!(
                        restore(&checkpoint, supplied, &bob),
                        Err(Error::Database(_))
                    ));
                    assert!(!checkpoint.try_exists().unwrap());
                }
                WRONG_KEY => {
                    assert!(matches!(
                        restore(&checkpoint, supplied, &bob),
                        Err(Error::AuthenticationFailed)
                    ));
                }
                WRONG_PIN => {
                    let other: Pin = trusted(&alternate, &extra[0]);
                    assert!(other.signing_key() != bob.signing_key());
                    assert!(matches!(
                        restore(&checkpoint, supplied, &other),
                        Err(Error::InvalidSnapshot)
                    ));
                    // Inspect only the tombstone. Never retry with the original pin.
                    let spent = Store::open_existing(&checkpoint, *supplied).unwrap();
                    let (revision, bytes) = spent.read().unwrap().unwrap();
                    assert_eq!(revision, 2);
                    assert!(bytes == b"spent");
                }
                _ => unreachable!(),
            }
            assert!(!inbox.try_exists().unwrap());
            assert!(pending() == original);
        }
        _ => panic!("invalid fixture phase"),
    }
}

fn run(dir: &Path, role: u8, keys: &[&Key]) {
    let mut input = Zeroizing::new(vec![role]);
    for key in keys {
        input.extend_from_slice(*key);
    }
    // Allow the broker to time out and reap its nested recipient first.
    let timeout = if role == LOSE_ACK {
        TIMEOUT * 2
    } else {
        TIMEOUT
    };
    let deadline = Instant::now() + timeout;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", FILTER])
        .env(FOLDER, dir.file_name().unwrap())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let sent = timed_io(deadline, move || pipe.write_all(&input));
    let status = finish_restart(&mut child, deadline).expect("client timed out");
    assert!(sent.is_some());
    assert_eq!(status.code(), Some(i32::from(role)));
}

#[test]
fn nonoverlapping_clients_deliver_one_prekey_message() {
    if let Some(folder) = std::env::var_os(FOLDER) {
        assert!(std::env::args_os().skip(1).eq(["--exact", FILTER]));
        let name = folder.to_str().unwrap();
        assert!(
            name.starts_with(".tmp")
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(folder);
        assert!(std::fs::symlink_metadata(&dir).unwrap().is_dir());
        let (role, keys) = timed_io(Instant::now() + TIMEOUT, || {
            let mut input = std::io::stdin().lock();
            let mut role = [0];
            input.read_exact(&mut role)?;
            let count = match role[0] {
                PUBLISH => 2,
                DEPOSIT | PUBLISH_WITH_OTHER_PIN => 3,
                MISSING | WRONG_KEY => 4,
                RECEIVE | WRONG_PIN | LOSE_ACK | REQUEST | READ_REPLY => 5,
                ANSWER => 7,
                _ => return Err(std::io::Error::other("unknown client role")),
            };
            let mut keys = Zeroizing::new(vec![[0; 32]; count]);
            for key in keys.iter_mut() {
                input.read_exact(key)?;
            }
            assert_eq!(input.read(&mut [0])?, 0);
            Ok((role[0], keys))
        })
        .expect("client input failed or timed out");
        phase(&dir, role, &keys);
        drop(keys);
        std::process::exit(i32::from(role));
    }

    scenario(RECEIVE);
}

#[test]
fn nonoverlapping_clients_exchange_authenticated_reply() {
    let (dir, _) = database();
    let dir = dir.path();
    // All nine secrets are per-store wrapping keys. No client state crosses the pipe.
    let (bob_private, bob_offer, alice_pin_key) = (secret(), secret(), secret());
    let (alice_private, alice_offer) = (secret(), secret());
    let (outbound, inbound, bob_history, alice_history) = (secret(), secret(), secret(), secret());
    run(dir, PUBLISH, &[&bob_private, &bob_offer]);
    run(
        dir,
        REQUEST,
        &[
            &bob_offer,
            &alice_pin_key,
            &outbound,
            &alice_private,
            &alice_offer,
        ],
    );
    run(
        dir,
        ANSWER,
        &[
            &bob_private,
            &bob_offer,
            &alice_pin_key,
            &outbound,
            &bob_history,
            &alice_offer,
            &inbound,
        ],
    );
    run(
        dir,
        READ_REPLY,
        &[
            &bob_offer,
            &alice_pin_key,
            &alice_private,
            &inbound,
            &alice_history,
        ],
    );
}

#[test]
fn nonoverlapping_clients_retry_lost_ack_from_durable_receipt() {
    scenario(LOSE_ACK);
}

#[test]
fn nonoverlapping_clients_refuse_missing_checkpoint() {
    scenario(MISSING);
}

#[test]
fn nonoverlapping_clients_refuse_wrong_wrapping_key() {
    scenario(WRONG_KEY);
}

#[test]
fn nonoverlapping_clients_burn_checkpoint_on_trusted_pin_mismatch() {
    scenario(WRONG_PIN);
}

fn scenario(outcome: u8) {
    // Only paths and storage wrapping keys survive between reaped children.
    let (dir, _) = database();
    let (private, public, identity, transport, auxiliary) =
        (secret(), secret(), secret(), secret(), secret());
    // The fifth key wraps either the alternate pin or the successful inbox.
    if outcome == WRONG_PIN {
        run(
            dir.path(),
            PUBLISH_WITH_OTHER_PIN,
            &[&private, &public, &auxiliary],
        );
    } else {
        run(dir.path(), PUBLISH, &[&private, &public]);
    }
    run(dir.path(), DEPOSIT, &[&public, &identity, &transport]);
    if matches!(outcome, RECEIVE | WRONG_PIN | LOSE_ACK) {
        run(
            dir.path(),
            outcome,
            &[&private, &public, &identity, &transport, &auxiliary],
        );
        return;
    }
    if outcome == MISSING {
        std::fs::remove_file(dir.path().join("publication.sqlite")).unwrap();
    }
    let supplied = if outcome == WRONG_KEY {
        secret()
    } else {
        private
    };
    run(
        dir.path(),
        outcome,
        &[&supplied, &public, &identity, &transport],
    );
}
