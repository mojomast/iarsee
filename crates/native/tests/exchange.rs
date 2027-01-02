#![cfg(not(target_family = "wasm"))]

use std::{net::Ipv4Addr, time::Duration};

use iarsee_delivery::{
    Binding, Checkpoint, Delivery, InboundStatus, OutboundStatus,
    schedule::{Reason, State},
};
use iarsee_direct::{Device, Host, inspect};
use iarsee_native::{
    Event, Service,
    exchange::{Exchange, Report, Retry},
};
use iarsee_private_store::Store;
use tempfile::{TempDir, tempfile_in};
use tokio::{runtime::Handle, sync::oneshot, time::timeout};
use zeroize::Zeroizing;

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

async fn bounded<T>(work: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(30), work)
        .await
        .expect("loopback exchange timed out")
}

// Throwaway devices give these fixtures independent values unrelated to
// either participant's identity or any single-use invitation.
fn test_id() -> [u8; 32] {
    Device::generate().unwrap().fingerprint()
}

struct Peer {
    service: Service,
    binding: Binding,
    dir: TempDir,
    key: Zeroizing<[u8; 32]>,
}

fn peers([room_a, room_b]: [[u8; 32]; 2]) -> (Peer, Peer) {
    let a = Service::new(&Handle::current());
    let b = Service::new(&Handle::current());
    let pin_a = a.device_pin().unwrap();
    let pin_b = b.device_pin().unwrap();
    let make = |service, room, local_pin, peer_pin| {
        let binding = Binding {
            room,
            local_pin,
            peer_pin,
        };
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let key = Zeroizing::new(test_id());
        let store = Store::open(&dir.path().join("delivery.sqlite"), *key).unwrap();
        Delivery::open(store, binding, true).unwrap();
        Peer {
            service,
            binding,
            dir,
            key,
        }
    };
    (make(a, room_a, pin_a, pin_b), make(b, room_b, pin_b, pin_a))
}

impl Peer {
    fn restart(mut self) -> Self {
        let saved = self.service.save_device().unwrap();
        drop(self.service);
        self.service = Service::new(&Handle::current());
        self.service.restore_device(&saved).unwrap();
        assert_eq!(self.service.device_pin(), Some(self.binding.local_pin));
        self
    }

    fn open(&self) -> Delivery {
        let path = self.dir.path().join("delivery.sqlite");
        let store = Store::open_existing(&path, *self.key).unwrap();
        assert_eq!(Delivery::inspect_binding(&store).unwrap(), self.binding);
        Delivery::open(store, self.binding, false).unwrap()
    }

    fn state(&self) -> Checkpoint {
        self.open().checkpoint().unwrap()
    }

    fn queue(&self, text: &str) {
        let mut delivery = self.open();
        let seq = delivery.checkpoint().unwrap().next_sequence;
        let attempt = [seq as u8; 16];
        assert_eq!(
            delivery
                .enqueue(seq, attempt, text.as_bytes(), false)
                .unwrap(),
            OutboundStatus::Queued
        );
    }

    fn exchange(&self, send_front: bool) -> Exchange {
        let delivery = self.open();
        let reviewed = delivery.checkpoint().unwrap();
        let lease = tempfile_in(self.dir.path()).unwrap();
        Exchange::new(&self.service, delivery, lease, &reviewed, send_front).unwrap()
    }

    fn scheduled(&self, retry: &mut Retry) -> Option<Exchange> {
        let lease = tempfile_in(self.dir.path()).unwrap();
        lease.try_lock().unwrap();
        retry
            .begin(&self.service, self.open(), lease, self.binding)
            .unwrap()
    }

