use super::*;
use crate::queue::{Mailbox, Status};
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
    service: String,
    sender: Binding,
    recipient: Binding,
    wire: Envelope,
}

impl Fixture {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&root).unwrap();
        let from = tempfile::tempdir_in(&root).unwrap();
        let dir = tempfile::tempdir_in(&root).unwrap();
        let sender = Endpoint::create(from.path(), &[1; 32], &[2; 32], Role::Sender, "one")
            .unwrap()
            .binding()
            .clone();
        let service = Device::generate().unwrap().card();
        let (recipient, package) = {
            let mut ep =
                Endpoint::create(dir.path(), &[3; 32], &[4; 32], Role::Recipient, "two").unwrap();
            ep.review(sender.clone(), &service)
                .unwrap()
                .confirm()
                .unwrap();
            (ep.binding().clone(), ep.publish().unwrap())
        };
        let wire = {
            let mut ep =
                Endpoint::open_existing(from.path(), &[1; 32], &[2; 32], Role::Sender, None, 1)
                    .unwrap();
            ep.review(recipient.clone(), &service)
                .unwrap()
                .confirm()
                .unwrap();
            ep.seal(&package, 7, b"synthetic body").unwrap();
            ep.sealed().unwrap().1.clone()
        };
        let retry = Endpoint::open_existing(
            from.path(),
            &[1; 32],
            &[2; 32],
            Role::Sender,
            Some(&service),
            3,
        )
        .unwrap();
        assert!(retry.sealed().unwrap().1 == &wire);
        Self {
            dir,
            service,
            sender,
            recipient,
            wire,
        }
    }

    fn open(&self, revision: u64) -> Endpoint {
        Endpoint::open_existing(
            self.dir.path(),
            &[3; 32],
            &[4; 32],
            Role::Recipient,
            Some(&self.service),
            revision,
        )
        .unwrap()
    }
}

#[test]
fn nonoverlapping_delivery_and_exact_receipt_recovery() {
    let f = Fixture::new();
    let mut queue = Mailbox::new(f.sender.pin.clone(), f.recipient.pin.clone());
    let from = || f.sender.pin.bound_caller();
    let to = || f.recipient.pin.bound_caller();
    assert_eq!(queue.put(from(), &f.wire), Ok(Status::Stored));
    assert_eq!(queue.put(from(), &f.wire), Ok(Status::AlreadyPending));
    let head = queue.peek(to()).unwrap().unwrap().clone();
    let mut stale = f.open(3);
    assert_eq!(f.open(3).accept(head.clone()), Ok(Delivery::Accepted(7)));
    assert_eq!(stale.accept(head.clone()), Err(Failure::Conflict));
    assert!(stale.publish().is_err());
    drop(stale);
    let mut ep = f.open(5);
    assert_eq!(ep.state(), Ok(State::Accepted(7)));
    assert_eq!(ep.accept(head.clone()), Ok(Delivery::Recovered(7)));
    assert_eq!(ep.revision(), 5);
    assert!(ep.publish().is_err());
    assert!(ep.read_accepted(7).unwrap().as_slice() == b"synthetic body");
    let mut other = head.clone();
    other.message[0] ^= 1;
    assert!(ep.confirm_head(&other).is_err());
    assert_eq!(ep.accept(other), Err(Failure::Conflict));
    let ack = ep.confirm_head(&head).unwrap();
    queue.ack(to(), ack.1).unwrap();
    assert!(queue.peek(to()).unwrap().is_none());
}

#[test]
fn interruption_after_reservation_never_reinstalls_the_bundle() {
    let f = Fixture::new();
    f.open(3).begin_open(f.wire.clone()).unwrap();
    let mut ep = f.open(4);
    assert_eq!(ep.state(), Ok(State::Opening(7)));
    assert_eq!(ep.accept(f.wire.clone()), Err(Failure::NeedsNewSession));
    assert!(ep.publish().is_err());
    assert!(ep.confirm_head(&f.wire).is_err());
    assert_eq!(ep.revision(), 4);
}

#[test]
fn failed_mls_open_locks_publication_across_restart() {
    let f = Fixture::new();
    let mut invalid = f.wire.clone();
    invalid.id += 1;
    assert_eq!(f.open(3).accept(invalid), Err(Failure::NeedsNewSession));
    let mut ep = f.open(4);
    assert_eq!(ep.state(), Ok(State::Opening(8)));
    assert!(ep.publish().is_err());
    assert_eq!(ep.accept(f.wire.clone()), Err(Failure::NeedsNewSession));
    assert!(ep.read_accepted(7).is_err());
    assert!(ep.confirm_head(&f.wire).is_err());
}
