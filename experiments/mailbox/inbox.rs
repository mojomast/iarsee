//! A private application inbox for one pinned route. The queue never receives
//! the inbox key or plaintext. Each committed row also serves as its retry marker.
use super::{Writer, database, secret};
use crate::{
    mls::{Device, Envelope, Pin, Session},
    queue::{MAX_BYTES, MAX_ITEMS, Mailbox, valid_size},
};
use iarsee_private_store::Store;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};
use zeroize::{Zeroize, Zeroizing};

const MAX_ENCODED: usize = MAX_BYTES * 8 + 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    wire: Envelope,
    body: Vec<u8>,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.body.zeroize();
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inbox {
    version: u8,
    sender: Pin,
    recipient: Pin,
    records: Vec<Record>,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Storage,
    Invalid,
    Route,
    Conflict,
    Unknown,
    Full,
    Open,
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    RetryAck,
    Gone,
}

// Keep the authenticated application result across an uncertain write. Only
// this read can be retried; it has neither a writer nor an MLS provider.
struct PendingAcceptance {
    sender: Pin,
    recipient: Pin,
    expected: Record,
}

impl PendingAcceptance {
    fn confirm(&self, path: &Path, key: &[u8; 32]) -> Result<Envelope, Failure> {
        let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
        let (_, saved) = Inbox::read(&store, &self.sender, &self.recipient)?;
        let latest = saved.records.last().ok_or(Failure::Unknown)?;
        if latest != &self.expected {
            return Err(Failure::Conflict);
        }
        Ok(latest.wire.clone())
    }
}

impl Inbox {
    fn validate(&self, sender: &Pin, recipient: &Pin) -> Result<(), Failure> {
        if &self.sender != sender || &self.recipient != recipient || sender == recipient {
            return Err(Failure::Route);
        }
        if self.version != 1 || self.records.len() > MAX_ITEMS {
            return Err(Failure::Invalid);
        }
        let mut previous = 0;
        let mut bytes = 0;
        for record in &self.records {
            if record.wire.id <= previous
                || !valid_size(&record.wire)
                || record.body.len() > record.wire.message.len()
            {
                return Err(Failure::Invalid);
            }
            previous = record.wire.id;
            bytes += record.wire.size();
        }
        if bytes > MAX_BYTES {
            return Err(Failure::Full);
        }
        Ok(())
    }

    fn commit(&self, store: &mut Store, revision: u64) -> Result<(), Failure> {
        self.validate(&self.sender, &self.recipient)?;
        let bytes = Zeroizing::new(serde_json::to_vec(self).map_err(|_| Failure::Invalid)?);
        if bytes.len() > MAX_ENCODED {
            return Err(Failure::Full);
        }
        store
            .commit(revision, &bytes)
            .map_err(|_| Failure::Storage)?;
        Ok(())
    }

    fn read(store: &Store, sender: &Pin, recipient: &Pin) -> Result<(u64, Self), Failure> {
        let (revision, bytes) = store
            .read()
            .map_err(|_| Failure::Storage)?
            .ok_or(Failure::Unknown)?;
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > MAX_ENCODED {
            return Err(Failure::Invalid);
        }
        let inbox: Self = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
        inbox.validate(sender, recipient)?;
        Ok((revision, inbox))
    }

    // Only a committed record can request an ACK. No MLS state is used here.
    fn reconcile(
        store: &Store,
        sender: &Pin,
        recipient: &Pin,
        head: Option<&Envelope>,
    ) -> Result<Decision, Failure> {
        let (_, inbox) = Self::read(store, sender, recipient)?;
        // Only the most recent delivery can still need its FIFO head ACK.
        let saved = inbox.records.last().ok_or(Failure::Unknown)?;
        match head {
            Some(item) if item == &saved.wire => Ok(Decision::RetryAck),
            Some(item) if item.id <= saved.wire.id => Err(Failure::Conflict),
            _ => Ok(Decision::Gone),
        }
    }

