//! Persistence and restart fixtures for the queue.
use super::codec::{MAX_ENCODED, Snapshot, VERSION};
use super::{Broker, MAX_ITEMS, Mailbox, Pin, Status, TTL_SECONDS};
use crate::{mls::Device, tests::opaque};
use iarsee_private_store::{Error, Store};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[path = "inbox.rs"]
mod inbox;

// Only aggregate data crosses the reporting boundary.
pub(crate) struct Metrics {
    pub(crate) now: u64,
    pub(crate) pending: usize,
    pub(crate) wire_bytes: usize,
    pub(crate) next_expiry_in: Option<u64>,
}

impl Mailbox {
    pub(crate) fn metrics(&self) -> Metrics {
        Metrics {
            now: self.now,
            pending: self.pending.len(),
            wire_bytes: self.wire_bytes(),
            next_expiry_in: self.pending.front().map(|e| e.expires - self.now),
        }
    }
}

// Consume each writer at commit. On failure reopen and reconcile instead of
// reporting an in-memory ACK or queue update as durable.
struct Writer {
    store: Store,
    revision: u64,
    mailbox: Mailbox,
}

impl Writer {
    fn create(path: &Path, key: &[u8; 32], mailbox: Mailbox) -> Result<Self, Error> {
        Ok(Self {
            store: Store::open(path, *key)?,
            revision: 0,
            mailbox,
        })
    }

    fn reopen(
        path: &Path,
        key: &[u8; 32],
        sender: &Pin,
        recipient: &Pin,
        now: u64,
    ) -> Result<Self, Error> {
        let store = Store::open_existing(path, *key)?;
        let (revision, mut mailbox) = Mailbox::read_checkpoint(&store, sender, recipient, None)?;
        let elapsed = now.checked_sub(mailbox.now).ok_or(Error::InvalidSnapshot)?;
        mailbox
            .advance(elapsed)
            .map_err(|_| Error::InvalidSnapshot)?;
        Ok(Self {
            store,
            revision,
            mailbox,
        })
    }

    fn commit(mut self) -> Result<u64, Error> {
        let (revision, _) = self
            .mailbox
            .commit_checkpoint(&mut self.store, self.revision)?;
        Ok(revision)
    }
}

fn secret() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    key
}

fn database() -> (tempfile::TempDir, PathBuf) {
    let scratch = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(scratch).unwrap();
    let path = dir.path().join("mailbox.sqlite");
    (dir, path)
}

const CHILD: &str = "IARSEE_MAILBOX_TEST_REOPEN";
const FILTER: &str = "queue::checkpoint::queue_process_restart";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESTART_JSON: usize = 4096;

// Pipe reads and writes can block before the process wait even starts.
// Keep them off the waiting thread and include them in the same deadline.
fn timed_io<T: Send + 'static>(
    deadline: Instant,
    task: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(task());
        })
        .ok()?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()?
        .ok()
}

fn poll_exit(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status);
        }
        let left = deadline.checked_duration_since(Instant::now())?;
        thread::sleep(left.min(Duration::from_millis(10)));
    }
}

fn finish_restart(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    if let Some(status) = poll_exit(child, deadline) {
        return Some(status);
    }
    let _ = child.kill();
    // Reap after termination without introducing another unbounded wait.
    assert!(
        poll_exit(child, Instant::now() + Duration::from_secs(2)).is_some(),
        "checkpoint child did not terminate"
    );
    None
}