    fn assert_state(&self, ack: u64, pending: &[&str], received: &[&str]) {
        let state = self.state();
        assert_eq!(state.acknowledged_through, ack);
        assert_eq!(state.submitted_through, ack);
        assert_eq!(state.next_sequence, ack + pending.len() as u64 + 1);
        assert_eq!(state.pending.len(), pending.len());
        for (i, (item, text)) in state.pending.iter().zip(pending).enumerate() {
            assert_eq!(item.sequence, ack + i as u64 + 1);
            assert_eq!(item.attempt, [item.sequence as u8; 16]);
            assert_eq!(item.body.as_bytes(), text.as_bytes());
        }
        assert_eq!(state.inbound_through, received.len() as u64);
        assert_eq!(state.inbound_replay.len(), received.len());
        for (i, (item, text)) in state.inbound_replay.iter().zip(received).enumerate() {
            assert_eq!(item.sequence, i as u64 + 1);
            assert_eq!(item.body.as_bytes(), text.as_bytes());
        }
    }
}

async fn exchange(
    host: &Peer,
    host_sends: bool,
    guest: &Peer,
    guest_sends: bool,
) -> (String, Result<Report, String>, Result<Report, String>) {
    let listener = host.exchange(host_sends);
    let client = guest.exchange(guest_sends);
    connect(host, listener, guest, client).await
}

async fn connect(
    host: &Peer,
    listener: Exchange,
    guest: &Peer,
    client: Exchange,
) -> (String, Result<Report, String>, Result<Report, String>) {
    let card = guest.service.card().unwrap();
    listener.review_card(&card).unwrap();
    let (tx, rx) = oneshot::channel();
    bounded(async {
        let (left, (invite, right)) = tokio::join!(listener.host(LOCAL, card, tx), async {
            let invite = rx.await.unwrap();
            let (addr, local, remote) = inspect(&invite).unwrap();
            assert!(addr.ip().is_loopback());
            assert_eq!(
                (local, remote),
                (host.binding.local_pin, guest.binding.local_pin)
            );
            client.review_invite(&invite).unwrap();
            let result = client.join(invite.clone()).await;
            (invite, result)
        });
        (invite, left, right)
    })
    .await
}

#[tokio::test]
async fn scheduled_retry_needs_a_fresh_connection_and_stops_at_the_reviewed_receipt() {
    use tokio::io::AsyncReadExt;

    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    a.queue("later");
    b.queue("reply");
    let (_, left, right) = exchange(&a, false, &b, false).await;
    for report in [left.unwrap(), right.unwrap()] {
        assert!(!report.sent && !report.received && !report.duplicate);
    }
    a.assert_state(0, &["first", "later"], &[]);
    b.assert_state(0, &["reply"], &[]);

    let mut retry = Retry::opt_in(a.binding, a.state(), Duration::from_secs(60)).unwrap();
    let sender = a.scheduled(&mut retry).unwrap();
    let guest = Device::restore(&b.service.save_device().unwrap()).unwrap();
    let (tx, rx) = oneshot::channel();
    // Drop a real authenticated TLS channel during room confirmation.
    let (result, interrupted) = bounded(async {
        tokio::join!(sender.host(LOCAL, guest.card(), tx), async {
            let invite = rx.await.unwrap();
            assert!(inspect(&invite).unwrap().0.ip().is_loopback());
            let mut channel = iarsee_direct::join(&guest, &invite).await.unwrap();
            channel.read_u8().await.unwrap();
            invite
        })
    })
    .await;
    assert!(result.is_err());
    retry.finish(&a.open(), true).unwrap();
    let schedule = retry.schedule().unwrap();
    assert_eq!(schedule.evidence().starts, 1);
    assert!(!schedule.evidence().offered);
    let due = schedule.next_wake().unwrap();
    assert!(a.scheduled(&mut retry).is_none());
    tokio::time::sleep(due.saturating_sub(retry.elapsed())).await;
    a.assert_state(0, &["first", "later"], &[]);

    // A wake does no work. Explicitly retry as guest with a fresh invitation.
    let sender = a.scheduled(&mut retry).unwrap();
    let (fresh, receiver, sender) = connect(&b, b.exchange(false), &a, sender).await;
    assert!(fresh != interrupted);
    let (receiver, sender) = (receiver.unwrap(), sender.unwrap());
    assert!(sender.sent && !sender.received);
    assert!(receiver.received && !receiver.sent && !receiver.duplicate);
    retry.finish(&a.open(), false).unwrap();
    let schedule = retry.schedule().unwrap();
    assert_eq!(schedule.state(), State::Acknowledged);
    assert_eq!(schedule.next_wake(), None);
    let evidence = schedule.evidence();
    assert_eq!(evidence.starts, 2);
    assert!(evidence.offered && evidence.peer_acknowledged && evidence.receipt_confirmed);
    assert!(a.scheduled(&mut retry).is_none());
    a.assert_state(1, &["later"], &[]);
    b.assert_state(0, &["reply"], &["first"]);
}

