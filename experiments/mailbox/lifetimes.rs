//! One publication, one deposit and one delivery in sequential test processes.
use super::*;
use crate::queue::Status;
use iarsee_private_store::Error;

const FILTER: &str =
    "queue::checkpoint::inbox::lifetimes::nonoverlapping_clients_deliver_one_prekey_message";
const FOLDER: &str = "IARSEE_TEST_MAILBOX_LIFETIMES";
const PUBLISH: u8 = 41;
const DEPOSIT: u8 = 42;
const RECEIVE: u8 = 43;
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

fn phase(dir: &Path, role: u8, keys: &[Key]) {
    let checkpoint = dir.join("publication.sqlite");
    let offer = dir.join("offer.sqlite");
    let sender = dir.join("sender.sqlite");
    let queue = dir.join("queue.sqlite");
    let inbox = dir.join("inbox.sqlite");
    match (role, keys) {
        (PUBLISH, [private, public]) => {
            assert!(std::fs::read_dir(dir).unwrap().next().is_none());
            assert!(Store::open_existing(&checkpoint, *private).is_err());
            assert!(!checkpoint.exists());
            let mut store = Store::open(&checkpoint, *private).unwrap();
            let publication = Device::publish_once(&mut store);
            provision(&offer, public, &publication);
        }
        (DEPOSIT, [public, identity, transport]) => {
            assert!(matches!(
                Store::open_existing(&checkpoint, *public),
                Err(Error::AuthenticationFailed)
            ));
            let (bob, package): (Pin, Vec<u8>) = trusted(&offer, public);
            let alice = Device::new("alice");
            provision(&sender, identity, &alice.pin());
            let wire = alice.seal(&bob, &package, 1, TEXT).unwrap();
            let mut mailbox = Mailbox::new(alice.pin(), bob);
            assert_eq!(mailbox.put(alice.caller(), &wire), Ok(Status::Stored));
            let writer = Writer::create(&queue, transport, mailbox).unwrap();
            assert_eq!(writer.commit().unwrap(), 1);
        }
        (RECEIVE, [private, public, identity, transport, history]) => {
            let alice: Pin = trusted(&sender, identity);
            let (bob, _): (Pin, Vec<u8>) = trusted(&offer, public);
            let mut writer = Writer::reopen(&queue, transport, &alice, &bob, 30).unwrap();
            assert_eq!(writer.revision, 1);
            let recipient = {
                let mut store = Store::open_existing(&checkpoint, *private).unwrap();
                Device::take_publication(&mut store, &bob).unwrap()
            };
            let mut spent = Store::open_existing(&checkpoint, *private).unwrap();
            assert!(matches!(
                Device::take_publication(&mut spent, &bob),
                Err(Error::InvalidSnapshot)
            ));
            let head = writer.mailbox.peek(recipient.caller()).unwrap().unwrap();
            assert_eq!(head.id, 1);
            initialize(&inbox, history, &writer.mailbox);
            let ack = Inbox::accept(&inbox, history, &writer.mailbox, &recipient).unwrap();
            assert!(&ack.0 == head);
            let session = recipient.session();
            drop(recipient);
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
        _ => panic!("invalid fixture phase"),
    }
}

fn run(dir: &Path, role: u8, keys: &[&Key]) {
    let mut input = Zeroizing::new(vec![role]);
    for key in keys {
        input.extend_from_slice(*key);
    }
    let deadline = Instant::now() + TIMEOUT;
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
                DEPOSIT => 3,
                RECEIVE => 5,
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

    // Only paths and storage wrapping keys survive between reaped children.
    let (dir, _) = database();
    let (private, public, identity, transport, history) =
        (secret(), secret(), secret(), secret(), secret());
    run(dir.path(), PUBLISH, &[&private, &public]);
    run(dir.path(), DEPOSIT, &[&public, &identity, &transport]);
    run(
        dir.path(),
        RECEIVE,
        &[&private, &public, &identity, &transport, &history],
    );
}
