//! Test-only process loss before staging, after staging and after acceptance.
use super::*;
use std::time::Duration;

const ROLE: &str = "IARSEE_TEST_INBOX_EXIT";
const FILTER: &str = "queue::checkpoint::inbox::interruption::recipient_exits_before_ack";
const MARKED: i32 = 31;
const ACCEPTED: i32 = 32;
const STAGED: i32 = 33;

// The child owns both MLS providers. Only public pins and encrypted wire
// bytes leave the child. The parent keeps the two temporary storage keys.
fn receive_and_exit() {
    assert!(std::env::args_os().skip(1).eq(["--exact", FILTER]));
    let deadline = Instant::now() + TIMEOUT;
    let (queue_key, inbox_key, (folder, boundary)) = timed_io(deadline, || {
        let mut input = std::io::stdin().lock();
        let (mut queue_key, mut inbox_key) = (Zeroizing::new([0; 32]), Zeroizing::new([0; 32]));
        input.read_exact(&mut *queue_key)?;
        input.read_exact(&mut *inbox_key)?;
        let args: (String, i32) = serde_json::from_reader(input.take(256))?;
        Ok((queue_key, inbox_key, args))
    })
    .expect("interruption input failed or timed out");
    assert!(matches!(boundary, MARKED | STAGED | ACCEPTED));
    assert!(
        folder.starts_with(".tmp")
            && folder
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.')
    );
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(folder);
    assert!(std::fs::symlink_metadata(&dir).unwrap().is_dir());
    let queue_path = dir.join("queue.sqlite");
    let inbox_path = dir.join("inbox.sqlite");
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());

    let alice = Device::new("alice");
    let bob = Device::new("bob");
    let mut queue = Mailbox::new(alice.pin(), bob.pin());
    let item = alice
        .seal(&bob.pin(), &bob.publish().unwrap(), 1, TEXT)
        .unwrap();
    queue.put(alice.caller(), &item).unwrap();
    initialize(&inbox_path, &inbox_key, &queue);
    Writer::create(&queue_path, &queue_key, queue)
        .unwrap()
        .commit()
        .unwrap();
    let writer = Writer::reopen(&queue_path, &queue_key, &alice.pin(), &bob.pin(), 60).unwrap();
    let store = Store::open_existing(&inbox_path, *inbox_key).unwrap();
    let exit = || -> ! {
        // Bypass destructors with both stores still open. Only the parent
        // will independently reopen the stores and consider an ACK.
        let bytes = serde_json::to_vec(&(alice.pin(), bob.pin(), &item)).unwrap();
        let sent = timed_io(deadline, move || {
            let mut output = std::io::stderr().lock();
            output.write_all(&bytes)?;
            output.flush()
        });
        if sent.is_none() {
            // A blocked writer may still hold the stderr lock.
            std::process::exit(1);
        }
        std::process::exit(boundary);
    };
    let pending = Inbox::attempt(
        store,
        &writer.mailbox,
        &bob,
        |candidate, store, revision| {
            assert_eq!(revision, 2);
            assert!(candidate.records.is_empty());
            assert!(matches!(&candidate.receive, Receive::Pending(r) if r.body == TEXT && r.wire == item));
            if boundary == MARKED {
                exit();
            }
            let staged = candidate.commit(store, revision).unwrap();
            assert_eq!(staged, 3);
            if boundary == STAGED {
                exit();
            }
            Ok(staged)
        },
    ).unwrap();
    let _ = Inbox::recover(
        &inbox_path,
        &inbox_key,
        &alice.pin(),
        &bob.pin(),
        Evidence::Opened(&pending.expected),
        |candidate, store, revision| {
            assert_eq!(revision, 3);
            assert!(matches!(candidate.receive, Receive::Ready));
            assert_eq!(candidate.commit(store, revision).unwrap(), 4);
            exit();
        },
    );
    panic!("recipient did not reach the intended exit boundary");
}

fn read_reply(output: impl Read + Send + 'static, deadline: Instant) -> Option<Vec<u8>> {
    timed_io(deadline, move || {
        let mut bytes = Vec::new();
        output
            .take(MAX_ENCODED as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

#[test]
fn interruption_reply_requires_eof_before_deadline() {
    // Model a writer retaining the pipe even after the recipient has exited.
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"{}").unwrap();
    let result = timed_io(Instant::now() + TIMEOUT, move || {
        let deadline = Instant::now() + Duration::from_millis(100);
        Ok(read_reply(reader, deadline))
    });
    drop(writer);
    assert_eq!(result, Some(None));
}

#[test]
fn recipient_exits_before_ack() {
    if std::env::var_os(ROLE).is_some() {
        return receive_and_exit();
    }
    for boundary in [MARKED, STAGED, ACCEPTED] {
        let (dir, _) = database();
        let (queue_key, inbox_key) = (secret(), secret());
        let folder = dir.path().file_name().unwrap().to_str().unwrap();
        let args = serde_json::to_vec(&(folder, boundary)).unwrap();
        let (queue_input, inbox_input) = (queue_key.clone(), inbox_key.clone());
        let deadline = Instant::now() + TIMEOUT;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", FILTER])
            .env(ROLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let sent = timed_io(deadline, move || {
            input.write_all(&*queue_input)?;
            input.write_all(&*inbox_input)?;
            input.write_all(&args)
        });
        let reply = read_reply(child.stderr.take().unwrap(), deadline);
        let status = finish_restart(&mut child, deadline).expect("recipient timed out");
        sent.expect("recipient input failed or timed out");
        let bytes = reply.expect("recipient reply failed or timed out");
        assert_eq!(status.code(), Some(boundary));
        assert!(bytes.len() <= MAX_ENCODED);
        let (sender, recipient, item): (Pin, Pin, Envelope) =
            serde_json::from_slice(&bytes).unwrap();
        let writer = Writer::reopen(
            &dir.path().join("queue.sqlite"),
            &queue_key,
            &sender,
            &recipient,
            60,
        )
        .unwrap();
        assert_eq!((writer.revision, writer.mailbox.pending.len()), (1, 1));
        assert!(writer.mailbox.pending[0].envelope == item);
        let path = dir.path().join("inbox.sqlite");
        let read = || {
            let store = Store::open_existing(&path, *inbox_key).unwrap();
            Inbox::read(&store, &sender, &recipient).unwrap()
        };
        if boundary == STAGED {
            let (revision, inbox) = read();
            assert_eq!((revision, inbox.records.len()), (3, 0));
            assert!(
                matches!(inbox.receive, Receive::Pending(r) if r.wire == item && r.body == TEXT)
            );
        }
        for _ in 0..2 {
            let decision = Inbox::reconcile(&path, &inbox_key, &sender, &recipient, Some(&item));
            let (revision, inbox) = read();
            if boundary == MARKED {
                assert_eq!(decision, Err(Failure::NeedsNewSession));
                assert_eq!((revision, inbox.records.len()), (2, 0));
                assert!(matches!(inbox.receive, Receive::Opening(wire) if wire == item));
            } else {
                assert_eq!(decision, Ok(Decision::RetryAck));
                assert_eq!((revision, inbox.records.len()), (4, 1));
                assert!(matches!(inbox.receive, Receive::Ready));
                assert!(inbox.records[0].wire == item && inbox.records[0].body == TEXT);
            }
        }
    }
}