    fn attempt(
        mut store: Store,
        queue: &Mailbox,
        device: &Device,
        write: impl FnOnce(&Self, &mut Store, u64) -> Result<(), Failure>,
    ) -> Result<PendingAcceptance, Failure> {
        let head = queue
            .peek(device.caller())
            .map_err(|_| Failure::Route)?
            .ok_or(Failure::Unknown)?;
        let (revision, mut inbox) = Self::read(&store, &queue.sender, &device.pin())?;
        if let Some(saved) = inbox.records.last()
            && saved.wire.id >= head.id
        {
            if &saved.wire != head {
                return Err(Failure::Conflict);
            }
        } else {
            let used: usize = inbox.records.iter().map(|r| r.wire.size()).sum();
            if inbox.records.len() == MAX_ITEMS || used + head.size() > MAX_BYTES {
                return Err(Failure::Full);
            }
            let body = device
                .open(&inbox.sender, head)
                .map_err(|_| Failure::Open)?;
            inbox.records.push(Record {
                wire: head.clone(),
                body,
            });
            // A storage error may arrive on either side of the durable commit.
            // In both cases close the writer and require independent evidence.
            match write(&inbox, &mut store, revision) {
                Ok(()) | Err(Failure::Storage) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(PendingAcceptance {
            sender: inbox.sender,
            recipient: inbox.recipient,
            expected: inbox.records.pop().ok_or(Failure::Unknown)?,
        })
    }

    fn accept(
        path: &Path,
        key: &[u8; 32],
        queue: &Mailbox,
        device: &Device,
    ) -> Result<Envelope, Failure> {
        let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
        Self::attempt(store, queue, device, Self::commit)?.confirm(path, key)
    }
}

fn initialize(path: &Path, key: &[u8; 32], queue: &Mailbox) {
    let mut store = Store::open(path, *key).unwrap();
    let inbox = Inbox {
        version: 1,
        sender: queue.sender.clone(),
        recipient: queue.recipient.clone(),
        records: Vec::new(),
    };
    inbox.commit(&mut store, 0).unwrap();
}

// The broker checks the same route and complete observed head again. A race
// after this check still has to pass the queue store's revision comparison.
fn stage_ack(
    writer: &mut Writer,
    session: &Session,
    sender: &Pin,
    seen: &Envelope,
) -> Result<(), Failure> {
    let queue = &mut writer.mailbox;
    if &queue.sender != sender {
        return Err(Failure::Route);
    }
    if queue.peek(session.caller()).map_err(|_| Failure::Route)? != Some(seen) {
        return Err(Failure::Conflict);
    }
    queue
        .ack(session.caller(), seen.id)
        .map_err(|_| Failure::Conflict)
}

const CHILD: &str = "IARSEE_MAILBOX_TEST_INBOX";
const TEXT: &[u8] = b"accepted once before acknowledgement";

// The child sees the independent inbox key, expected pins and the
// presented queue head. The two exit codes carry only the requested action.
fn restarted_recipient(path: &Path) -> Decision {
    let mut input = std::io::stdin().lock();
    let mut key = Zeroizing::new([0; 32]);
    input.read_exact(&mut *key).unwrap();
    let (sender, recipient, head): (Pin, Pin, Option<Envelope>) =
        serde_json::from_reader(input).unwrap();
    let store = Store::open_existing(path, *key).unwrap();
    let decision = Inbox::reconcile(&store, &sender, &recipient, head.as_ref()).unwrap();
    let (revision, inbox) = Inbox::read(&store, &sender, &recipient).unwrap();
    assert_eq!((revision, inbox.records.len()), (2, 1));
    assert!(inbox.records[0].body == TEXT);
    decision
}

fn restart(path: &Path, key: &[u8; 32], queue: &Mailbox, session: &Session) -> Option<Envelope> {
    let head = queue.peek(session.caller()).unwrap().cloned();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "queue::checkpoint::inbox::recipient_restart"])
        .env(CHILD, path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(key).unwrap();
    serde_json::to_writer(pipe, &(&queue.sender, &queue.recipient, &head)).unwrap();
    match child.wait().unwrap().code() {
        Some(20) => Some(head.expect("retry requires the original observed head")),
        Some(21) => None,
        _ => panic!("recipient did not return a recovery decision"),
    }
}

#[test]
fn recipient_restart() {
    if let Some(path) = std::env::var_os(CHILD) {
        std::process::exit(match restarted_recipient(Path::new(&path)) {
            Decision::RetryAck => 20,
            Decision::Gone => 21,
        });
    }
    let (_queue_dir, queue_path) = database();
    let (_inbox_dir, inbox_path) = database();
    let queue_key = secret();
    let inbox_key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let session = b.session();
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let first = b.publish().unwrap();
    let second = b.publish().unwrap();
    for (id, package) in [(7, first), (9, second)] {
        let item = a.seal(&recipient, &package, id, TEXT).unwrap();
        queue.put(a.caller(), &item).unwrap();
    }
    drop(a);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = || Writer::reopen(&queue_path, &queue_key, &sender, &recipient, 60).unwrap();
    {
        let mut writer = reopen();
        initialize(&inbox_path, &inbox_key, &writer.mailbox);
        let seen = Inbox::accept(&inbox_path, &inbox_key, &writer.mailbox, &b).unwrap();
        assert!(Inbox::accept(&inbox_path, &inbox_key, &writer.mailbox, &b).unwrap() == seen);
        stage_ack(&mut writer, &session, &sender, &seen).unwrap();
        // First ambiguity: the queue writer exits before its commit.
    }
    drop(b);
    let mut retry = reopen();
    let seen = restart(&inbox_path, &inbox_key, &retry.mailbox, &session).unwrap();
    assert_eq!(seen.id, 7);
    stage_ack(&mut retry, &session, &sender, &seen).unwrap();
    retry.commit().unwrap(); // Second ambiguity: committed, reply lost.

    let mut next = reopen();
    assert!(restart(&inbox_path, &inbox_key, &next.mailbox, &session).is_none());
    assert_eq!(
        stage_ack(&mut next, &session, &sender, &seen),
        Err(Failure::Conflict)
    );
    assert_eq!(next.mailbox.peek(session.caller()).unwrap().unwrap().id, 9);
    assert_eq!(next.revision, 2);
}

#[test]
fn conflicting_wire_or_another_route_cannot_authorize_retry() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let mut queue = Mailbox::new(a.pin(), b.pin());
    let original = a.seal(&b.pin(), &b.publish().unwrap(), 3, TEXT).unwrap();
    queue.put(a.caller(), &original).unwrap();
    initialize(&path, &key, &queue);
    Inbox::accept(&path, &key, &queue, &b).unwrap();
    assert!(Store::open_existing(&path, *secret()).is_err());
    let store = Store::open_existing(&path, *key).unwrap();
    for (sender, recipient) in [
        (b.pin(), a.pin()),
        (Device::new("alice").pin(), b.pin()),
        (a.pin(), Device::new("bob").pin()),
    ] {
        assert_eq!(
            Inbox::reconcile(&store, &sender, &recipient, Some(&original)),
            Err(Failure::Route)
        );
    }
    let mut changed_welcome = original.clone();
    changed_welcome.welcome[0] ^= 1;
    let mut changed_message = original.clone();
    changed_message.message[0] ^= 1;
    for changed in [changed_welcome, changed_message] {
        let mut other = Mailbox::new(a.pin(), b.pin());
        other.put(a.caller(), &changed).unwrap();
        assert!(matches!(
            Inbox::accept(&path, &key, &other, &b),
            Err(Failure::Conflict)
        ));
        assert_eq!(
            Inbox::reconcile(&store, &a.pin(), &b.pin(), Some(&changed)),
            Err(Failure::Conflict)
        );
        assert!(other.peek(b.caller()).unwrap() == Some(&changed));
    }
    assert_eq!(
        Inbox::reconcile(&store, &a.pin(), &b.pin(), None),
        Ok(Decision::Gone)
    );
    let (revision, inbox) = Inbox::read(&store, &a.pin(), &b.pin()).unwrap();
    assert_eq!((revision, inbox.records.len()), (2, 1));
    assert!(inbox.records[0].wire == original);
}

