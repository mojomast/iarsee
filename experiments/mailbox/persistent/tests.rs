use super::*;
use crate::queue::{Mailbox, Status};
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
    from: TempDir,
    package: Vec<u8>,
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
            from,
            package,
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

    fn sender(&self, revision: u64) -> Endpoint {
        Endpoint::open_existing(
            self.from.path(),
            &[1; 32],
            &[2; 32],
            Role::Sender,
            Some(&self.service),
            revision,
        )
        .unwrap()
    }

    fn next(&self, sender_rev: u64, recipient_rev: u64, action: Action, id: u64) -> Envelope {
        let delivery = self
            .sender(sender_rev)
            .review_transition(Action::Retire)
            .unwrap()
            .delivery();
        let verified = {
            let mut ep = self.open(recipient_rev);
            let review = ep.review_transition(action).unwrap();
            assert_eq!(review.action(), action);
            assert!(review.bindings() == (&self.recipient, &self.sender, self.service.as_str()));
            let verified = review.delivery();
            review
                .confirm(&self.sender, &self.service, delivery)
                .unwrap();
            assert_eq!(ep.replay_floor(), Ok(delivery.0));
            verified
        };
        let package = {
            let mut ep = self.open(recipient_rev + 1);
            assert_eq!(ep.state(), Ok(State::Published));
            if action == Action::Rotate {
                let previous = ep.snapshot.latest().unwrap().clone();
                assert_eq!(
                    ep.accept(previous.clone()),
                    Ok(Delivery::Recovered(delivery.0))
                );
                assert!(ep.confirm_head(&previous).is_ok());
                assert!(ep.review_prune(ep.receipt_ids().unwrap().len()).is_err());
            }
            let mut replay = self.wire.clone();
            replay.id = id;
            assert_eq!(ep.accept(replay), Err(Failure::Conflict));
            assert_eq!(ep.revision(), recipient_rev + 1);
            ep.publish().unwrap()
        };
        assert!(package != self.package);
        self.sender(sender_rev)
            .review_transition(Action::Retire)
            .unwrap()
            .confirm(&self.recipient, &self.service, verified)
            .unwrap();
        {
            let mut sender = self.sender(sender_rev + 1);
            assert_eq!(sender.state(), Ok(State::Ready));
            assert_eq!(
                sender.seal(&self.package, id, b"spent"),
                Err(Failure::Conflict)
            );
            assert_eq!(
                sender.seal(&package, verified.0, b"stale"),
                Err(Failure::Conflict)
            );
            sender.seal(&package, id, &[id as u8; 4096]).unwrap();
        }
        self.sender(sender_rev + 2).sealed().unwrap().1.clone()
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
fn expiry_alone_neither_retires_nor_rotates() {
    let f = Fixture::new();
    let mut queue = Mailbox::new(f.sender.pin.clone(), f.recipient.pin.clone());
    queue.put(f.sender.pin.bound_caller(), &f.wire).unwrap();
    queue.advance(crate::queue::TTL_SECONDS).unwrap();
    assert!(
        queue
            .peek(f.recipient.pin.bound_caller())
            .unwrap()
            .is_none()
    );
    let (used, delivery) = {
        let mut sender = f.sender(3);
        assert!(sender.sealed().unwrap().1 == &f.wire);
        let review = sender.review_transition(Action::Retire).unwrap();
        (review.publication_used().unwrap(), review.delivery())
    };
    {
        let mut recipient = f.open(3);
        assert!(recipient.publish().unwrap() == f.package);
        assert!(recipient.review_withdrawal((used.0, [0; 32])).is_err());
        let review = recipient.review_withdrawal(used).unwrap();
        assert_eq!(review.publication_used(), used);
        assert_eq!(
            review.confirm(&f.recipient, &f.service),
            Err(Failure::Route)
        );
        assert_eq!(recipient.revision(), 3);
        recipient
            .review_withdrawal(used)
            .unwrap()
            .confirm(&f.sender, &f.service)
            .unwrap();
    }
    let package = {
        let mut recipient = f.open(4);
        assert_eq!(recipient.replay_floor(), Ok(7));
        assert_eq!(recipient.accept(f.wire.clone()), Err(Failure::Conflict));
        assert!(recipient.confirm_head(&f.wire).is_err());
        assert!(recipient.receipt_ids().unwrap().is_empty());
        assert!(recipient.review_withdrawal((8, used.1)).is_err());
        recipient.publish().unwrap()
    };
    let next = {
        let mut sender = f.sender(3);
        sender
            .review_transition(Action::Retire)
            .unwrap()
            .confirm(&f.recipient, &f.service, delivery)
            .unwrap();
        sender.seal(&package, 8, b"next").unwrap();
        sender.sealed().unwrap().1.clone()
    };
    assert_eq!(f.open(4).accept(next), Ok(Delivery::Accepted(8)));
}

#[test]
fn retire_then_exit_child() {
    use std::io::Read;
    if std::env::var_os("MAILBOX_RETIRE_CHILD").is_none() {
        return;
    }
    let dir = std::env::current_dir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    assert_eq!(dir.parent(), Some(root.as_path()));
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".tmp")
    );
    let (peer, service, delivery): (Binding, String, (u64, [u8; 32])) =
        serde_json::from_reader(std::io::stdin().lock().take(32 * 1024)).unwrap();
    let mut sender =
        Endpoint::open_existing(&dir, &[1; 32], &[2; 32], Role::Sender, Some(&service), 3).unwrap();
    sender
        .review_transition(Action::Retire)
        .unwrap()
        .confirm(&peer, &service, delivery)
        .unwrap();
    // No destructors, no handoff of the reference or in-memory review.
    std::process::exit(73);
}

