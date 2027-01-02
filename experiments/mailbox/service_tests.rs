//! Only the mailbox restarts. The parent retains both direct identities, MLS
//! signers/providers (including the recipient's private KeyPackage state), the
//! expected envelope, service card and two storage keys. No endpoint recovery
//! or durable recipient inbox is simulated here.
use crate::{
    mls,
    transport::{Reply, Request, call},
};
use iarsee_direct::{Device, fingerprint, inspect};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const ROLE: &str = "IARSEE_MAILBOX_TEST_SERVICE";
const ARGS: [&str; 3] = ["--exact", "service_tests::service_child", "--nocapture"];

#[tokio::test]
async fn service_child() {
    let Ok(role) = env::var(ROLE) else { return };
    assert!(env::args_os().skip(1).eq(ARGS));
    let dir = env::current_dir().unwrap();
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    assert_eq!(dir.parent(), Some(scratch.as_path()));
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".tmp")
    );
    let args = match role.as_str() {
        "init" => vec!["init".into(), ".".into()],
        "sender" | "recipient" => vec!["serve".into(), ".".into(), role],
        _ => panic!("unknown service role"),
    };
    crate::service::run(&args).await.unwrap();
}

struct Process {
    child: Child,
    deadline: Instant,
    output: mpsc::Receiver<Option<String>>,
}

impl Process {
    fn start(dir: &Path, role: &str, keys: &[u8; 64], config: Vec<u8>) -> Self {
        let (tx, output) = mpsc::sync_channel(1);
        let mut process = Self {
            child: Command::new(env::current_exe().unwrap())
                .args(ARGS)
                .env(ROLE, role)
                .current_dir(dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
            deadline: Instant::now() + Duration::from_secs(30),
            output,
        };
        let mut input = process.child.stdin.take().unwrap();
        let stdout = process.child.stdout.take().unwrap();
        let keys = Zeroizing::new(*keys);
        // Keep blocking pipes off the waiting thread. libtest can put its
        // "test ... " prefix on the same line as the card or invitation.
        thread::spawn(move || {
            input.write_all(&*keys).unwrap();
            input.write_all(&config).unwrap();
            drop(input);
            let mut reader = BufReader::new(stdout).take(16 * 1024);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() != 0 {
                if let Some(start) = line.find("iarsee-") {
                    let value = line[start..].trim_end().to_owned();
                    if tx.send(Some(value)).is_err() {
                        return;
                    }
                }
                line.clear();
            }
            if reader.limit() > 0 {
                let _ = tx.send(None);
            }
        });
        process
    }

    fn read(&self) -> Option<String> {
        self.output
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
            .expect("service pipe failed, exceeded output limit or timed out")
    }

    fn wait_until(&mut self, deadline: Instant) -> Option<ExitStatus> {
        loop {
            if let Some(status) = self.child.try_wait().ok()? {
                return Some(status);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            thread::sleep(left.min(Duration::from_millis(10)));
        }
    }

    fn finish(mut self) {
        assert!(self.read().is_none(), "unexpected second service output");
        let status = self
            .wait_until(self.deadline)
            .expect("service did not exit");
        assert!(status.success(), "service failed: {status}");
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Also terminate a listener if validation or the TLS call panics.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.wait_until(Instant::now() + Duration::from_secs(2));
        }
    }
}

struct Endpoint {
    role: &'static str,
    direct: Device,
    mls: mls::Device,
}

impl Endpoint {
    fn new(role: &'static str) -> Self {
        Self {
            role,
            direct: Device::generate().unwrap(),
            mls: mls::Device::new(role),
        }
    }

    fn binding(&self) -> serde_json::Value {
        let card = self.direct.card();
        assert!(fingerprint(&card).unwrap() == self.direct.fingerprint());
        json!({"card": card, "pin": self.mls.pin()})
    }
}

struct Service {
    dir: tempfile::TempDir,
    keys: Zeroizing<[u8; 64]>,
    card: String,
}

impl Service {
    fn init(sender: &Endpoint, recipient: &Endpoint) -> Self {
        let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        std::fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::tempdir_in(scratch).unwrap();
        let mut keys = Zeroizing::new([0; 64]);
        SystemRandom::new().fill(&mut *keys).unwrap();
        assert!(keys[..32] != keys[32..]);
        let config = serde_json::to_vec(&json!({
            "version": 1,
            "sender": sender.binding(),
            "recipient": recipient.binding(),
        }))
        .unwrap();
        assert!(config.len() <= 4096);
        let init = Process::start(dir.path(), "init", &keys, config);
        let card = init.read().expect("missing service card");
        init.finish();
        fingerprint(&card).expect("invalid service card");
        Self { dir, keys, card }
    }

    async fn request(&self, peer: &Endpoint, request: Request) -> Reply {
        let service = Process::start(self.dir.path(), peer.role, &self.keys, Vec::new());
        let invitation = service.read().expect("missing invitation");
        let (addr, host, guest) = inspect(&invitation).unwrap();
        assert!(addr.ip().is_loopback());
        assert!(host == fingerprint(&self.card).unwrap());
        assert!(guest == peer.direct.fingerprint());
        let reply = call(&peer.direct, &self.card, &invitation, request)
            .await
            .unwrap();
        service.finish();
        reply
    }
}

#[tokio::test]
async fn delivery_across_one_shot_service_restarts() {
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let package = recipient.mls.publish().unwrap();
    let body = b"See you tomorrow";
    let wire = sender
        .mls
        .seal(&recipient.mls.pin(), &package, 1, body)
        .unwrap();
    let send = |request| service.request(&sender, request);
    let receive = |request| service.request(&recipient, request);

    assert!(matches!(
        receive(Request::Put(wire.clone())).await,
        Reply::Rejected
    ));
    assert!(matches!(
        send(Request::Put(wire.clone())).await,
        Reply::Stored
    ));
    assert!(matches!(
        send(Request::Put(wire.clone())).await,
        Reply::AlreadyPending
    ));
    assert!(matches!(send(Request::Peek).await, Reply::Rejected));
    assert!(matches!(send(Request::Ack(wire.id)).await, Reply::Rejected));
    assert!(matches!(
        receive(Request::Health).await,
        Reply::Health { pending: 1, bytes } if bytes == wire.size()
    ));

    let Reply::Head(Some(head)) = receive(Request::Peek).await else {
        panic!("missing pending envelope");
    };
    assert!(head == wire);
    assert_eq!(recipient.mls.open(&sender.mls.pin(), &head).unwrap(), body);
    // The first ACK was never sent. Confirm the exact head without opening twice.
    assert!(matches!(
        receive(Request::Peek).await,
        Reply::Head(Some(retry)) if retry == head
    ));
    assert!(matches!(
        receive(Request::Ack(head.id)).await,
        Reply::Acknowledged
    ));
    assert!(matches!(send(Request::Put(wire)).await, Reply::Rejected));
    assert!(matches!(receive(Request::Peek).await, Reply::Head(None)));
}