#[test]
fn unavailable_inbox_before_mls_open_retries_after_queue_restart() {
    let (_queue_dir, queue_path) = database();
    let (_inbox_dir, inbox_path) = database();
    let (queue_key, inbox_key) = (secret(), secret());
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let item = a.seal(&recipient, &b.publish().unwrap(), 7, TEXT).unwrap();
    queue.put(a.caller(), &item).unwrap();
    drop(a);
    initialize(&inbox_path, &inbox_key, &queue);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();

    let reopen = |now| Writer::reopen(&queue_path, &queue_key, &sender, &recipient, now).unwrap();
    let deliver = |writer: &mut Writer| {
        let seen = Inbox::accept(&inbox_path, &inbox_key, &writer.mailbox, &b)?;
        stage_ack(writer, &b.session(), &sender, &seen)
    };

    // Move the closed database out of reach before touching the one-time Welcome.
    let offline = inbox_path.with_extension("offline");
    std::fs::rename(&inbox_path, &offline).unwrap();
    let mut first = reopen(10);
    assert_eq!(deliver(&mut first), Err(Failure::Storage));
    assert!(!inbox_path.exists());
    assert!(first.mailbox.peek(b.caller()).unwrap() == Some(&item));
    drop(first);

    std::fs::rename(&offline, &inbox_path).unwrap();
    let mut retry = reopen(20);
    assert_eq!(retry.revision, 1);
    assert!(retry.mailbox.peek(b.caller()).unwrap() == Some(&item));
    deliver(&mut retry).unwrap();
    let store = Store::open_existing(&inbox_path, *inbox_key).unwrap();
    let (revision, inbox) = Inbox::read(&store, &sender, &recipient).unwrap();
    assert_eq!((revision, inbox.records.len()), (2, 1));
    assert!(inbox.records[0].wire == item && inbox.records[0].body == TEXT);
    assert_eq!(retry.commit().unwrap(), 2);
    assert!(reopen(30).mailbox.peek(b.caller()).unwrap().is_none());
}

