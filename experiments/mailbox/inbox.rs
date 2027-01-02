//! A private application inbox for one pinned route. The queue never receives
//! the inbox key or plaintext. Only accepted records can authorize an ACK.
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
const VERSION: u8 = 2;

#[path = "interruption.rs"]
mod interruption;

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

// A required field: an older snapshot without the guard must not imply Ready.
#[derive(Clone, Serialize, Deserialize)]
enum Receive {
    Ready,
    Opening(Envelope),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inbox {
    version: u8,
    sender: Pin,
    recipient: Pin,
    records: Vec<Record>,
    receive: Receive,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Storage,
    Invalid,
    Route,
    Conflict,
    Unknown,
    Full,
    NeedsNewSession,
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    RetryAck,
    Gone,
}

// A raw queue head or an Opening marker is insufficient to stage an ACK.
#[derive(PartialEq, Eq)]
struct AckRequest(Envelope);

// Keep the authenticated application result across an uncertain write. Only
// this read can be retried; it has neither a writer nor an MLS provider.
struct PendingAcceptance {
    sender: Pin,
    recipient: Pin,
    expected: Record,
}

impl PendingAcceptance {
    fn confirm(&self, path: &Path, key: &[u8; 32]) -> Result<AckRequest, Failure> {
        let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
        let (_, saved) = Inbox::read_ready(&store, &self.sender, &self.recipient)?;
        let latest = saved.records.last().ok_or(Failure::Unknown)?;
        if latest != &self.expected {
            return Err(Failure::Conflict);
        }
        Ok(AckRequest(latest.wire.clone()))
    }
}

impl Inbox {
    fn validate(&self, sender: &Pin, recipient: &Pin) -> Result<(), Failure> {
        if &self.sender != sender || &self.recipient != recipient || sender == recipient {
            return Err(Failure::Route);
        }
        if self.version != VERSION {
            return Err(Failure::Invalid);
        }
        let opening = match &self.receive {
            Receive::Ready => None,
            Receive::Opening(wire) => Some(wire),
        };
        if self.records.len() + usize::from(opening.is_some()) > MAX_ITEMS {
            return Err(Failure::Full);
        }
        let mut previous = 0;
        let mut bytes = 0;
        for wire in self.records.iter().map(|r| &r.wire).chain(opening) {
            if wire.id <= previous || !valid_size(wire) {
                return Err(Failure::Invalid);
            }
            previous = wire.id;
            bytes += wire.size();
        }
        if self
            .records
            .iter()
            .any(|r| r.body.len() > r.wire.message.len())
        {
            return Err(Failure::Invalid);
        }
        if bytes > MAX_BYTES {
            return Err(Failure::Full);
        }
        Ok(())
    }