fn spawn_restart(path: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", FILTER])
        .env(CHILD, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

impl Mailbox {
    pub(crate) fn restart_checkpoint(
        path: &Path,
        key: &[u8; 32],
        sender: &Pin,
        recipient: &Pin,
        now: u64,
        revision: u64,
    ) {
        let args = serde_json::to_vec(&(sender, recipient, now, revision)).unwrap();
        assert!(args.len() <= MAX_RESTART_JSON);
        let key = Zeroizing::new(*key);
        let deadline = Instant::now() + TIMEOUT;
        let mut child = spawn_restart(path);
        let mut pipe = child.stdin.take().unwrap();
        let sent = timed_io(deadline, move || {
            pipe.write_all(&*key)?;
            pipe.write_all(&args)
        });
        let exited = finish_restart(&mut child, deadline);
        assert!(
            sent.is_some() && exited.is_some_and(|s| s.success()),
            "checkpoint restart failed or timed out"
        );
    }
}

#[test]
fn stalled_restart_is_terminated_and_reaped() {
    let (_dir, path) = database();
    let mut child = spawn_restart(&path);
    // Hold stdin open without supplying any fixture data.
    assert!(finish_restart(&mut child, Instant::now() + Duration::from_millis(100)).is_none());
    assert!(child.try_wait().unwrap().is_some());
    assert!(!path.exists());
}

#[test]
fn queue_process_restart() {
    if let Some(path) = std::env::var_os(CHILD) {
        assert!(std::env::args_os().skip(1).eq(["--exact", FILTER]));
        let path = Path::new(&path);
        let dir = path.parent().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        assert!(dir.parent() == Some(root.as_path()));
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".tmp")
        );
        assert!(path == dir.join("mailbox.sqlite"));
        assert!(std::fs::symlink_metadata(dir).unwrap().is_dir());
        // Receive the independent route and temporary key only over stdin.
        let (key, args) = timed_io(Instant::now() + TIMEOUT, || {
            let mut input = std::io::stdin().lock();
            let mut key = Zeroizing::new([0; 32]);
            input.read_exact(&mut *key)?;
            let mut args = Vec::new();
            input
                .take(MAX_RESTART_JSON as u64 + 1)
                .read_to_end(&mut args)?;
            Ok((key, args))
        })
        .expect("missing checkpoint input or timeout");
        assert!(args.len() <= MAX_RESTART_JSON);
        let (sender, recipient, now, revision): (Pin, Pin, u64, u64) =
            serde_json::from_slice(&args).unwrap();
        assert!(std::fs::symlink_metadata(path).unwrap().is_file());
        let writer = Writer::reopen(path, &key, &sender, &recipient, now).unwrap();
        assert_eq!(writer.revision, revision);
        assert_eq!(writer.mailbox.pending.len(), 1);
        assert_eq!(writer.mailbox.pending[0].expires, TTL_SECONDS);
        assert_eq!(writer.commit().unwrap(), revision + 1);
        return;
    }

    let (_dir, path) = database();
    let key = secret();
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let sender = alice.pin();
    let recipient = bob.pin();
    let package = bob.publish().unwrap();
    let text = b"delivery across a queue restart";
    {
        let mut queue = Mailbox::new(sender.clone(), recipient.clone());
        let item = alice.seal(&recipient, &package, 7, text).unwrap();
        queue.put(alice.caller(), &item).unwrap();
        assert_eq!(
            Writer::create(&path, &key, queue)
                .unwrap()
                .commit()
                .unwrap(),
            1
        );
    }
    drop(alice);
    // Wait for the first queue process to exit before launching its successor.
    for (now, revision) in [(30, 1), (60, 2)] {
        Mailbox::restart_checkpoint(&path, &key, &sender, &recipient, now, revision);
    }
    let mut writer = Writer::reopen(&path, &key, &sender, &recipient, 60).unwrap();
    assert_eq!(writer.revision, 3);
    let head = writer.mailbox.peek(bob.caller()).unwrap().unwrap();
    assert_eq!(bob.open(&sender, head).unwrap(), text);
    writer.mailbox.ack(bob.caller(), 7).unwrap();
    assert_eq!(writer.commit().unwrap(), 4);

    let mut empty = Writer::reopen(&path, &key, &sender, &recipient, 61).unwrap();
    assert_eq!(empty.revision, 4);
    assert!(empty.mailbox.peek(bob.caller()).unwrap().is_none());
    assert_eq!((empty.mailbox.retired, empty.mailbox.highest), (7, 7));
    assert_eq!(
        empty.mailbox.ack(bob.caller(), 7),
        Err(super::Error::WrongHead)
    );
}

#[test]
fn missing_uncommitted_wrong_key_route_and_backward_clock_fail_closed() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice").pin();
    let b = Device::new("bob").pin();
    let reopen =
        |sender: &Pin, recipient: &Pin, now| Writer::reopen(&path, &key, sender, recipient, now);
    assert!(reopen(&a, &b, 0).is_err());
    assert!(!path.exists());
    let mut writer = Writer::create(&path, &key, Mailbox::new(a.clone(), b.clone())).unwrap();
    assert!(matches!(reopen(&a, &b, 0), Err(Error::InvalidSnapshot)));
    writer.mailbox.advance(50).unwrap();
    writer.commit().unwrap();
    assert!(matches!(
        Writer::reopen(&path, &secret(), &a, &b, 50),
        Err(Error::AuthenticationFailed)
    ));
    for (sender, recipient) in [
        (b.clone(), a.clone()),
        (Device::new("alice").pin(), b.clone()),
        (a.clone(), Device::new("bob").pin()),
    ] {
        assert!(matches!(
            reopen(&sender, &recipient, 50),
            Err(Error::InvalidSnapshot)
        ));
    }
    assert!(matches!(reopen(&a, &b, 49), Err(Error::InvalidSnapshot)));
    assert_eq!(reopen(&a, &b, 50).unwrap().revision, 1);
}

