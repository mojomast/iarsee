#![cfg(not(target_family = "wasm"))]

//! `catch_up` drops handles in one process; the unit tests interrupt individual
//! SQLite writes. Here even setup and the last two checks run in separate
//! processes, exiting between commits with the stores still open.

use std::{
    env, io,
    path::Path,
    process::{self, Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use iarsee_delivery::{
    Binding, Delivery,
    InboundStatus::{Accepted, Duplicate},
    OutboundStatus::{Acknowledged, Queued, Submitted},
};
use iarsee_private_store::Store;

// Synthetic test keys and independently approved identities, never vault inputs.
const SENDER_KEY: [u8; 32] = [11; 32];
const RECEIVER_KEY: [u8; 32] = [12; 32];
const SENDER: Binding = Binding {
    room: [13; 32],
    local_pin: [14; 32],
    peer_pin: [15; 32],
};
const RECEIVER: Binding = Binding {
    local_pin: SENDER.peer_pin,
    peer_pin: SENDER.local_pin,
    ..SENDER
};
const FIRST: &[u8] = b"first\0message";
const LATER: &[u8] = b"still queued";
const DRAFT: &[u8] = b"new unsent draft";
const TEST: &str = "recover_across_independent_launches";
const CHILD_ARGS: [&str; 3] = ["--exact", TEST, "--nocapture"];
const PHASE: &str = "IARSEE_DELIVERY_RESTART_PHASE";
// A successful libtest run with zero matching tests must fail the parent.
const REACHED_BOUNDARY: i32 = 42;

#[test]
fn recover_across_independent_launches() {
    if let Some(phase) = env::var_os(PHASE) {
        assert!(env::args_os().skip(1).eq(CHILD_ARGS));
        run_phase(&env::current_dir().unwrap(), phase.to_str().unwrap());
    }

    // The parent never opens a store or carries a checkpoint between launches.
    let dir = tempfile::tempdir().unwrap();
    for phase in [
        "queue", "submit", "deliver", "lose-ack", "lose-ack", "ack", "verify", "verify",
    ] {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(CHILD_ARGS)
            .current_dir(dir.path())
            .env_clear()
            .env("TEMP", dir.path())
            .env("TMP", dir.path())
            .env(PHASE, phase)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let status = reap(&mut child, Duration::from_secs(20)).unwrap_or_else(|error| {
            let kill = child.kill();
            let cleanup = reap(&mut child, Duration::from_secs(5));
            panic!("{phase}: {error}; kill: {kill:?}; reap: {cleanup:?}");
        });
        assert_eq!(status.code(), Some(REACHED_BOUNDARY), "{phase}: {status}");
    }
}

fn reap(child: &mut Child, timeout: Duration) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn reopen(path: &Path, key: [u8; 32], approved: Binding) -> Delivery {
    let store = Store::open_existing(path, key).unwrap();
    assert_eq!(Delivery::inspect_binding(&store).unwrap(), approved);
    Delivery::open(store, approved, false).unwrap()
}

fn run_phase(root: &Path, phase: &str) -> ! {
    let from = root.join("sender.sqlite");
    let to = root.join("receiver.sqlite");
    if phase == "queue" {
        let store = Store::open(&from, SENDER_KEY).unwrap();
        let mut sender = Delivery::create_with_draft(store, SENDER, FIRST).unwrap();
        let peer = Store::open(&to, RECEIVER_KEY).unwrap();
        let _receiver = Delivery::open(peer, RECEIVER, true).unwrap();
        assert_eq!(sender.enqueue(1, [1; 16], FIRST, true).unwrap(), Queued);
        assert_eq!(sender.enqueue(2, [2; 16], LATER, false).unwrap(), Queued);
        let queued = sender.checkpoint().unwrap();
        assert!(queued.draft.is_none());
        sender.set_draft(queued.revision, Some(DRAFT)).unwrap();
        process::exit(REACHED_BOUNDARY);
    }

    let mut sender = reopen(&from, SENDER_KEY, SENDER);
    let mut receiver = reopen(&to, RECEIVER_KEY, RECEIVER);
    let sent = sender.checkpoint().unwrap();
    let received = receiver.checkpoint().unwrap();
    let (first, delivered) = match phase {
        "submit" => (Queued, false),
        "deliver" => (Submitted, false),
        "lose-ack" | "ack" => (Submitted, true),
        "verify" => (Acknowledged, true),
        _ => panic!("unexpected phase {phase}"),
    };

    // Only the original submission and ACK may advance the four setup writes.
    let submitted = u64::from(first != Queued);
    let acknowledged = u64::from(first == Acknowledged);
    assert_eq!(sent.revision, 4 + submitted + acknowledged);
    assert_eq!(sent.next_sequence, 3);
    assert_eq!(sent.submitted_through, submitted);
    assert_eq!(sent.acknowledged_through, acknowledged);
    assert_eq!(sent.draft.as_ref().unwrap().as_bytes(), DRAFT);
    assert_eq!(sent.enqueue_status(1, [1; 16], FIRST, true).unwrap(), first);
    assert_eq!(
        sent.enqueue_status(2, [2; 16], LATER, false).unwrap(),
        Queued
    );
    assert_eq!(sent.pending.len(), 2 - acknowledged as usize);
    let tail = sent.pending.last().unwrap();
    assert_eq!((tail.sequence, tail.attempt), (2, [2; 16]));
    assert_eq!(tail.body.as_bytes(), LATER);

    assert_eq!(received.revision, 1 + u64::from(delivered));
    assert_eq!(received.inbound_through, u64::from(delivered));
    assert_eq!(received.inbound_replay.len(), usize::from(delivered));
    if delivered {
        let original = &received.inbound_replay[0];
        assert_eq!(original.sequence, 1);
        assert_eq!(original.body.as_bytes(), FIRST);
    }
    if first == Acknowledged {
        // Repeating the ACK must leave the next item untouched.
        assert_eq!(sender.acknowledge(1).unwrap(), Acknowledged);
        assert_eq!(sender.checkpoint().unwrap().revision, sent.revision);
        process::exit(REACHED_BOUNDARY);
    }

    // Always retry from this launch's review, including the recovered bytes.
    let front = &sent.pending[0];
    let item = sender
        .prepare_reviewed_front(
            sent.revision,
            front.sequence,
            front.attempt,
            sent.content_digest().unwrap(),
        )
        .unwrap();
    assert_eq!((item.sequence, item.attempt), (1, [1; 16]));
    assert_eq!(item.body.as_bytes(), FIRST);
    if phase == "submit" {
        process::exit(REACHED_BOUNDARY); // Intent committed before handoff.
    }
    assert_eq!(
        receiver
            .receive(item.sequence, item.body.as_bytes())
            .unwrap(),
        if delivered { Duplicate } else { Accepted }
    );
    if phase == "ack" {
        assert_eq!(sender.acknowledge(item.sequence).unwrap(), Acknowledged);
    }
    process::exit(REACHED_BOUNDARY);
}