#[tokio::test]
async fn scheduled_offer_requires_confirmation_of_the_reviewed_room() {
    let (a, b) = peers([test_id(), test_id()]);
    a.queue("original");
    let mut retry = Retry::opt_in(a.binding, a.state(), Duration::from_secs(60)).unwrap();
    let sender = a.scheduled(&mut retry).unwrap();
    let (_, left, right) = connect(&a, sender, &b, b.exchange(false)).await;
    assert!(left.is_err() && right.is_err());
    retry.finish(&a.open(), false).unwrap();
    let schedule = retry.schedule().unwrap();
    assert!(!schedule.evidence().offered);
    assert_eq!(schedule.state(), State::Attention(Reason::Stopped));
    a.assert_state(0, &["original"], &[]);
    b.assert_state(0, &[], &[]);
}

#[tokio::test]
async fn scheduled_review_rejects_changed_scope_expiry_and_revocation() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("original");
    let lifetime = Duration::from_secs(60);
    assert!(Retry::opt_in(b.binding, a.state(), lifetime).is_err());
    let mut changed = Retry::opt_in(a.binding, a.state(), lifetime).unwrap();
    a.queue("new tail");
    assert!(a.scheduled(&mut changed).is_none());
    assert_eq!(
        changed.schedule().unwrap().state(),
        State::Attention(Reason::ReviewChanged)
    );

    let mut expired = Retry::opt_in(a.binding, a.state(), Duration::ZERO).unwrap();
    assert!(a.scheduled(&mut expired).is_none());
    assert_eq!(expired.schedule().unwrap().state(), State::Expired);

    let mut revoked = Retry::opt_in(a.binding, a.state(), lifetime).unwrap();
    let sender = a.scheduled(&mut revoked).unwrap();
    revoked.revoke();
    let (tx, mut rx) = oneshot::channel();
    assert!(
        bounded(sender.host(LOCAL, b.service.card().unwrap(), tx))
            .await
            .is_err()
    );
    assert!(rx.try_recv().is_err());
    revoked.finish(&a.open(), true).unwrap();
    assert_eq!(revoked.schedule().unwrap().state(), State::Cancelled);
    assert!(a.scheduled(&mut revoked).is_none());
    a.assert_state(0, &["original", "new tail"], &[]);
}

#[tokio::test]
async fn restored_devices_retry_only_the_reviewed_front_after_a_lost_receipt() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    a.queue("later");
    b.queue("reply");
    assert_eq!(
        a.open().mark_submitted(1).unwrap(),
        OutboundStatus::Submitted
    );
    assert_eq!(
        b.open().receive(1, b"first").unwrap(),
        InboundStatus::Accepted
    );
    let accepted_revision = b.state().revision;

    // Both stores are closed. Lose the receipt before it reaches A.
    let (a, b) = (a.restart(), b.restart());
    let before = a.state();
    assert_eq!(
        (before.submitted_through, before.acknowledged_through),
        (1, 0)
    );
    assert_eq!(before.pending[0].body.as_bytes(), b"first");
    drop(before);

    let (first, left, right) = exchange(&a, true, &b, false).await;
    let (left, right) = (left.unwrap(), right.unwrap());
    assert!(left.sent && !left.received && !left.duplicate);
    assert!(!right.sent && right.duplicate);
    assert_eq!(b.state().revision, accepted_revision);
    a.assert_state(1, &["later"], &[]);
    b.assert_state(0, &["reply"], &["first"]);

    // Swap transport roles. A receives while explicitly withholding its next item.
    let (second, host, guest) = exchange(&b, true, &a, false).await;
    assert!(second != first);
    let (host, guest) = (host.unwrap(), guest.unwrap());
    assert!(host.sent && !host.received && !host.duplicate);
    assert!(!guest.sent && guest.received && !guest.duplicate);
    a.assert_state(1, &["later"], &["reply"]);
    b.assert_state(1, &[], &["first"]);

    b.queue("again");
    let (third, left, right) = exchange(&a, true, &b, true).await;
    assert!(third != first && third != second);
    for report in [left.unwrap(), right.unwrap()] {
        assert!(report.sent && report.received && !report.duplicate);
    }
    a.assert_state(2, &[], &["reply", "again"]);
    b.assert_state(2, &[], &["first", "later"]);
}