#[test]
fn retirement_survives_exit_before_recipient_withdrawal() {
    use std::process::{Command, Stdio};
    let f = Fixture::new();
    let mut queue = Mailbox::new(f.sender.pin.clone(), f.recipient.pin.clone());
    queue.put(f.sender.pin.bound_caller(), &f.wire).unwrap();
    queue.advance(crate::queue::TTL_SECONDS).unwrap();
    {
        let mut sender = f.sender(3);
        assert!(
            sender
                .retired_publications(&f.recipient, &f.service)
                .unwrap()
                .is_empty()
        );
        let delivery = sender.review_transition(Action::Retire).unwrap().delivery();
        drop(sender);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "persistent::tests::retire_then_exit_child"])
            .current_dir(f.from.path())
            .env("MAILBOX_RETIRE_CHILD", "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(
            child.stdin.take().unwrap(),
            &(&f.recipient, &f.service, delivery),
        )
        .unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(73));
    }
    let used = {
        let sender = f.sender(4);
        assert_eq!(sender.state(), Ok(State::Ready));
        assert!(sender.sealed().is_err());
        assert_eq!(
            sender.retired_publications(&f.sender, &f.service),
            Err(Failure::Route)
        );
        assert_eq!(
            sender.retired_publications(&f.recipient, &f.sender.card),
            Err(Failure::Route)
        );
        let pairs = sender
            .retired_publications(&f.recipient, &f.service)
            .unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, 7);
        assert_eq!(sender.revision(), 4);
        pairs[0]
    };
    {
        let mut recipient = f.open(3);
        assert!(
            recipient
                .retired_publications(&f.sender, &f.service)
                .is_err()
        );
        assert!(recipient.publish().unwrap() == f.package);
        recipient
            .review_withdrawal(used)
            .unwrap()
            .confirm(&f.sender, &f.service)
            .unwrap();
    }
    let fresh = f.open(4).publish().unwrap();
    assert!(fresh != f.package);
    {
        let mut sender = f.sender(4);
        assert_eq!(
            sender.seal(&f.package, 39, b"spent"),
            Err(Failure::Conflict)
        );
        sender.seal(&fresh, 39, b"after crash").unwrap();
    }
    {
        let sender = f.sender(5);
        assert_eq!(
            sender
                .retired_publications(&f.recipient, &f.service)
                .unwrap(),
            vec![used]
        );
        queue
            .put(f.sender.pin.bound_caller(), sender.sealed().unwrap().1)
            .unwrap();
    }
    let head = queue
        .peek(f.recipient.pin.bound_caller())
        .unwrap()
        .unwrap()
        .clone();
    assert_eq!(f.open(4).accept(head.clone()), Ok(Delivery::Accepted(39)));
    let verified = {
        let mut recipient = f.open(6);
        assert!(recipient.read_accepted(39).unwrap().as_slice() == b"after crash");
        assert!(recipient.read_accepted(7).is_err());
        let ack = recipient.confirm_head(&head).unwrap();
        queue.ack(f.recipient.pin.bound_caller(), ack.1).unwrap();
        recipient
            .review_transition(Action::Rotate)
            .unwrap()
            .delivery()
    };
    f.sender(5)
        .review_transition(Action::Retire)
        .unwrap()
        .confirm(&f.recipient, &f.service, verified)
        .unwrap();
    let pairs = f
        .sender(6)
        .retired_publications(&f.recipient, &f.service)
        .unwrap();
    assert_eq!(pairs, vec![used, (39, head.package_reference().unwrap())]);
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

