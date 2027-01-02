//! The pipes carry test control, witness CAS and post-registration results.
//! Ordering requests always go through the configured direct TLS transport.
use super::{DEADLINE, FIRST, INBOUND, SECOND};
use iarsee_direct::Device;
use irc_mls_feasibility::{
    durable,
    membership::{Action, Head, Pin},
    ordering::{Listener, Operator, Transition},
    recovery::{Anchor, Approval, Command, Error, Output, Recovery, Witness},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{self, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tokio::time::timeout;
use zeroize::Zeroizing;

const ROLE: &str = "IARSEE_MLS_ORDERED_RECOVERY_CHILD";
const ARGS: [&str; 2] = ["--exact", "ordered_recovery_survives_worker_loss"];
const EXIT: i32 = 74;
const LIMIT: usize = 512 * 1024;
const MARKER: &[u8] = b"RECOVERY-PIPE-1\n";
const TURN: Duration = Duration::from_millis(40);

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
pub(super) enum Fault {
    None,
    LoseReply,
    BeforeRequest,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Job {
    Sync,
    CatchUp {
        alice: [u8; 32],
        carol: [u8; 32],
        update: Vec<u8>,
        remove: Vec<u8>,
    },
    Send(u64),
    Retry,
    ClearSent,
    Receive(Vec<u8>),
    Inbox([u8; 32]),
    ClearInbox([u8; 32]),
}

impl Job {
    fn review(&self, base: &Head, step: &Transition) -> Approval {
        let Self::CatchUp {
            alice,
            carol,
            update,
            remove,
        } = self
        else {
            return Approval::Reject;
        };
        if step.actor().identity() != b"alice"
            || step.actor().signing_key() != alice
            || base.group_id() != step.group_id()
            || base.epoch() != step.base_epoch()
        {
            return Approval::Reject;
        }
        match (base.revision(), step.action()) {
            (0, Action::SelfUpdated)
                if step.actor() == step.subject() && step.commit() == update.as_slice() =>
            {
                Approval::Accept
            }
            (1, Action::Removed)
                if step.subject().identity() == b"carol"
                    && step.subject().signing_key() == carol
                    && step.commit() == remove.as_slice() =>
            {
                Approval::Accept
            }
            _ => Approval::Reject,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Attempt {
    pub folder: String,
    pub record: Anchor,
    pub query: String,
    pub register: String,
    pub job: Job,
    pub fault: Fault,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Reply {
    Installed,
    Wire(u64, Vec<u8>),
    VerifiedInbox,
    Rejected,
    Unconfirmed,
    Stopped,
}

impl Reply {
    pub(super) fn wire(self, expected: u64) -> Vec<u8> {
        let Self::Wire(id, bytes) = self else {
            panic!("missing registered ciphertext")
        };
        assert_eq!(id, expected);
        bytes
    }
}

#[derive(Serialize, Deserialize)]
enum Event {
    Replace(Box<(Anchor, Anchor)>),
    Staged,
    Paused,
    Finished(Reply),
}

fn write_bytes(out: &mut impl Write, bytes: &[u8]) {
    assert!(bytes.len() <= LIMIT);
    out.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    out.write_all(bytes).unwrap();
    out.flush().unwrap();
}

fn read_bytes(input: &mut impl Read) -> Zeroizing<Vec<u8>> {
    let mut size = [0; 4];
    input.read_exact(&mut size).unwrap();
    let size = u32::from_be_bytes(size) as usize;
    assert!(size <= LIMIT);
    let mut bytes = Zeroizing::new(vec![0; size]);
    input.read_exact(&mut bytes).unwrap();
    bytes
}

fn read<T: DeserializeOwned>(input: &mut impl Read) -> T {
    serde_json::from_slice(&read_bytes(input)).unwrap()
}

fn send(event: Event) {
    let bytes = Zeroizing::new(serde_json::to_vec(&event).unwrap());
    write_bytes(&mut io::stdout().lock(), &bytes);
}

fn permit() {
    let mut byte = [0];
    io::stdin().lock().read_exact(&mut byte).unwrap();
    assert_eq!(byte, [1]);
}

// The local mirror advances only after the supervisor compares the full
// expected anchor and acknowledges retaining the new one.
struct Remote(Anchor);

impl Witness for Remote {
    fn load(&self) -> Result<Anchor, Error> {
        Ok(self.0.clone())
    }
    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error> {
        if &self.0 != expected {
            return Err(Error::Witness);
        }
        send(Event::Replace(Box::new((expected.clone(), next.clone()))));
        permit();
        self.0 = next.clone();
        Ok(())
    }
}

pub(super) fn is_child() -> bool {
    std::env::var_os(ROLE).is_some()
}

fn finish(reply: Reply) -> ! {
    send(Event::Finished(reply));
    process::exit(EXIT)
}

pub(super) async fn execute() -> ! {
    assert!(std::env::args_os().skip(1).eq(ARGS));
    // Bypass libtest's print capture. Separate its banner from framed data.
    {
        let mut out = io::stdout().lock();
        out.write_all(b"\n").unwrap();
        out.write_all(MARKER).unwrap();
        out.flush().unwrap();
    }
    let mut key = Zeroizing::new([0; 32]);
    let (device, attempt) = {
        let mut input = io::stdin().lock();
        input.read_exact(key.as_mut()).unwrap();
        let device = Device::restore(&read_bytes(&mut input)).unwrap();
        (device, read::<Attempt>(&mut input))
    };
    let Attempt {
        folder,
        record,
        query,
        register,
        job,
        fault,
    } = attempt;
    assert!(
        folder.starts_with(".tmp")
            && folder.len() > 4
            && folder[4..].bytes().all(|b| b.is_ascii_alphanumeric())
    );
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    assert!(dir.symlink_metadata().unwrap().is_dir());
    let path = dir.join("bob");
    assert!(path.symlink_metadata().unwrap().is_file());
    for invite in [&query, &register] {
        assert!(iarsee_direct::inspect(invite).unwrap().0.ip().is_loopback());
    }
    let mut witness = Remote(record);
    let recovery = Recovery::open_existing(&path, *key, &device, &mut witness).unwrap();
    let alice;
    let command = match &job {
        Job::Sync | Job::CatchUp { .. } => Command::Sync,
        Job::Send(id) => Command::Send {
            id: *id,
            body: if *id == 1 { FIRST } else { SECOND },
        },
        Job::Retry => Command::Retry(1),
        Job::ClearSent => Command::ClearSent(1),
        Job::Receive(wire) => Command::Receive(wire),
        Job::Inbox(_) => Command::Inbox,
        Job::ClearInbox(key) => {
            alice = Pin::new(b"alice", key).unwrap();
            Command::ClearInbox {
                sender: &alice,
                id: 9,
            }
        }
    };
    let pending = match recovery
        .stage(&query, command, 10, |head, step| job.review(head, step))
        .await
    {
        Ok(pending) => pending,
        Err(Error::Local(durable::Error::Aborted)) => finish(Reply::Rejected),
        Err(Error::Unconfirmed) => finish(Reply::Unconfirmed),
        Err(e) => panic!("unexpected stage failure: {e:?}"),
    };
    send(Event::Staged);
    permit();
    let mut request = Box::pin(pending.register(&register));
    if fault == Fault::LoseReply {
        loop {
            // Retain the very same future, socket and deadline across turns.
            assert!(timeout(TURN, request.as_mut()).await.is_err());
            send(Event::Paused);
            permit();
        }
    }
    assert!(fault == Fault::None);
    match request.await.unwrap() {
        Output::Installed => finish(Reply::Installed),
        Output::Outgoing { id, wire } => finish(Reply::Wire(id, wire.to_vec())),
        Output::Incoming { sender, id, body } => {
            let Job::Inbox(key) = job else {
                panic!("unexpected plaintext")
            };
            assert!(sender.identity() == b"alice" && sender.signing_key() == &key);
            assert!(id == 9 && body.as_slice() == INBOUND);
            finish(Reply::VerifiedInbox)
        }
    }
}

pub(super) struct Child {
    process: process::Child,
    permits: mpsc::Sender<()>,
    events: mpsc::Receiver<Event>,
    reader: Option<thread::JoinHandle<()>>,
}

fn reap(child: &mut process::Child) -> Option<process::ExitStatus> {
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = reap(&mut self.process);
        }
    }
}

impl Child {
    pub(super) fn start(attempt: &Attempt, key: &[u8; 32], device: &Device) -> Self {
        let mut process = process::Command::new(std::env::current_exe().unwrap())
            .args(ARGS)
            .env(ROLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(process.stdout.take().unwrap());
        let (sender, events) = mpsc::sync_channel(1);
        let reader = thread::spawn(move || {
            let mut banner = Vec::new();
            while !banner.ends_with(MARKER) {
                assert!(banner.len() < 4096);
                assert!(
                    stdout
                        .by_ref()
                        .take(4096)
                        .read_until(b'\n', &mut banner)
                        .unwrap()
                        > 0
                );
            }
            while !stdout.fill_buf().unwrap().is_empty() {
                if sender.send(read(&mut stdout)).is_err() {
                    break;
                }
            }
        });
        // Keep the startup transfer off the waiting thread: even a child
        // that never reads its input is covered by the query deadline.
        let mut input = process.stdin.take().unwrap();
        let (permits, commands) = mpsc::channel();
        let key = Zeroizing::new(*key);
        let identity = device.export();
        let setup = Zeroizing::new(serde_json::to_vec(attempt).unwrap());
        thread::spawn(move || {
            input.write_all(key.as_ref()).unwrap();
            write_bytes(&mut input, &identity);
            write_bytes(&mut input, &setup);
            drop((key, identity, setup));
            while commands.recv().is_ok() {
                if input.write_all(&[1]).and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
        });
        Self {
            process,
            permits,
            events,
            reader: Some(reader),
        }
    }

    pub(super) fn proceed(&mut self) {
        self.permits.send(()).unwrap();
    }

    fn next(&mut self, record: &mut Anchor) -> Event {
        for _ in 0..4 {
            match self
                .events
                .recv_timeout(DEADLINE)
                .expect("worker event missing")
            {
                Event::Replace(pair) => {
                    let (expected, next) = *pair;
                    assert!(*record == expected);
                    assert!(next.generation() >= record.generation());
                    *record = next;
                    self.proceed();
                }
                event => return event,
            }
        }
        panic!("too many witness replacements")
    }

    fn check_eof(&mut self) {
        assert!(matches!(
            self.events.recv_timeout(DEADLINE),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        self.reader.take().unwrap().join().unwrap();
    }

    fn exited(&mut self) {
        self.check_eof();
        assert_eq!(reap(&mut self.process).unwrap().code(), Some(EXIT));
    }

    pub(super) fn staged(&mut self, record: &mut Anchor) -> Option<Reply> {
        match self.next(record) {
            Event::Staged => None,
            Event::Finished(reply @ (Reply::Rejected | Reply::Unconfirmed)) => {
                self.exited();
                Some(reply)
            }
            _ => panic!("unexpected output before registration"),
        }
    }

    pub(super) fn completed(&mut self, record: &mut Anchor) -> Reply {
        let Event::Finished(reply) = self.next(record) else {
            panic!("missing result")
        };
        self.exited();
        reply
    }

    pub(super) fn terminate(&mut self) {
        assert!(self.process.try_wait().unwrap().is_none());
        self.process.kill().unwrap();
        assert!(!reap(&mut self.process).unwrap().success());
        self.check_eof();
    }

    pub(super) async fn lose_response(&mut self, listener: Listener, operator: &mut Operator) {
        // Never drive the two TLS futures simultaneously. The child blocks on
        // stdin after each turn. Once serve has flushed the response, kill it
        // without granting the next read. No timing guess about commit order.
        let mut server = std::pin::pin!(listener.serve(operator));
        for _ in 0..64 {
            self.proceed();
            assert!(matches!(
                self.events.recv_timeout(DEADLINE),
                Ok(Event::Paused)
            ));
            if let Ok(sent) = timeout(TURN, server.as_mut()).await {
                sent.unwrap();
                self.terminate();
                return;
            }
        }
        panic!("TLS exchange exceeded turn limit")
    }
}