#[cfg(windows)]
async fn exchange_with_blocked_journal(
    sender: &Peer,
    receiver: &Peer,
    receiver_sends: bool,
    blocked: &Peer,
) -> (String, Result<Report, String>, Result<Report, String>) {
    with_blocked_journal(blocked, exchange(sender, true, receiver, receiver_sends)).await
}

#[cfg(windows)]
async fn with_blocked_journal<T>(blocked: &Peer, work: impl Future<Output = T>) -> T {
    use std::os::windows::fs::OpenOptionsExt;

    // SQLite DELETE mode can read the checkpoint with an empty journal.
    // Allow reads but deny the journal write required for a commit.
    let journal = blocked.dir.path().join("delivery.sqlite-journal");
    let blocker = std::fs::File::options()
        .write(true)
        .create_new(true)
        .share_mode(1) // FILE_SHARE_READ
        .open(&journal)
        .unwrap();
    let result = work.await;
    drop(blocker);
    std::fs::remove_file(journal).unwrap();
    result
}

#[cfg(windows)]
#[tokio::test]
async fn scheduled_lost_ack_retries_the_same_submission_but_an_observed_ack_stops_it() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    a.queue("later");
    let mut retry = Retry::opt_in(a.binding, a.state(), Duration::from_secs(60)).unwrap();
    let sender = a.scheduled(&mut retry).unwrap();
    let (invite, left, right) =
        with_blocked_journal(&b, connect(&a, sender, &b, b.exchange(false))).await;
    assert!(left.unwrap_err().contains("unconfirmed"));
    assert!(right.is_err());
    retry.finish(&a.open(), true).unwrap();
    let schedule = retry.schedule().unwrap();
    assert!(schedule.evidence().offered && !schedule.evidence().peer_acknowledged);
    let due = schedule.next_wake().unwrap();
    let pending = a.state();
    assert_eq!(
        (pending.submitted_through, pending.acknowledged_through),
        (1, 0)
    );
    b.assert_state(0, &[], &[]);

    tokio::time::sleep(due.saturating_sub(retry.elapsed())).await;
    let sender = a.scheduled(&mut retry).unwrap();
    // The same prepared item needs no write until the matching ACK arrives.
    let (fresh, left, right) =
        with_blocked_journal(&a, connect(&a, sender, &b, b.exchange(false))).await;
    assert!(fresh != invite);
    assert!(
        left.unwrap_err()
            .contains("saving the receipt was not confirmed")
    );
    assert!(right.unwrap().received);
    retry.finish(&a.open(), true).unwrap();
    let schedule = retry.schedule().unwrap();
    assert_eq!(
        schedule.state(),
        State::Attention(Reason::ReceiptUnconfirmed)
    );
    let evidence = schedule.evidence();
    assert_eq!(evidence.starts, 2);
    assert!(evidence.peer_acknowledged && !evidence.receipt_confirmed);
    assert!(a.scheduled(&mut retry).is_none());
    let after = a.state();
    assert_eq!(after.revision, pending.revision);
    assert_eq!(
        after.content_digest().unwrap(),
        pending.content_digest().unwrap()
    );
    b.assert_state(0, &[], &["first"]);
}

