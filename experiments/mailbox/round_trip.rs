//! Two independent one-way mailboxes, with a reply after durable acceptance.
use super::*;
use crate::queue::{Error, Status};
use std::path::PathBuf;

struct Database {
    _dir: tempfile::TempDir,
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl Database {
    fn new() -> Self {
        let (_dir, path) = database();
        Self {
            _dir,
            path,
            key: secret(),
        }
    }
}

struct Route {
    sender: Pin,
    recipient: Pin,
    session: Session,
    queue: Database,
    inbox: Database,
}

impl Route {
    fn pair(from: &Device, to: &Device) -> Self {
        let route = Self {
            sender: from.pin(),
            recipient: to.pin(),
            session: to.session(),
            queue: Database::new(),
            inbox: Database::new(),
        };
        let empty = Mailbox::new(from.pin(), to.pin());
        initialize(&route.inbox.path, &route.inbox.key, &empty);
        let writer = Writer::create(&route.queue.path, &route.queue.key, empty).unwrap();
        assert_eq!(writer.commit().unwrap(), 1);
        route
    }

    fn reopen(&self, now: u64) -> Writer {
        Writer::reopen(
            &self.queue.path,
            &self.queue.key,
            &self.sender,
            &self.recipient,
            now,
        )
        .unwrap()
    }

    fn send(&self, from: &Device, package: &[u8], body: &[u8]) -> Envelope {
        // Deliberately collide the IDs: neither route can identify an ACK by ID alone.
        let wire = from.seal(&self.recipient, package, 1, body).unwrap();
        let mut writer = self.reopen(0);
        assert_eq!(
            writer.mailbox.put(self.session.caller(), &wire),
            Err(Error::Unauthorized)
        );
        assert_eq!(writer.mailbox.put(from.caller(), &wire), Ok(Status::Stored));
        assert!(matches!(
            writer.mailbox.peek(from.caller()),
            Err(Error::Unauthorized)
        ));
        assert_eq!(writer.commit().unwrap(), 2);
        wire
    }

    fn accept_and_lose_ack(&self, to: &Device, reverse: &Self, wire: &Envelope) {
        // Each route's simulated clock starts at its own enqueue, well within TTL.
        let queue = &self.queue;
        Mailbox::restart_checkpoint(
            &queue.path,
            &queue.key,
            &self.sender,
            &self.recipient,
            30,
            2,
        );
        assert!(matches!(
            Writer::reopen(&queue.path, &queue.key, &self.recipient, &self.sender, 30),
            Err(iarsee_private_store::Error::InvalidSnapshot)
        ));
        let mut writer = self.reopen(30);
        assert_eq!(writer.revision, 3);
        assert!(writer.mailbox.peek(to.caller()).unwrap() == Some(wire));
        let other = &reverse.inbox;
        assert!(matches!(
            Inbox::accept(&other.path, &other.key, &writer.mailbox, to),
            Err(Failure::Route)
        ));
        let ack = Inbox::accept(&self.inbox.path, &self.inbox.key, &writer.mailbox, to).unwrap();
        assert!(ack.0 == *wire);
        assert_eq!(
            stage_ack(&mut writer, &reverse.session, &self.sender, &ack),
            Err(Failure::Route)
        );
        stage_ack(&mut writer, &self.session, &self.sender, &ack).unwrap();
        assert!(writer.mailbox.peek(to.caller()).unwrap().is_none());
        // Drop the staged removal and ACK request without a queue commit.
    }

    fn recover_ack(&self) -> AckRequest {
        let writer = self.reopen(60);
        assert_eq!(writer.revision, 3);
        let inbox = &self.inbox;
        restart(&inbox.path, &inbox.key, &writer.mailbox, &self.session)
            .unwrap()
            .expect("accepted head still pending after lost ACK")
    }

    fn retry(&self, ack: &AckRequest, other_ack: &AckRequest) {
        let mut writer = self.reopen(60);
        let inbox = &self.inbox;
        assert_eq!(ack.0.id, other_ack.0.id);
        assert_eq!(
            Inbox::reconcile(
                &inbox.path,
                &inbox.key,
                &self.sender,
                &self.recipient,
                Some(&other_ack.0)
            ),
            Err(Failure::Conflict)
        );
        assert_eq!(
            stage_ack(&mut writer, &self.session, &self.recipient, ack),
            Err(Failure::Route)
        );
        assert_eq!(
            stage_ack(&mut writer, &self.session, &self.sender, other_ack),
            Err(Failure::Conflict)
        );
        stage_ack(&mut writer, &self.session, &self.sender, ack).unwrap();
        assert_eq!(writer.commit().unwrap(), 4);
    }

    fn check_history(&self, wire: &Envelope, body: &[u8]) {
        let store = Store::open_existing(&self.inbox.path, *self.inbox.key).unwrap();
        let (revision, saved) = Inbox::read(&store, &self.sender, &self.recipient).unwrap();
        assert_eq!((revision, saved.records.len()), (4, 1));
        assert!(matches!(saved.receive, Receive::Ready));
        assert!(saved.records[0].wire == *wire && saved.records[0].body == body);
    }
}

#[test]
fn bidirectional_delivery_retries_lost_acks_after_restart() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let outbound = Route::pair(&alice, &bob);
    let inbound = Route::pair(&bob, &alice);
    let stores = [
        &outbound.queue,
        &outbound.inbox,
        &inbound.queue,
        &inbound.inbox,
    ];
    for store in stores {
        for other in stores {
            if store.path != other.path {
                assert!(matches!(
                    Store::open_existing(&store.path, *other.key),
                    Err(iarsee_private_store::Error::AuthenticationFailed)
                ));
            }
        }
    }
    let for_alice = alice.publish().unwrap();
    let for_bob = bob.publish().unwrap();

    // Absence is simulated. Idle devices keep their signer, in-memory MLS
    // provider and private KeyPackage state. The harness retains both sessions,
    // four independent store keys, public pins and expected ciphertexts.
    let question = b"Meet at the station?";
    let request = outbound.send(&alice, &for_bob, question);
    outbound.accept_and_lose_ack(&bob, &inbound, &request);
    outbound.check_history(&request, question);

    let answer = b"Yes, at noon.";
    let reply = inbound.send(&bob, &for_alice, answer);
    drop(bob);
    inbound.accept_and_lose_ack(&alice, &outbound, &reply);
    drop(alice);

    // Both heads are pending. Derive each retry from its own restarted inbox.
    let first = outbound.recover_ack();
    let second = inbound.recover_ack();
    assert!(first.0 == request && second.0 == reply);
    outbound.retry(&first, &second);
    inbound.retry(&second, &first);
    for (route, ack, body) in [
        (&outbound, first, question.as_slice()),
        (&inbound, second, answer.as_slice()),
    ] {
        let mut writer = route.reopen(61);
        assert_eq!(writer.revision, 4);
        let head = writer.mailbox.peek(route.session.caller()).unwrap();
        assert!(head.is_none());
        let inbox = &route.inbox;
        let decision = restart(&inbox.path, &inbox.key, &writer.mailbox, &route.session).unwrap();
        assert!(decision.is_none());
        assert_eq!(
            stage_ack(&mut writer, &route.session, &route.sender, &ack),
            Err(Failure::Conflict)
        );
        route.check_history(&ack.0, body);
    }
}