#[test]
fn expiry_during_downtime_and_ack_preserve_replay_floor() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let mut queue = Mailbox::new(a.pin(), b.pin());
    queue.put(a.caller(), &opaque(2, 8)).unwrap();
    queue.advance(10).unwrap();
    queue.put(a.caller(), &opaque(5, 8)).unwrap();
    Writer::create(&path, &key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = |now| Writer::reopen(&path, &key, &a.pin(), &b.pin(), now).unwrap();
    let mut before = reopen(TTL_SECONDS - 1);
    assert_eq!(
        before.mailbox.put(a.caller(), &opaque(2, 8)),
        Ok(super::Status::AlreadyPending)
    );
    before.commit().unwrap();
    let mut after = reopen(TTL_SECONDS);
    assert_eq!(
        after.mailbox.ack(b.caller(), 2),
        Err(super::Error::WrongHead)
    );
    assert_eq!(after.mailbox.peek(b.caller()).unwrap().unwrap().id, 5);
    after.mailbox.ack(b.caller(), 5).unwrap();
    after.commit().unwrap();
    let mut empty = reopen(TTL_SECONDS + 1);
    for id in [2, 4, 5] {
        assert_eq!(
            empty.mailbox.put(a.caller(), &opaque(id, 8)),
            Err(super::Error::Stale)
        );
    }
    assert_eq!(
        empty.mailbox.put(a.caller(), &opaque(6, 8)),
        Ok(super::Status::Stored)
    );
}

#[test]
fn stale_writer_cannot_undo_a_committed_ack() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let mut queue = Mailbox::new(a.pin(), b.pin());
    queue.put(a.caller(), &opaque(1, 8)).unwrap();
    Writer::create(&path, &key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = || Writer::reopen(&path, &key, &a.pin(), &b.pin(), 1).unwrap();
    let stale = reopen();
    let mut current = reopen();
    current.mailbox.ack(b.caller(), 1).unwrap();
    current.commit().unwrap();
    assert!(matches!(
        stale.commit(),
        Err(Error::Conflict {
            expected: 1,
            actual: 2
        })
    ));
    assert!(reopen().mailbox.peek(b.caller()).unwrap().is_none());
}

