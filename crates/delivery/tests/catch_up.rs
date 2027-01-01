#![cfg(not(target_family = "wasm"))]

use iarsee_delivery::{
    Binding, Delivery, Error, InboundStatus, MAX_PENDING, OutboundStatus, Outgoing, REPLAY_WINDOW,
};
use iarsee_private_store::Store;
use tempfile::TempDir;

// Independent test inputs stand in for a reviewed conversation and two vaults.
const ALICE: Binding = Binding {
    room: [1; 32],
    local_pin: [2; 32],
    peer_pin: [3; 32],
};
const BOB: Binding = Binding {
    room: ALICE.room,
    local_pin: ALICE.peer_pin,
    peer_pin: ALICE.local_pin,
};
const ALICE_KEY: [u8; 32] = [4; 32];
const BOB_KEY: [u8; 32] = [5; 32];

fn pair() -> (TempDir, Delivery, Delivery) {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let alice = Store::open(&dir.path().join("alice.sqlite"), ALICE_KEY).unwrap();
    let bob = Store::open(&dir.path().join("bob.sqlite"), BOB_KEY).unwrap();
    (
        dir,
        Delivery::open(alice, ALICE, true).unwrap(),
        Delivery::open(bob, BOB, true).unwrap(),
    )
}

fn resume(dir: &TempDir) -> (Delivery, Delivery) {
    let alice = Store::open_existing(&dir.path().join("alice.sqlite"), ALICE_KEY).unwrap();
    let bob = Store::open_existing(&dir.path().join("bob.sqlite"), BOB_KEY).unwrap();
    // Review both roles against the fixture before either client can replay.
    assert_eq!(Delivery::inspect_binding(&alice).unwrap(), ALICE);
    assert_eq!(Delivery::inspect_binding(&bob).unwrap(), BOB);
    (
        Delivery::open(alice, ALICE, false).unwrap(),
        Delivery::open(bob, BOB, false).unwrap(),
    )
}

fn queue(sender: &mut Delivery, sequence: u64, body: &[u8]) {
    let attempt = u128::from(sequence).to_be_bytes();
    assert_eq!(
        sender.enqueue(sequence, attempt, body, false).unwrap(),
        OutboundStatus::Queued
    );
}

fn submit(sender: &mut Delivery, receiver: &mut Delivery, item: &Outgoing) -> InboundStatus {
    assert_eq!(
        sender.mark_submitted(item.sequence).unwrap(),
        OutboundStatus::Submitted
    );
    receiver
        .receive(item.sequence, item.body.as_bytes())
        .unwrap()
}

// The caller explicitly retries the reopened outbox, including submitted items.
fn replay(sender: &mut Delivery, receiver: &mut Delivery) -> Vec<(u64, InboundStatus)> {
    let mut results = Vec::new();
    for item in sender.checkpoint().unwrap().pending {
        let status = submit(sender, receiver, &item);
        results.push((item.sequence, status));
        assert_eq!(
            sender.acknowledge(item.sequence).unwrap(),
            OutboundStatus::Acknowledged
        );
    }
    results
}

fn assert_caught_up(sender: &Delivery, receiver: &Delivery, bodies: &[&[u8]]) {
    let sent = sender.checkpoint().unwrap();
    let received = receiver.checkpoint().unwrap();
    let count = bodies.len() as u64;
    assert!(sent.pending.is_empty());
    assert_eq!(sent.next_sequence, count + 1);
    assert_eq!(sent.submitted_through, count);
    assert_eq!(sent.acknowledged_through, count);
    assert_eq!(received.inbound_through, count);
    assert_eq!(received.inbound_replay.len(), bodies.len());
    for (index, message) in received.inbound_replay.iter().enumerate() {
        assert_eq!(message.sequence, index as u64 + 1);
        assert_eq!(message.body.as_bytes(), bodies[index]);
    }
}

#[test]
fn both_clients_recover_at_each_commit_boundary() {
    use InboundStatus::{Accepted, Duplicate};

    let (dir, mut alice, mut bob) = pair();
    queue(&mut alice, 1, b"one");
    queue(&mut alice, 2, b"two");
    queue(&mut alice, 3, b"three");
    queue(&mut bob, 1, b"first");
    queue(&mut bob, 2, b"second");
    drop((alice, bob));

    // Queued, but no attempt could have reached Bob yet.
    let (mut alice, bob) = resume(&dir);
    assert_eq!(alice.checkpoint().unwrap().submitted_through, 0);
    assert!(matches!(alice.acknowledge(1), Err(Error::NotSubmitted)));
    alice.mark_submitted(1).unwrap();
    drop((alice, bob));

    // Intent committed, then interrupted before the first handoff.
    let (mut alice, mut bob) = resume(&dir);
    let sent = alice.checkpoint().unwrap();
    assert_eq!(sent.submitted_through, 1);
    assert_eq!(bob.checkpoint().unwrap().inbound_through, 0);
    assert_eq!(submit(&mut alice, &mut bob, &sent.pending[0]), Accepted);
    drop((alice, bob)); // Bob committed receipt; his ACK was lost.

    let (mut alice, mut bob) = resume(&dir);
    let before = bob.checkpoint().unwrap();
    assert_eq!(before.inbound_through, 1);
    assert_eq!(before.inbound_replay[0].body.as_bytes(), b"one");
    let sent = alice.checkpoint().unwrap();
    assert_eq!(sent.acknowledged_through, 0);
    assert_eq!(submit(&mut alice, &mut bob, &sent.pending[0]), Duplicate);
    assert_eq!(bob.checkpoint().unwrap().revision, before.revision);
    alice.acknowledge(1).unwrap();
    drop((alice, bob)); // The replacement ACK committed before the restart.

    let (mut alice, mut bob) = resume(&dir);
    assert_eq!(alice.checkpoint().unwrap().acknowledged_through, 1);
    assert_eq!(replay(&mut alice, &mut bob), [(2, Accepted), (3, Accepted)]);
    assert_eq!(replay(&mut bob, &mut alice), [(1, Accepted), (2, Accepted)]);
    drop((alice, bob));

    let (mut alice, mut bob) = resume(&dir);
    assert!(replay(&mut alice, &mut bob).is_empty());
    assert!(replay(&mut bob, &mut alice).is_empty());
    assert_caught_up(&alice, &bob, &[b"one", b"two", b"three"]);
    assert_caught_up(&bob, &alice, &[b"first", b"second"]);
}