enum WriteOutcome {
    Committed,
    NoCommit,
    Different(fn(&mut Inbox)),
    Unavailable,
}

fn check_lost_result(outcome: WriteOutcome, expected: Result<(), Failure>) {
    let (_queue_dir, queue_path) = database();
    let (_inbox_dir, inbox_path) = database();
    let (queue_key, inbox_key) = (secret(), secret());
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let session = b.session();
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let item = a.seal(&recipient, &b.publish().unwrap(), 7, TEXT).unwrap();
    queue.put(a.caller(), &item).unwrap();
    drop(a);
    initialize(&inbox_path, &inbox_key, &queue);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = || Writer::reopen(&queue_path, &queue_key, &sender, &recipient, 60).unwrap();
    let store = Store::open_existing(&inbox_path, *inbox_key).unwrap();
    let lose_result = |candidate: &Inbox, store: &mut Store, revision| {
        assert_eq!(revision, 1);
        assert!(candidate.records[0].wire == item && candidate.records[0].body == TEXT);
        match outcome {
            WriteOutcome::NoCommit => {}
            WriteOutcome::Different(change) => {
                // An authenticated, structurally valid alternative at the same revision.
                let mut other = candidate.clone();
                change(&mut other);
                other.commit(store, revision).unwrap();
            }
            WriteOutcome::Committed | WriteOutcome::Unavailable => {
                candidate.commit(store, revision).unwrap();
            }
        }
        Err(Failure::Storage) // The recipient sees the same result in every case.
    };
    let pending = Inbox::attempt(store, &reopen().mailbox, &b, lose_result).unwrap();
    drop(b);

    let offline = inbox_path.with_extension("offline");
    if matches!(outcome, WriteOutcome::Unavailable) {
        std::fs::rename(&inbox_path, &offline).unwrap();
    }
    let confirm_and_ack = |writer: &mut Writer| {
        let seen = pending.confirm(&inbox_path, &inbox_key)?;
        // Rejection must happen at the recipient, before the broker's check.
        assert!(seen == item);
        stage_ack(writer, &session, &sender, &seen).unwrap();
        Ok(())
    };
    let mut writer = reopen();
    let result = confirm_and_ack(&mut writer);
    assert_eq!(result, expected);
    if result.is_err() {
        assert!(writer.mailbox.peek(session.caller()).unwrap() == Some(&item));
        drop(writer);
        writer = reopen();
        assert_eq!(writer.revision, 1);
        assert!(writer.mailbox.peek(session.caller()).unwrap() == Some(&item));
        if matches!(outcome, WriteOutcome::NoCommit) {
            let store = Store::open_existing(&inbox_path, *inbox_key).unwrap();
            let (revision, inbox) = Inbox::read(&store, &sender, &recipient).unwrap();
            assert_eq!((revision, inbox.records.len()), (1, 0));
        }
        if !matches!(outcome, WriteOutcome::Unavailable) {
            return;
        }
        assert!(!inbox_path.exists());
        std::fs::rename(&offline, &inbox_path).unwrap();
        confirm_and_ack(&mut writer).unwrap();
    }
    assert_eq!(writer.commit().unwrap(), 2);
    assert!(reopen().mailbox.peek(session.caller()).unwrap().is_none());
    let store = Store::open_existing(&inbox_path, *inbox_key).unwrap();
    let (revision, inbox) = Inbox::read(&store, &sender, &recipient).unwrap();
    assert_eq!((revision, inbox.records.len()), (2, 1));
    assert!(inbox.records[0].wire == item && inbox.records[0].body == TEXT);
}