#[test]
fn authenticated_but_inconsistent_snapshots_are_rejected_before_delivery() {
    use super::{Entry, MAX_ITEM_BYTES};
    let (_dir, path) = database();
    let key = secret();
    let mut store = Store::open(&path, *key).unwrap();
    let mut revision = 0;
    let a = Device::new("alice");
    let b = Device::new("bob");
    let reopen = || Writer::reopen(&path, &key, &a.pin(), &b.pin(), TTL_SECONDS + 10);
    // Bypass Writer::commit to exercise the read boundary with authenticated
    // data from a hypothetical buggy writer, including already-expired rows.
    let mut reject = |change: fn(&mut Snapshot)| {
        let mut mailbox = Mailbox::new(a.pin(), b.pin());
        mailbox.put(a.caller(), &opaque(1, 2)).unwrap();
        mailbox.advance(10).unwrap();
        mailbox.put(a.caller(), &opaque(3, 2)).unwrap();
        let mut snapshot = Snapshot {
            version: VERSION,
            mailbox,
        };
        change(&mut snapshot);
        let bytes = Zeroizing::new(serde_json::to_vec(&snapshot).unwrap());
        revision = store.commit(revision, &bytes).unwrap();
        assert!(matches!(reopen(), Err(Error::InvalidSnapshot)));
    };
    reject(|s| s.version += 1);
    reject(|s| s.mailbox.pending[0].envelope.id = 0);
    reject(|s| s.mailbox.pending[0].envelope.id = 3);
    reject(|s| s.mailbox.pending[0].envelope.id = 4);
    reject(|s| s.mailbox.retired = 1);
    reject(|s| s.mailbox.highest = 2);
    reject(|s| s.mailbox.highest = 4);
    reject(|s| s.mailbox.pending.clear());
    reject(|s| s.mailbox.pending[0].expires = TTL_SECONDS - 1);
    reject(|s| s.mailbox.pending[1].expires += 1);
    reject(|s| s.mailbox.now = TTL_SECONDS);
    reject(|s| {
        s.mailbox.pending[0].expires += 1;
        s.mailbox.pending[1].expires = TTL_SECONDS;
    });
    reject(|s| s.mailbox.pending[0].envelope.welcome = Box::new([]));
    reject(|s| s.mailbox.pending[1].envelope.message = Box::new([]));
    reject(|s| s.mailbox.pending[0].envelope = opaque(1, MAX_ITEM_BYTES + 1));
    reject(|s| {
        s.mailbox.pending[0].envelope = opaque(1, MAX_ITEM_BYTES);
        s.mailbox.pending[1].envelope = opaque(3, MAX_ITEM_BYTES);
        s.mailbox.pending.push_back(Entry {
            envelope: opaque(4, 2),
            expires: TTL_SECONDS + 10,
        });
        s.mailbox.highest = 4;
    });
    reject(|s| {
        while s.mailbox.pending.len() <= MAX_ITEMS {
            s.mailbox.highest += 1;
            s.mailbox.pending.push_back(Entry {
                envelope: opaque(s.mailbox.highest, 2),
                expires: TTL_SECONDS + 10,
            });
        }
    });
    revision = store.commit(revision, b"{}").unwrap();
    assert!(matches!(reopen(), Err(Error::InvalidSnapshot)));
    store.commit(revision, &vec![0; MAX_ENCODED + 1]).unwrap();
    assert!(matches!(reopen(), Err(Error::SnapshotTooLarge)));
}

#[test]
fn broker_requires_committed_direction_and_monotonic_time() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let existing = || Store::open_existing(&path, *key).unwrap();
    assert!(Store::open_existing(&path, *key).is_err());
    assert!(!path.exists());
    let empty = Store::open(&path, *key).unwrap();
    assert!(Broker::open(empty, a.pin(), b.pin(), 0).is_err());
    assert!(Broker::create(existing(), a.pin(), a.pin(), 0).is_err());
    let mut broker = Broker::create(existing(), a.pin(), b.pin(), 10).unwrap();
    assert!(Broker::create(existing(), a.pin(), b.pin(), 11).is_err());
    assert!(Broker::open(existing(), b.pin(), a.pin(), 11).is_err());
    assert!(Broker::open(existing(), Device::new("alice").pin(), b.pin(), 11).is_err());
    assert!(matches!(
        Broker::open(existing(), a.pin(), b.pin(), 9),
        Err("clock moved backward")
    ));
    let item = opaque(7, 8);
    assert_eq!(broker.health(9), Err("clock moved backward"));
    assert!(broker.put(a.caller(), 9, &item).is_err());
    assert!(broker.peek(b.caller(), 9).is_err());
    assert!(broker.ack(b.caller(), 9, 7).is_err());
    assert!(broker.put(b.caller(), 11, &item).is_err());
    assert!(broker.put(a.caller(), u64::MAX, &item).is_err());
    assert_eq!(broker.put(a.caller(), 10, &item), Ok(Status::Stored));
    assert!(broker.peek(a.caller(), 11).is_err());
    assert!(broker.ack(a.caller(), 11, 7).is_err());
    assert!(broker.ack(b.caller(), 11, 8).is_err());
    assert!(broker.put(a.caller(), 11, &opaque(7, 9)).is_err());
    let (revision, queue) =
        Mailbox::read_checkpoint(&existing(), &a.pin(), &b.pin(), None).unwrap();
    assert_eq!((revision, queue.now), (2, 10));
    assert!(queue.peek(b.caller()).unwrap() == Some(&item));
}