#[test]
fn changed_binding_conflicting_bytes_and_gaps_leave_recovery_intact() {
    let (dir, mut alice, mut bob) = pair();
    for sequence in 1..=3 {
        queue(&mut alice, sequence, &sequence.to_be_bytes());
        alice.mark_submitted(sequence).unwrap();
    }
    let sent = alice.checkpoint().unwrap();
    assert_eq!(
        submit(&mut alice, &mut bob, &sent.pending[0]),
        InboundStatus::Accepted
    );
    let received = bob.checkpoint().unwrap();
    drop((alice, bob));

    for changed in [
        Binding {
            peer_pin: [9; 32],
            ..ALICE
        },
        Binding {
            room: [9; 32],
            ..ALICE
        },
    ] {
        let store = Store::open_existing(&dir.path().join("alice.sqlite"), ALICE_KEY).unwrap();
        assert_ne!(Delivery::inspect_binding(&store).unwrap(), changed);
        assert!(matches!(
            Delivery::open(store, changed, false),
            Err(Error::BindingMismatch)
        ));
    }

    let (mut alice, mut bob) = resume(&dir);
    assert!(matches!(
        bob.receive(1, b"changed"),
        Err(Error::SequenceConflict)
    ));
    let third = &alice.checkpoint().unwrap().pending[2];
    assert!(matches!(
        bob.receive(third.sequence, third.body.as_bytes()),
        Err(Error::SequenceGap {
            expected: 2,
            actual: 3
        })
    ));
    assert!(matches!(
        alice.acknowledge(2),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    drop((alice, bob));

    let (mut alice, mut bob) = resume(&dir);
    assert_eq!(alice.checkpoint().unwrap().revision, sent.revision);
    assert_eq!(bob.checkpoint().unwrap().revision, received.revision);
    assert_eq!(
        replay(&mut alice, &mut bob),
        [
            (1, InboundStatus::Duplicate),
            (2, InboundStatus::Accepted),
            (3, InboundStatus::Accepted),
        ]
    );
}

#[test]
fn a_full_outbox_survives_loss_of_every_ack() {
    let (dir, mut alice, mut bob) = pair();
    let last = MAX_PENDING as u64;
    for sequence in 1..=last {
        queue(&mut alice, sequence, &sequence.to_be_bytes());
    }
    for item in alice.checkpoint().unwrap().pending {
        assert_eq!(submit(&mut alice, &mut bob, &item), InboundStatus::Accepted);
    }
    drop((alice, bob));

    let (mut alice, mut bob) = resume(&dir);
    let next = last + 1;
    let attempt = u128::from(next).to_be_bytes();
    assert!(matches!(
        alice.enqueue(next, attempt, &next.to_be_bytes(), false),
        Err(Error::OutboxFull)
    ));
    let revision = bob.checkpoint().unwrap().revision;
    assert_eq!(
        replay(&mut alice, &mut bob),
        (1..=last)
            .map(|seq| (seq, InboundStatus::Duplicate))
            .collect::<Vec<_>>()
    );
    assert_eq!(bob.checkpoint().unwrap().revision, revision);
    queue(&mut alice, next, &next.to_be_bytes());
    assert_eq!(
        replay(&mut alice, &mut bob),
        [(next, InboundStatus::Accepted)]
    );
    drop((alice, bob));

    let (alice, mut bob) = resume(&dir);
    assert_eq!(alice.checkpoint().unwrap().acknowledged_through, next);
    let received = bob.checkpoint().unwrap();
    assert_eq!(received.inbound_through, next);
    assert_eq!(received.inbound_replay.len(), REPLAY_WINDOW);
    assert_eq!(received.inbound_replay[0].sequence, 2);
    assert!(matches!(
        bob.receive(1, &1u64.to_be_bytes()),
        Err(Error::ReplayExpired)
    ));
    assert_eq!(
        bob.receive(2, &2u64.to_be_bytes()).unwrap(),
        InboundStatus::Duplicate
    );
    assert_eq!(bob.checkpoint().unwrap().revision, received.revision);
}