#[test]
fn lost_inbox_result_after_commit_confirms_once() {
    check_lost_result(WriteOutcome::Committed, Ok(()));
}

#[test]
fn lost_inbox_result_without_commit_leaves_head_pending() {
    check_lost_result(WriteOutcome::NoCommit, Err(Failure::Unknown));
}

#[test]
fn lost_inbox_result_requires_both_pins_id_full_wire_and_body() {
    use WriteOutcome::Different;
    for outcome in [
        Different(|i| i.sender = Device::new("alice").pin()),
        Different(|i| i.recipient = Device::new("bob").pin()),
    ] {
        check_lost_result(outcome, Err(Failure::Route));
    }
    for outcome in [
        Different(|i| i.records[0].wire.id += 1),
        Different(|i| *i.records[0].wire.welcome.last_mut().unwrap() ^= 1),
        Different(|i| *i.records[0].wire.message.last_mut().unwrap() ^= 1),
        Different(|i| *i.records[0].body.last_mut().unwrap() ^= 1),
    ] {
        check_lost_result(outcome, Err(Failure::Conflict));
    }
}

#[test]
fn lost_inbox_result_unreadable_retries_only_the_read() {
    check_lost_result(WriteOutcome::Unavailable, Err(Failure::Storage));
}

#[test]
fn crash_after_open_before_inbox_commit_leaves_no_ack_authority() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let session = b.session();
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let item = a.seal(&recipient, &b.publish().unwrap(), 1, TEXT).unwrap();
    queue.put(a.caller(), &item).unwrap();
    initialize(&path, &key, &queue);
    {
        let head = queue.peek(b.caller()).unwrap().unwrap();
        let body = Zeroizing::new(b.open(&sender, head).unwrap());
        assert!(body.as_slice() == TEXT);
        // Fault boundary: discard the open result and provider before saving.
    }
    drop(b);
    let store = Store::open_existing(&path, *key).unwrap();
    let head = queue.peek(session.caller()).unwrap();
    assert_eq!(
        Inbox::reconcile(&store, &sender, &recipient, head),
        Err(Failure::Unknown)
    );
    assert!(head == Some(&item));
    let replacement = Device::new("bob");
    assert!(replacement.open(&sender, &item).is_err());
    assert!(queue.peek(replacement.caller()).is_err());
    queue.advance(crate::queue::TTL_SECONDS).unwrap();
    assert!(queue.peek(session.caller()).unwrap().is_none());
}