#[test]
fn broker_commits_retries_peeks_health_and_downtime_expiry() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let existing = || Store::open_existing(&path, *key).unwrap();
    let check = |revision, now, retired, pending| {
        let (rev, queue) = Mailbox::read_checkpoint(&existing(), &a.pin(), &b.pin(), None).unwrap();
        assert_eq!(
            (rev, queue.now, queue.retired, queue.pending.len()),
            (revision, now, retired, pending)
        );
    };
    // Start with the existing v1 writer, then inspect each result independently.
    let mut queue = Mailbox::new(a.pin(), b.pin());
    queue.put(a.caller(), &opaque(1, 8)).unwrap();
    Writer::create(&path, &key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let mut broker = Broker::open(existing(), a.pin(), b.pin(), 1).unwrap();
    check(2, 1, 0, 1);
    assert_eq!(
        broker.put(a.caller(), 2, &opaque(1, 8)),
        Ok(Status::AlreadyPending)
    );
    check(3, 2, 0, 1);
    let second = opaque(2, 9);
    broker.put(a.caller(), 3, &second).unwrap();
    broker.put(a.caller(), 4, &opaque(3, 10)).unwrap();
    assert_eq!(broker.health(4), Ok((3, 27)));
    check(6, 4, 0, 3);
    assert!(broker.peek(b.caller(), TTL_SECONDS).unwrap() == Some(second));
    check(7, TTL_SECONDS, 1, 2);
    assert_eq!(broker.health(TTL_SECONDS + 3), Ok((1, 10)));
    check(8, TTL_SECONDS + 3, 2, 1);
    drop(broker);
    let now = TTL_SECONDS + 4;
    let mut reopened = Broker::open(existing(), a.pin(), b.pin(), now).unwrap();
    check(9, now, 3, 0);
    assert!(reopened.peek(b.caller(), now).unwrap().is_none());
    check(10, now, 3, 0);
    assert!(reopened.put(a.caller(), now, &opaque(3, 10)).is_err());
}

#[test]
fn broker_withholds_stale_result_and_rereads_after_revision_conflict() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let store = Store::open(&path, *key).unwrap();
    let mut broker = Broker::create(store, a.pin(), b.pin(), 0).unwrap();
    broker.put(a.caller(), 0, &opaque(1, 8)).unwrap();
    broker.put(a.caller(), 0, &opaque(2, 9)).unwrap();
    let existing = || Store::open_existing(&path, *key).unwrap();
    let mut other = Broker::open(existing(), a.pin(), b.pin(), 1).unwrap();
    // Deterministically interleave the winning ACK between read and commit.
    let stale = broker.transact(2, |queue| {
        let id = queue.peek(b.caller())?.unwrap().id;
        other.ack(b.caller(), 3, id).unwrap();
        Ok(id)
    });
    assert_eq!(stale, Err("mailbox revision conflict"));
    assert_eq!(broker.health(2), Err("clock moved backward"));
    assert_eq!(broker.peek(b.caller(), 3).unwrap().unwrap().id, 2);
    assert!(broker.ack(b.caller(), 3, 1).is_err());
    broker.ack(b.caller(), 4, 2).unwrap();
    drop((broker, other));
    let mut reopened = Broker::open(existing(), a.pin(), b.pin(), 4).unwrap();
    assert_eq!(reopened.health(4), Ok((0, 0)));
    assert!(reopened.put(a.caller(), 4, &opaque(2, 9)).is_err());
}

#[test]
fn broker_withholds_ack_and_requires_reopen_on_checkpoint_failure() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let store = Store::open(&path, *key).unwrap();
    let mut broker = Broker::create(store, a.pin(), b.pin(), 0).unwrap();
    broker.put(a.caller(), 0, &opaque(1, 8)).unwrap();
    let failed = broker.transact(1, |queue| {
        queue.ack(b.caller(), 1)?;
        // Force the shared checkpoint writer to reject the staged queue.
        queue.highest = 0;
        Ok(())
    });
    assert!(failed.is_err());
    assert_eq!(broker.health(1), Err("mailbox requires reopen"));
    let existing = || Store::open_existing(&path, *key).unwrap();
    let mut recovered = Broker::open(existing(), a.pin(), b.pin(), 1).unwrap();
    assert_eq!(recovered.peek(b.caller(), 1).unwrap().unwrap().id, 1);
    // Even an already open broker must validate the next authenticated read.
    let mut store = existing();
    let (revision, _) = Mailbox::read_checkpoint(&store, &a.pin(), &b.pin(), None).unwrap();
    store.commit(revision, b"{}").unwrap();
    assert!(recovered.peek(b.caller(), 1).is_err());
    assert!(Broker::open(existing(), a.pin(), b.pin(), 1).is_err());
}