    fn commit(&self, store: &mut Store, revision: u64) -> Result<u64, Failure> {
        self.validate(&self.sender, &self.recipient)?;
        let bytes = Zeroizing::new(serde_json::to_vec(self).map_err(|_| Failure::Invalid)?);
        if bytes.len() > MAX_ENCODED {
            return Err(Failure::Full);
        }
        store.commit(revision, &bytes).map_err(|_| Failure::Storage)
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

    // Never resume an interrupted open, even if the head changed or expired.
    fn read_ready(store: &Store, sender: &Pin, recipient: &Pin) -> Result<(u64, Self), Failure> {
        let (revision, inbox) = Self::read(store, sender, recipient)?;
        if matches!(inbox.receive, Receive::Opening(_)) {
            return Err(Failure::NeedsNewSession);
        }
        Ok((revision, inbox))
    }

    // Only a committed record can request an ACK. No MLS state is used here.
    fn reconcile(
        store: &Store,
        sender: &Pin,
        recipient: &Pin,
        head: Option<&Envelope>,
    ) -> Result<Decision, Failure> {
        let (_, inbox) = Self::read_ready(store, sender, recipient)?;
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
        write: impl FnOnce(&Self, &mut Store, u64) -> Result<u64, Failure>,
    ) -> Result<PendingAcceptance, Failure> {
        let head = queue.peek(device.caller()).map_err(|_| Failure::Route)?;
        let (revision, mut inbox) = Self::read_ready(&store, &queue.sender, &device.pin())?;
        let head = head.ok_or(Failure::Unknown)?;
        if let Some(saved) = inbox.records.last()
            && saved.wire.id >= head.id
        {
            if &saved.wire != head {
                return Err(Failure::Conflict);
            }
        } else {
            // Only the caller that successfully commits the exact head may
            // touch the one-time MLS state. Validation includes its quota.
            inbox.receive = Receive::Opening(head.clone());
            let marked = inbox.commit(&mut store, revision)?;
            let body = device
                .open(&inbox.sender, head)
                .map_err(|_| Failure::NeedsNewSession)?;
            // Replace the marker and append acceptance in one revision.
            inbox.receive = Receive::Ready;
            inbox.records.push(Record {
                wire: head.clone(),
                body,
            });
            // A storage error may arrive on either side of the durable commit.
            // In both cases close the writer and require independent evidence.
            match write(&inbox, &mut store, marked) {
                Ok(_) | Err(Failure::Storage) => {}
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
    ) -> Result<AckRequest, Failure> {
        let store = Store::open_existing(path, *key).map_err(|_| Failure::Storage)?;
        Self::attempt(store, queue, device, Self::commit)?.confirm(path, key)
    }
}

fn initialize(path: &Path, key: &[u8; 32], queue: &Mailbox) {
    let mut store = Store::open(path, *key).unwrap();
    let inbox = Inbox {
        version: VERSION,
        sender: queue.sender.clone(),
        recipient: queue.recipient.clone(),
        records: Vec::new(),
        receive: Receive::Ready,
    };
    inbox.commit(&mut store, 0).unwrap();
}

// The broker checks the same route and complete observed head again. A race
// after this check still has to pass the queue store's revision comparison.
fn stage_ack(
    writer: &mut Writer,
    session: &Session,
    sender: &Pin,
    AckRequest(seen): &AckRequest,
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
// presented queue head. The exit codes carry only the recovery decision.
fn restarted_recipient(path: &Path) -> Result<Decision, Failure> {
    let mut input = std::io::stdin().lock();
    let mut key = Zeroizing::new([0; 32]);
    input.read_exact(&mut *key).unwrap();
    let (sender, recipient, head): (Pin, Pin, Option<Envelope>) =
        serde_json::from_reader(input).unwrap();
    let store = Store::open_existing(path, *key).unwrap();
    let decision = Inbox::reconcile(&store, &sender, &recipient, head.as_ref());
    let (revision, inbox) = Inbox::read(&store, &sender, &recipient).unwrap();
    match inbox.receive {
        Receive::Opening(wire) => {
            assert_eq!((revision, inbox.records.len()), (2, 0));
            assert!(head.as_ref() == Some(&wire));
            assert_eq!(decision, Err(Failure::NeedsNewSession));
        }
        Receive::Ready => {
            assert_eq!((revision, inbox.records.len()), (3, 1));
            assert!(inbox.records[0].body == TEXT);
        }
    }
    decision
}

fn restart(
    path: &Path,
    key: &[u8; 32],
    queue: &Mailbox,
    session: &Session,
) -> Result<Option<AckRequest>, Failure> {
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
        Some(20) => Ok(Some(AckRequest(head.expect("retry requires a head")))),
        Some(21) => Ok(None),
        Some(22) => Err(Failure::NeedsNewSession),
        _ => panic!("recipient did not return a recovery decision"),
    }
}

#[test]
fn recipient_restart() {
    if let Some(path) = std::env::var_os(CHILD) {
        std::process::exit(match restarted_recipient(Path::new(&path)) {
            Ok(Decision::RetryAck) => 20,
            Ok(Decision::Gone) => 21,
            Err(Failure::NeedsNewSession) => 22,
            Err(error) => panic!("unexpected recovery failure: {error:?}"),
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
    let seen = restart(&inbox_path, &inbox_key, &retry.mailbox, &session)
        .unwrap()
        .unwrap();
    assert_eq!(seen.0.id, 7);
    stage_ack(&mut retry, &session, &sender, &seen).unwrap();
    retry.commit().unwrap(); // Second ambiguity: committed, reply lost.

    let mut next = reopen();
    assert!(
        restart(&inbox_path, &inbox_key, &next.mailbox, &session)
            .unwrap()
            .is_none()
    );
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
    assert_eq!((revision, inbox.records.len()), (3, 1));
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
    assert_eq!((revision, inbox.records.len()), (3, 1));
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
        assert_eq!(revision, 2);
        assert!(matches!(candidate.receive, Receive::Ready));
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
        assert!(seen.0 == item);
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
            assert_eq!((revision, inbox.records.len()), (2, 0));
            assert!(matches!(inbox.receive, Receive::Opening(wire) if wire == item));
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
    assert_eq!((revision, inbox.records.len()), (3, 1));
    assert!(matches!(inbox.receive, Receive::Ready));
    assert!(inbox.records[0].wire == item && inbox.records[0].body == TEXT);
}

#[test]
fn lost_inbox_result_after_commit_confirms_once() {
    check_lost_result(WriteOutcome::Committed, Ok(()));
}

#[test]
fn lost_inbox_result_without_commit_leaves_head_pending() {
    check_lost_result(WriteOutcome::NoCommit, Err(Failure::NeedsNewSession));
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
fn marker_counts_toward_inbox_limits_and_follows_accepted_ids() {
    use crate::{queue::MAX_ITEM_BYTES, tests::opaque};
    let sender = Device::new("alice").pin();
    let recipient = Device::new("bob").pin();
    let record = |id, bytes| Record {
        wire: opaque(id, bytes),
        body: vec![1],
    };
    let mut inbox = Inbox {
        version: VERSION,
        sender: sender.clone(),
        recipient: recipient.clone(),
        records: vec![record(1, MAX_ITEM_BYTES)],
        receive: Receive::Opening(opaque(2, MAX_ITEM_BYTES)),
    };
    let validate = |inbox: &Inbox| inbox.validate(&sender, &recipient);
    assert_eq!(validate(&inbox), Ok(()));
    inbox.records.push(record(2, 2));
    inbox.receive = Receive::Opening(opaque(3, MAX_ITEM_BYTES));
    assert_eq!(validate(&inbox), Err(Failure::Full));
    inbox.records = (1..=MAX_ITEMS as u64).map(|id| record(id, 2)).collect();
    inbox.receive = Receive::Opening(opaque(MAX_ITEMS as u64 + 1, 2));
    assert_eq!(validate(&inbox), Err(Failure::Full));
    inbox.records.truncate(1);
    for wire in [opaque(1, 2), opaque(2, 1), opaque(2, MAX_ITEM_BYTES + 1)] {
        inbox.receive = Receive::Opening(wire);
        assert_eq!(validate(&inbox), Err(Failure::Invalid));
    }
}

#[test]
fn marker_before_open_blocks_unused_welcome_and_prior_ack() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let first = a.seal(&recipient, &b.publish().unwrap(), 1, TEXT).unwrap();
    let next = a.seal(&recipient, &b.publish().unwrap(), 2, TEXT).unwrap();
    queue.put(a.caller(), &first).unwrap();
    queue.put(a.caller(), &next).unwrap();
    initialize(&path, &key, &queue);
    let open = || Store::open_existing(&path, *key).unwrap();
    let prior = Inbox::attempt(open(), &queue, &b, Inbox::commit).unwrap();
    let ack = prior.confirm(&path, &key).unwrap();
    queue.ack(b.caller(), ack.0.id).unwrap();

    // Simulate losing the marker commit result before any MLS call for ID 2.
    let (revision, mut inbox) = Inbox::read_ready(&open(), &sender, &recipient).unwrap();
    let stale = inbox.clone();
    inbox.receive = Receive::Opening(next.clone());
    assert_eq!(inbox.commit(&mut open(), revision), Ok(4));
    assert_eq!(stale.commit(&mut open(), revision), Err(Failure::Storage));
    drop(inbox);

    // Even the still-live device and an unused valid package cannot resume.
    assert!(matches!(
        Inbox::accept(&path, &key, &queue, &b),
        Err(Failure::NeedsNewSession)
    ));
    assert!(matches!(
        prior.confirm(&path, &key),
        Err(Failure::NeedsNewSession)
    ));
    for head in [Some(&first), Some(&next), None] {
        assert_eq!(
            Inbox::reconcile(&open(), &sender, &recipient, head),
            Err(Failure::NeedsNewSession)
        );
    }
    let (revision, saved) = Inbox::read(&open(), &sender, &recipient).unwrap();
    assert_eq!((revision, saved.records.len()), (4, 1));
    assert!(saved.records[0].wire == first && saved.records[0].body == TEXT);
    assert!(matches!(saved.receive, Receive::Opening(wire) if wire == next));
    assert!(queue.peek(b.caller()).unwrap() == Some(&next));
}

#[test]
fn failed_mls_validation_leaves_the_exact_marker() {
    let (_dir, path) = database();
    let key = secret();
    let a = Device::new("alice");
    let b = Device::new("bob");
    let mut queue = Mailbox::new(a.pin(), b.pin());
    let mut item = a.seal(&b.pin(), &b.publish().unwrap(), 1, TEXT).unwrap();
    item.id = 2; // MLS authenticated data still binds ID 1.
    queue.put(a.caller(), &item).unwrap();
    initialize(&path, &key, &queue);
    assert!(matches!(
        Inbox::accept(&path, &key, &queue, &b),
        Err(Failure::NeedsNewSession)
    ));
    let store = Store::open_existing(&path, *key).unwrap();
    let (revision, saved) = Inbox::read(&store, &a.pin(), &b.pin()).unwrap();
    assert_eq!((revision, saved.records.len()), (2, 0));
    assert!(matches!(saved.receive, Receive::Opening(wire) if wire == item));
    assert!(queue.peek(b.caller()).unwrap() == Some(&item));
}

#[test]
fn crash_after_open_before_inbox_commit_leaves_no_ack_authority() {
    let (_queue_dir, queue_path) = database();
    let (_inbox_dir, path) = database();
    let (queue_key, key) = (secret(), secret());
    let a = Device::new("alice");
    let b = Device::new("bob");
    let (sender, recipient) = (a.pin(), b.pin());
    let session = b.session();
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let item = a.seal(&recipient, &b.publish().unwrap(), 1, TEXT).unwrap();
    queue.put(a.caller(), &item).unwrap();
    drop(a);
    initialize(&path, &key, &queue);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = |now| Writer::reopen(&queue_path, &queue_key, &sender, &recipient, now).unwrap();
    let store = Store::open_existing(&path, *key).unwrap();
    let stop = |candidate: &Inbox, _: &mut Store, revision| {
        assert_eq!(revision, 2);
        assert!(candidate.records[0].body == TEXT);
        Err(Failure::Storage)
    };
    // Discard the opened body and device without committing or confirming.
    drop(Inbox::attempt(store, &reopen(60).mailbox, &b, stop).unwrap());
    drop(b);

    // A new process independently verifies the persisted marker and both
    // wire fields. The parent retains only the broker session and test keys.
    assert!(matches!(
        restart(&path, &key, &reopen(60).mailbox, &session),
        Err(Failure::NeedsNewSession)
    ));
    let original = reopen(61);
    assert_eq!(original.revision, 1);
    assert!(original.mailbox.peek(session.caller()).unwrap() == Some(&item));

    // Independent fixture pairing; no device, package, body or store is restored.
    let fresh_a = Device::new("alice");
    let fresh_b = Device::new("bob");
    assert!(fresh_a.pin() != sender && fresh_b.pin() != recipient);
    assert!(original.mailbox.peek(fresh_b.caller()).is_err());
    let store = Store::open_existing(&path, *key).unwrap();
    assert_eq!(
        Inbox::reconcile(&store, &fresh_a.pin(), &fresh_b.pin(), Some(&item)),
        Err(Failure::Route)
    );
    deliver_in_fresh_session(fresh_a, fresh_b, &session);
    drop(original);

    let expired = reopen(crate::queue::TTL_SECONDS);
    assert!(expired.mailbox.peek(session.caller()).unwrap().is_none());
    assert_eq!(expired.commit().unwrap(), 2);
    assert_eq!(
        Inbox::reconcile(&store, &sender, &recipient, None),
        Err(Failure::NeedsNewSession)
    );
}

fn deliver_in_fresh_session(a: Device, b: Device, old_session: &Session) {
    let (_queue_dir, queue_path) = database();
    let (_inbox_dir, path) = database();
    let (queue_key, key) = (secret(), secret());
    let (sender, recipient) = (a.pin(), b.pin());
    let mut queue = Mailbox::new(sender.clone(), recipient.clone());
    let text = b"new message after independent pairing";
    let item = a.seal(&recipient, &b.publish().unwrap(), 2, text).unwrap();
    queue.put(a.caller(), &item).unwrap();
    assert!(queue.peek(old_session.caller()).is_err());
    initialize(&path, &key, &queue);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let reopen = || Writer::reopen(&queue_path, &queue_key, &sender, &recipient, 60).unwrap();
    let mut writer = reopen();
    let ack = Inbox::accept(&path, &key, &writer.mailbox, &b).unwrap();
    stage_ack(&mut writer, &b.session(), &sender, &ack).unwrap();
    assert_eq!(writer.commit().unwrap(), 2);
    assert!(reopen().mailbox.peek(b.caller()).unwrap().is_none());
    let store = Store::open_existing(&path, *key).unwrap();
    let (revision, saved) = Inbox::read_ready(&store, &sender, &recipient).unwrap();
    assert_eq!((revision, saved.records.len()), (3, 1));
    assert!(saved.records[0].wire == item && saved.records[0].body == text);
}
