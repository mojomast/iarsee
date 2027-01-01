#![cfg(not(target_family = "wasm"))]

use std::{net::Ipv4Addr, path::Path, time::Duration};

use iarsee_delivery::{Binding, Delivery, Error, InboundStatus, OutboundStatus};
use iarsee_direct::{Channel, Device, Host, inspect, join};
use iarsee_private_store::Store;
use ring::rand::{SecureRandom, SystemRandom};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

fn random_id() -> [u8; 32] {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).unwrap();
    bytes
}

fn reopen(path: &Path, key: [u8; 32], approved: Binding) -> Delivery {
    let store = Store::open_existing(path, key).unwrap();
    assert!(Delivery::inspect_binding(&store).unwrap() == approved);
    Delivery::open(store, approved, false).unwrap()
}

struct Client {
    delivery: Delivery,
    channel: Channel,
}

async fn confirm_room(channel: &mut Channel, room: [u8; 32]) -> bool {
    channel.write_all(&room).await.unwrap();
    channel.flush().await.unwrap();
    let mut remote = [0; 32];
    channel.read_exact(&mut remote).await.unwrap();
    remote == room
}

async fn connect(
    alice: &Device,
    bob: &Device,
    a: Binding,
    b: Binding,
) -> Option<(Channel, Channel, String)> {
    let host = Host::bind(alice, Ipv4Addr::LOCALHOST, &bob.card())
        .await
        .unwrap();
    let invite = host.invitation();
    let (address, host_pin, guest_pin) = inspect(&invite).unwrap();
    assert!(address.ip().is_loopback());
    if (host_pin, guest_pin) != (a.local_pin, a.peer_pin)
        || (guest_pin, host_pin) != (b.local_pin, b.peer_pin)
    {
        return None;
    }
    let (mut left, mut right) = tokio::try_join!(host.accept(), join(bob, &invite)).unwrap();
    let checked = tokio::join!(
        confirm_room(&mut left, a.room),
        confirm_room(&mut right, b.room)
    );
    (checked == (true, true)).then_some((left, right, invite))
}

impl Client {
    fn queue(&mut self, attempt: u8, body: &[u8; 5]) {
        let sequence = self.delivery.checkpoint().unwrap().next_sequence;
        assert_eq!(
            self.delivery
                .enqueue(sequence, [attempt; 16], body, false)
                .unwrap(),
            OutboundStatus::Queued
        );
    }

    // Test-only, one message in flight: a sequence and exactly five body bytes.
    async fn send_to(&mut self, peer: &mut Self) -> (u64, InboundStatus) {
        let reviewed = self.delivery.checkpoint().unwrap();
        let front = reviewed.pending.first().unwrap();
        assert_eq!(front.sequence, reviewed.acknowledged_through + 1);
        let item = self
            .delivery
            .prepare_front(reviewed.revision, front.sequence, front.attempt)
            .unwrap();
        assert!(item.body == front.body);
        let sent = self.delivery.checkpoint().unwrap();
        assert_eq!(sent.submitted_through, item.sequence);
        assert_eq!(sent.acknowledged_through + 1, item.sequence);
        self.channel.write_u64(item.sequence).await.unwrap();
        self.channel.write_all(item.body.as_bytes()).await.unwrap();
        self.channel.flush().await.unwrap();

        let sequence = peer.channel.read_u64().await.unwrap();
        let mut body = [0; 5];
        peer.channel.read_exact(&mut body).await.unwrap();
        let status = peer.delivery.receive(sequence, &body).unwrap();
        let committed = peer.delivery.checkpoint().unwrap();
        assert_eq!(committed.inbound_through, sequence);
        let last = committed.inbound_replay.last().unwrap();
        assert_eq!(last.sequence, sequence);
        assert!(last.body.as_bytes() == body);
        (sequence, status)
    }

    async fn ack_to(&mut self, peer: &mut Self) {
        let committed = self.delivery.checkpoint().unwrap().inbound_through;
        self.channel.write_u64(committed).await.unwrap();
        self.channel.flush().await.unwrap();
        let ack = peer.channel.read_u64().await.unwrap();
        assert_eq!(ack, peer.delivery.checkpoint().unwrap().pending[0].sequence);
        assert_eq!(
            peer.delivery.acknowledge(ack).unwrap(),
            OutboundStatus::Acknowledged
        );
    }
}