#[cfg(windows)]
#[tokio::test]
async fn receiver_write_failure_withholds_ack_until_restart_and_retry() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    a.queue("later");
    let before = b.state().revision;
    let (invite, sender, receiver) = exchange_with_blocked_journal(&a, &b, false, &b).await;
    assert_eq!(
        receiver.unwrap_err(),
        "Could not read or update protected delivery."
    );
    assert!(sender.is_err());

    let (a, b) = (a.restart(), b.restart());
    assert_eq!(b.state().revision, before);
    b.assert_state(0, &[], &[]);
    let pending = a.state();
    assert_eq!(
        (pending.submitted_through, pending.acknowledged_through),
        (1, 0)
    );
    assert_eq!(pending.pending.len(), 2);
    assert_eq!(pending.pending[0].sequence, 1);
    assert_eq!(pending.pending[0].attempt, [1; 16]);
    assert_eq!(pending.pending[0].body.as_bytes(), b"first");

    let (fresh, sender, receiver) = exchange(&a, true, &b, false).await;
    assert!(fresh != invite);
    assert!(sender.unwrap().sent);
    let report = receiver.unwrap();
    assert!(report.received && !report.duplicate);
    assert_eq!(b.state().revision, before + 1);
    a.assert_state(1, &["later"], &[]);
    b.assert_state(0, &[], &["first"]);
}

#[cfg(windows)]
#[tokio::test]
async fn sender_receipt_write_failure_retries_without_a_second_delivery() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    a.queue("later");
    // A reviewed retry needs no preparation write. With B receiving only,
    // A's sole write follows receipt of the matching ACK over loopback.
    assert_eq!(
        a.open().mark_submitted(1).unwrap(),
        OutboundStatus::Submitted
    );
    let submitted = a.state();
    let before = b.state().revision;
    let (invite, sender, receiver) = exchange_with_blocked_journal(&a, &b, false, &a).await;
    let report = receiver.unwrap();
    assert!(report.received && !report.duplicate && !report.sent);
    assert!(
        sender
            .unwrap_err()
            .contains("saving the receipt was not confirmed")
    );

    let (a, b) = (a.restart(), b.restart());
    let pending = a.state();
    assert_eq!(pending.revision, submitted.revision);
    assert_eq!(
        (pending.submitted_through, pending.acknowledged_through),
        (1, 0)
    );
    assert_eq!(pending.pending.len(), submitted.pending.len());
    for (item, original) in pending.pending.iter().zip(&submitted.pending) {
        assert_eq!(item.sequence, original.sequence);
        assert_eq!(item.attempt, original.attempt);
        assert_eq!(item.body.as_bytes(), original.body.as_bytes());
    }
    b.assert_state(0, &[], &["first"]);
    assert_eq!(b.state().revision, before + 1);

    let (fresh, sender, receiver) = exchange(&a, true, &b, false).await;
    assert!(fresh != invite);
    assert!(sender.unwrap().sent);
    let report = receiver.unwrap();
    assert!(report.duplicate && !report.received && !report.sent);
    assert_eq!(b.state().revision, before + 1);
    assert_eq!(a.state().revision, submitted.revision + 1);
    a.assert_state(1, &["later"], &[]);
    b.assert_state(0, &[], &["first"]);
}

#[cfg(windows)]
#[tokio::test]
async fn receipt_write_failure_preserves_confirmed_incoming_duplicate() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("first");
    b.queue("reply");
    // Retry both directions. A can recognize and ACK B's retained text
    // without a write, but cannot commit the receipt for its own message.
    a.open().mark_submitted(1).unwrap();
    b.open().mark_submitted(1).unwrap();
    assert_eq!(
        a.open().receive(1, b"reply").unwrap(),
        InboundStatus::Accepted
    );
    let before = a.state().revision;

    let (_, left, right) = exchange_with_blocked_journal(&a, &b, true, &a).await;
    let error = left.unwrap_err();
    assert!(error.contains("saving the receipt was not confirmed"));
    assert!(error.contains("Incoming message already received"));
    assert!(!error.contains("Incoming message saved"));
    let report = right.unwrap();
    assert!(report.sent && report.received && !report.duplicate);
    b.assert_state(1, &[], &["first"]);

    let state = a.state();
    assert_eq!(state.revision, before);
    assert_eq!(state.acknowledged_through, 0);
    assert_eq!(state.pending[0].body.as_bytes(), b"first");
    assert_eq!(state.inbound_replay.len(), 1);
    assert_eq!(state.inbound_replay[0].body.as_bytes(), b"reply");
}

