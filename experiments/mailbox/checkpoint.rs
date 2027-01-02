//! Test-only queue persistence. Neither endpoint's MLS provider enters the snapshot.
use super::{MAX_BYTES, MAX_ITEMS, Mailbox, Pin, TTL_SECONDS, valid_size};
use crate::{mls::Device, tests::opaque};
use iarsee_private_store::{Error, Store};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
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

// JSON byte arrays need at most four characters per byte, plus fixture metadata.
const MAX_ENCODED: usize = MAX_BYTES * 4 + 4096;
const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T = Mailbox> {
    version: u8,
    mailbox: T,
}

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
            wire_bytes: self.pending.iter().map(|e| e.envelope.size()).sum(),
            next_expiry_in: self.pending.front().map(|e| e.expires - self.now),
        }
    }

    fn validate(&self) -> Result<(), Error> {
        if self.sender == self.recipient || self.pending.len() > MAX_ITEMS {
            return Err(Error::InvalidSnapshot);
        }
        let mut previous_id = self.retired;
        let mut previous_time = 0;
        for entry in &self.pending {
            let item = &entry.envelope;
            let queued = entry
                .expires
                .checked_sub(TTL_SECONDS)
                .ok_or(Error::InvalidSnapshot)?;
            if queued < previous_time
                || queued > self.now
                || entry.expires <= self.now
                || item.id <= previous_id
                || !valid_size(item)
            {
                return Err(Error::InvalidSnapshot);
            }
            previous_time = queued;
            previous_id = item.id;
        }
        if self.metrics().wire_bytes > MAX_BYTES || previous_id != self.highest {
            return Err(Error::InvalidSnapshot);
        }
        Ok(())
    }

    // Serialize by reference so a fixture can independently predict the
    // exact checkpoint a child should commit, using the same format.
    pub(crate) fn encode_checkpoint(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        self.validate()?;
        let snapshot = Snapshot {
            version: VERSION,
            mailbox: self,
        };
        let bytes =
            Zeroizing::new(serde_json::to_vec(&snapshot).map_err(|_| Error::InvalidSnapshot)?);
        if bytes.len() > MAX_ENCODED {
            return Err(Error::SnapshotTooLarge);
        }
        Ok(bytes)
    }

    pub(crate) fn commit_checkpoint(
        &self,
        store: &mut Store,
        revision: u64,
    ) -> Result<(u64, Zeroizing<Vec<u8>>), Error> {
        let bytes = self.encode_checkpoint()?;
        Ok((store.commit(revision, &bytes)?, bytes))
    }

    pub(crate) fn read_checkpoint(
        store: &Store,
        sender: &Pin,
        recipient: &Pin,
        expected: Option<(u64, &[u8])>,
    ) -> Result<(u64, Self), Error> {
        let (revision, bytes) = store.read()?.ok_or(Error::InvalidSnapshot)?;
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > MAX_ENCODED {
            return Err(Error::SnapshotTooLarge);
        }
        if expected.is_some_and(|(rev, reference)| rev != revision || reference != bytes.as_slice())
        {
            return Err(Error::InvalidSnapshot);
        }
        let Snapshot { version, mailbox }: Snapshot =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
        if version != VERSION || sender != &mailbox.sender || recipient != &mailbox.recipient {
            return Err(Error::InvalidSnapshot);
        }
        mailbox.validate()?;
        Ok((revision, mailbox))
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