#[test]
fn reviewed_rotation_capacity_and_pruning_keep_latest_ack() {
    let f = Fixture::new();
    assert_eq!(f.open(3).accept(f.wire.clone()), Ok(Delivery::Accepted(7)));
    let mut rev = 5;
    let mut latest = f.wire.clone();
    for id in 8..=10 {
        let next = f.next(3 + 2 * (id - 8), rev, Action::Rotate, id);
        let mut recipient = f.open(rev + 1);
        assert_eq!(recipient.accept(next.clone()), Ok(Delivery::Accepted(id)));
        assert!(recipient.confirm_head(&latest).is_err());
        assert!(recipient.read_accepted(7).unwrap().as_slice() == b"synthetic body");
        latest = next;
        rev += 3;
    }
    let mut ep = f.open(rev);
    assert_eq!(ep.receipt_ids(), Ok(vec![7, 8, 9, 10]));
    assert!(matches!(
        ep.review_transition(Action::Rotate),
        Err(Failure::Full)
    ));
    assert!(ep.review_prune(MAX_RECEIPTS).is_err());
    let mut stale = f.open(rev);
    let review = stale.review_prune(1).unwrap();
    {
        let prune = ep.review_prune(2).unwrap();
        assert_eq!(
            prune.selected().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![7, 8]
        );
    }
    assert_eq!(ep.revision(), rev);
    assert_eq!(
        ep.review_prune(2)
            .unwrap()
            .confirm(&f.recipient, &f.service),
        Err(Failure::Route)
    );
    ep.review_prune(2)
        .unwrap()
        .confirm(&f.sender, &f.service)
        .unwrap();
    assert_eq!(
        review.confirm(&f.sender, &f.service),
        Err(Failure::Conflict)
    );
    drop(stale);
    drop(ep);
    let mut ep = f.open(rev + 1);
    assert_eq!(ep.receipt_ids(), Ok(vec![9, 10]));
    assert_eq!(ep.replay_floor(), Ok(10));
    assert!(ep.read_accepted(7).is_err());
    assert!(ep.read_accepted(9).unwrap().as_slice() == [9; 4096]);
    assert!(ep.confirm_head(&latest).is_ok());
    assert_eq!(ep.accept(f.wire.clone()), Err(Failure::Conflict));
    drop(ep);
    let next = f.next(9, rev + 1, Action::Rotate, 11);
    assert_eq!(f.open(rev + 2).accept(next), Ok(Delivery::Accepted(11)));
}

#[test]
fn interrupted_opening_requires_verified_replacement_and_newer_id() {
    let f = Fixture::new();
    f.open(3).begin_open(f.wire.clone()).unwrap();
    {
        let mut ep = f.open(4);
        assert!(ep.review_transition(Action::Rotate).is_err());
        let review = ep.review_transition(Action::Replace).unwrap();
        let (id, mut digest) = review.delivery();
        digest[0] ^= 1;
        assert_eq!(
            review.confirm(&f.sender, &f.service, (id, digest)),
            Err(Failure::Conflict)
        );
        assert_eq!(ep.state(), Ok(State::Opening(7)));
        assert!(ep.publish().is_err());
    }
    let next = f.next(3, 4, Action::Replace, 8);
    {
        let mut recipient = f.open(5);
        assert_eq!(recipient.accept(f.wire.clone()), Err(Failure::Conflict));
        assert!(recipient.confirm_head(&f.wire).is_err());
        assert_eq!(recipient.accept(next.clone()), Ok(Delivery::Accepted(8)));
    }
    let ep = f.open(7);
    assert!(ep.confirm_head(&next).is_ok());
    assert_eq!(ep.receipt_ids(), Ok(vec![8]));
    assert!(ep.read_accepted(7).is_err());
}