#[tokio::test]
async fn correct_pins_cannot_exchange_across_different_stable_rooms() {
    let (a, b) = peers([test_id(), test_id()]);
    a.queue("one");
    b.queue("two");
    let (_, left, right) = exchange(&a, true, &b, true).await;
    assert!(left.is_err() && right.is_err());
    a.assert_state(0, &["one"], &[]);
    b.assert_state(0, &["two"], &[]);
}

#[tokio::test]
async fn conflicting_replay_cannot_acknowledge_or_overwrite_the_original() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("pending");
    a.open().mark_submitted(1).unwrap();
    b.open().receive(1, b"already accepted").unwrap();
    let before = b.state().revision;

    let (_, sender, receiver) = exchange(&a, true, &b, false).await;
    assert!(sender.is_err());
    assert!(receiver.unwrap_err().contains("outbox histories disagree"));
    let state = a.state();
    assert_eq!(
        (state.submitted_through, state.acknowledged_through),
        (1, 0)
    );
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.pending[0].attempt, [1; 16]);
    assert_eq!(state.pending[0].body.as_bytes(), b"pending");
    assert_eq!(b.state().revision, before);
    b.assert_state(0, &[], &["already accepted"]);
}

#[tokio::test]
async fn rejects_wrong_local_device_peer_card_and_either_invitation_pin() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("private");
    let other = Device::generate().unwrap();
    let lease = tempfile_in(a.dir.path()).unwrap();
    assert!(Exchange::new(&b.service, a.open(), lease, &a.state(), true).is_err());

    bounded(async {
        let host = a.exchange(true);
        assert!(host.review_card(&other.card()).is_err());
        let (tx, mut rx) = oneshot::channel();
        assert!(host.host(LOCAL, other.card(), tx).await.is_err());
        assert!(rx.try_recv().is_err());

        let expected = Device::restore(&b.service.save_device().unwrap()).unwrap();
        let wrong_host = Host::bind(&other, LOCAL, &a.service.card().unwrap())
            .await
            .unwrap();
        let wrong_guest = Host::bind(&expected, LOCAL, &other.card()).await.unwrap();
        for listener in [wrong_host, wrong_guest] {
            let invite = listener.invitation();
            let guest = a.exchange(true);
            assert!(guest.review_invite(&invite).is_err());
            assert!(guest.join(invite).await.is_err());
        }
    })
    .await;
    a.assert_state(0, &["private"], &[]);
}

#[tokio::test]
async fn ordinary_room_join_with_the_bound_device_cannot_receive_protected_text() {
    let (a, mut b) = peers([test_id(); 2]);
    a.queue("protected");
    let card = b.service.card().unwrap();
    let (tx, rx) = oneshot::channel();
    bounded(async {
        let (result, ()) = tokio::join!(a.exchange(true).host(LOCAL, card, tx), async {
            let invite = rx.await.unwrap();
            b.service.join("ordinary", &invite).unwrap();
            loop {
                if let Some(event) = b.service.poll() {
                    assert!(matches!(event, Event::Ended(_)));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        assert!(result.is_err());
    })
    .await;
    a.assert_state(0, &["protected"], &[]);
}

#[tokio::test]
async fn cancelling_a_listening_host_preserves_the_queue_for_a_fresh_invitation() {
    let (a, b) = peers([test_id(); 2]);
    a.queue("still here");
    let card = b.service.card().unwrap();
    let (tx, rx) = oneshot::channel();
    let cancelled = bounded(async {
        tokio::select! {
            _ = a.exchange(true).host(LOCAL, card, tx) => panic!("host ended before cancellation"),
            invite = rx => invite.unwrap(),
        }
    })
    .await;
    a.assert_state(0, &["still here"], &[]);
    let (fresh, host, guest) = exchange(&a, true, &b, false).await;
    assert!(fresh != cancelled);
    assert!(host.unwrap().sent && guest.unwrap().received);
    a.assert_state(1, &[], &[]);
    b.assert_state(0, &[], &["still here"]);
}