fn assert_recovered(delivery: Delivery, outbound: u64, inbound: &[&[u8]]) {
    let state = delivery.checkpoint().unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.next_sequence, outbound + 1);
    assert_eq!(state.submitted_through, outbound);
    assert_eq!(state.acknowledged_through, outbound);
    assert_eq!(state.inbound_through, inbound.len() as u64);
    assert_eq!(state.inbound_replay.len(), inbound.len());
    for (index, message) in state.inbound_replay.iter().enumerate() {
        assert_eq!(message.sequence, index as u64 + 1);
        assert!(message.body.as_bytes() == inbound[index]);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn recover_after_acceptance_before_ack_over_fresh_tls() {
    tokio::time::timeout(Duration::from_secs(30), catch_up())
        .await
        .expect("loopback catch-up timed out");
}

async fn catch_up() {
    use InboundStatus::{Accepted, Duplicate};

    let alice = Device::generate().unwrap();
    let bob = Device::generate().unwrap();
    let saved_alice = alice.export();
    let saved_bob = bob.export();
    // Simulated independent review, retained outside the stores and invitations.
    let a = Binding {
        room: random_id(),
        local_pin: alice.fingerprint(),
        peer_pin: bob.fingerprint(),
    };
    let b = Binding {
        room: a.room,
        local_pin: a.peer_pin,
        peer_pin: a.local_pin,
    };
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path_a = dir.path().join("alice.sqlite");
    let path_b = dir.path().join("bob.sqlite");
    let key_a = Zeroizing::new(random_id());
    let key_b = Zeroizing::new(random_id());
    let (left, right, first_invite) = connect(&alice, &bob, a, b).await.unwrap();
    let mut sender = Client {
        delivery: Delivery::open(Store::open(&path_a, *key_a).unwrap(), a, true).unwrap(),
        channel: left,
    };
    let mut receiver = Client {
        delivery: Delivery::open(Store::open(&path_b, *key_b).unwrap(), b, true).unwrap(),
        channel: right,
    };
    sender.queue(1, b"first");
    sender.queue(2, b"later");
    receiver.queue(3, b"reply");
    assert_eq!(sender.send_to(&mut receiver).await, (1, Accepted));
    let revision_a = sender.delivery.checkpoint().unwrap().revision;
    let revision_b = receiver.delivery.checkpoint().unwrap().revision;
    drop((sender, receiver, alice, bob)); // Interrupt before Bob writes the ACK.

    let alice = Device::restore(&saved_alice).unwrap();
    let bob = Device::restore(&saved_bob).unwrap();
    assert!(alice.fingerprint() == a.local_pin && bob.fingerprint() == b.local_pin);
    let other = Device::generate().unwrap();
    assert!(connect(&alice, &other, a, b).await.is_none());
    assert!(connect(&other, &bob, a, b).await.is_none());
    let wrong_room = Binding {
        room: random_id(),
        ..b
    };
    assert!(connect(&alice, &bob, a, wrong_room).await.is_none());
    for changed in [
        wrong_room,
        Binding {
            peer_pin: other.fingerprint(),
            ..b
        },
    ] {
        let store = Store::open_existing(&path_b, *key_b).unwrap();
        assert!(matches!(
            Delivery::open(store, changed, false),
            Err(Error::BindingMismatch)
        ));
    }

    let delivery_a = reopen(&path_a, *key_a, a);
    let delivery_b = reopen(&path_b, *key_b, b);
    let sent = delivery_a.checkpoint().unwrap();
    assert_eq!(sent.revision, revision_a);
    assert_eq!((sent.submitted_through, sent.acknowledged_through), (1, 0));
    assert_eq!(sent.pending.len(), 2);
    assert_eq!(sent.pending[0].sequence, 1);
    assert!(sent.pending[0].attempt == [1; 16] && sent.pending[0].body.as_bytes() == b"first");
    let received = delivery_b.checkpoint().unwrap();
    assert_eq!(received.revision, revision_b);
    assert_eq!(received.submitted_through, 0);
    assert_eq!(received.pending.len(), 1);
    assert!(received.pending[0].body.as_bytes() == b"reply");
    assert_eq!(received.inbound_through, 1);
    assert_eq!(received.inbound_replay.len(), 1);
    assert!(received.inbound_replay[0].body.as_bytes() == b"first");

    let (left, right, fresh_invite) = connect(&alice, &bob, a, b).await.unwrap();
    assert!(fresh_invite != first_invite);
    let mut alice = Client {
        delivery: delivery_a,
        channel: left,
    };
    let mut bob = Client {
        delivery: delivery_b,
        channel: right,
    };
    // Explicit retry from the reopened outbox; no new enqueue or sequence.
    assert_eq!(alice.send_to(&mut bob).await, (1, Duplicate));
    assert_eq!(alice.delivery.checkpoint().unwrap().revision, revision_a);
    assert_eq!(bob.delivery.checkpoint().unwrap().revision, revision_b);
    bob.ack_to(&mut alice).await;
    assert_eq!(alice.send_to(&mut bob).await, (2, Accepted));
    bob.ack_to(&mut alice).await;
    assert_eq!(bob.send_to(&mut alice).await, (1, Accepted));
    alice.ack_to(&mut bob).await;
    drop((alice, bob));

    assert_recovered(reopen(&path_a, *key_a, a), 2, &[b"reply"]);
    assert_recovered(reopen(&path_b, *key_b, b), 1, &[b"first", b"later"]);
}
