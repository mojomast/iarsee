//! Only the mailbox restarts. The parent retains both direct identities, MLS
//! signers/providers (including private KeyPackage state), and each route's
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
    env, fs,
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
const BEGIN: &str = "mailbox service begins\n";
const REFUSED: i32 = 41;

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
        "init" | "health" => vec![role, ".".into()],
        "sender" | "recipient" => vec!["serve".into(), ".".into(), role],
        _ => panic!("unknown service role"),
    };
    // Separate libtest's prefix from the private reply and skip its trailer.
    // A panic, timeout or broken pipe must never count as a service refusal.
    std::io::stdout().write_all(BEGIN.as_bytes()).unwrap();
    let result = crate::service::run(&args).await;
    std::process::exit(if result.is_ok() { 0 } else { REFUSED });
}

struct Process {
    child: Child,
    deadline: Instant,
    output: mpsc::Receiver<Option<String>>,
}

impl Process {
    fn start(dir: &Path, role: &str, keys: &[u8], config: Vec<u8>) -> Self {
        assert!(keys.len() <= 64 && config.len() <= 4096);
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
        let keys = Zeroizing::new(keys.to_vec());
        // Keep blocking pipes off the waiting thread, including early EOF.
        thread::spawn(move || {
            input.write_all(&keys).unwrap();
            input.write_all(&config).unwrap();
            drop(input);
            drop(keys);
            let mut reader = BufReader::new(stdout).take(16 * 1024);
            let mut line = String::new();
            let mut started = false;
            while reader.read_line(&mut line).unwrap() != 0 {
                if !started {
                    started = line.ends_with(BEGIN);
                    line.clear();
                    continue;
                }
                if line.pop() != Some('\n') || tx.send(Some(std::mem::take(&mut line))).is_err() {
                    return;
                }
            }
            if started && reader.limit() > 0 {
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

    fn finish(self) {
        self.expect_exit(0);
    }

    fn expect_exit(mut self, code: i32) {
        assert!(self.read().is_none(), "unexpected service output");
        let status = self
            .wait_until(self.deadline)
            .expect("service did not exit");
        assert_eq!(status.code(), Some(code), "unexpected service exit");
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
    direct: Device,
    mls: mls::Device,
}

impl Endpoint {
    fn new(label: &str) -> Self {
        Self {
            direct: Device::generate().unwrap(),
            mls: mls::Device::new(label),
        }
    }

    fn binding(&self) -> serde_json::Value {
        let card = self.direct.card();
        assert!(fingerprint(&card).unwrap() == self.direct.fingerprint());
        json!({"card": card, "pin": self.mls.pin()})
    }

    fn seal(&self, recipient: &Endpoint, body: &[u8]) -> mls::Envelope {
        let package = recipient.mls.publish().unwrap();
        self.mls
            .seal(&recipient.mls.pin(), &package, 1, body)
            .unwrap()
    }
}

fn route(sender: &Endpoint, recipient: &Endpoint) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1,
        "sender": sender.binding(),
        "recipient": recipient.binding(),
    }))
    .unwrap()
}

struct Service {
    dir: tempfile::TempDir,
    keys: Zeroizing<[u8; 64]>,
    card: String,
    sender: [u8; 32],
}

impl Service {
    fn init(sender: &Endpoint, recipient: &Endpoint) -> Self {
        let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::tempdir_in(scratch).unwrap();
        let mut keys = Zeroizing::new([0; 64]);
        SystemRandom::new().fill(&mut *keys).unwrap();
        assert!(keys[..32] != keys[32..]);
        let init = Process::start(dir.path(), "init", &keys[..], route(sender, recipient));
        let card = init.read().expect("missing service card");
        init.finish();
        fingerprint(&card).expect("invalid service card");
        Self {
            dir,
            keys,
            card,
            sender: sender.direct.fingerprint(),
        }
    }

    fn check_health(&self, pending: usize, bytes: usize) {
        let health = Process::start(self.dir.path(), "health", &self.keys[..], Vec::new());
        let line = health.read().expect("missing diagnostic");
        assert!(line == format!("pending={pending} bytes={bytes}"));
        health.finish();
    }

    fn expect_refusal(&self, role: &str, keys: &[u8], config: Vec<u8>) {
        let dir = self.dir.path();
        let databases = || {
            ["config.sqlite", "mailbox.sqlite"].map(|name| {
                let path = dir.join(name);
                path.try_exists().unwrap().then(|| {
                    let meta = fs::symlink_metadata(&path).unwrap();
                    assert!(meta.is_file() && meta.len() <= 1024 * 1024);
                    fs::read(path).unwrap()
                })
            })
        };
        let before = databases();
        Process::start(dir, role, keys, config).expect_exit(REFUSED);
        assert!(databases() == before, "refusal changed protected storage");
    }

    async fn request(&self, peer: &Endpoint, request: Request) -> Reply {
        let role = if peer.direct.fingerprint() == self.sender {
            "sender"
        } else {
            "recipient"
        };
        let service = Process::start(self.dir.path(), role, &self.keys[..], Vec::new());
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
async fn embedded_operator_checks_registration_before_queue_access_and_resumes_cli_storage() {
    use crate::{Operator, Role, client::Client};
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let dir = service.dir.path();
    let config: &[u8; 32] = service.keys[..32].try_into().unwrap();
    let queue: &[u8; 32] = service.keys[32..].try_into().unwrap();
    let reviewed = route(&sender, &recipient);
    let open = |card: &str, registration: &[u8]| {
        Operator::open_existing(dir, config, queue, card, registration)
    };
    let revision = || {
        iarsee_private_store::Store::open_existing(&dir.join("mailbox.sqlite"), *queue)
            .unwrap()
            .read()
            .unwrap()
            .unwrap()
            .0
    };
    let before = revision();
    assert!(open(&sender.direct.card(), &reviewed).is_err());
    assert!(open(&service.card, &route(&recipient, &sender)).is_err());
    assert!(open(&service.card, &route(&sender, &Endpoint::new("recipient"))).is_err());
    assert!(Operator::open_existing(dir, config, config, &service.card, &reviewed).is_err());
    assert_eq!(revision(), before);
    let mut operator = open(&service.card, &reviewed).unwrap();
    let client = Client::new(&recipient.direct, &service.card).unwrap();
    let cancelled = operator.listen(Role::Recipient).await.unwrap().invitation();
    assert!(client.peek(&cancelled).await.is_err());
    let wire = sender.seal(&recipient, b"survives operator restart");
    let listener = operator.listen(Role::Sender).await.unwrap();
    let invite = listener.invitation();
    let (served, sent) = tokio::join!(
        listener.serve(),
        call(
            &sender.direct,
            &service.card,
            &invite,
            Request::Put(wire.clone())
        )
    );
    served.unwrap();
    assert!(matches!(sent, Ok(Reply::Stored)));
    drop(operator);
    service.check_health(1, wire.size());
    let mut resumed = open(&service.card, &reviewed).unwrap();
    let listener = resumed.listen(Role::Recipient).await.unwrap();
    let invite = listener.invitation();
    let (served, head) = tokio::join!(listener.serve(), client.peek(&invite));
    served.unwrap();
    assert_eq!(head.unwrap().unwrap().id(), wire.id);
    assert_eq!(resumed.health().unwrap().pending, 1);
}

#[tokio::test]
async fn client_checks_pins_before_connecting_and_peek_preserves_the_head() {
    use crate::client::{Client, Health};

    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let wire = sender.seal(&recipient, b"Pending");
    assert!(matches!(
        service.request(&sender, Request::Put(wire.clone())).await,
        Reply::Stored
    ));
    let client = Client::new(&recipient.direct, &service.card).unwrap();
    assert!(Client::new(&recipient.direct, &recipient.direct.card()).is_err());
    let start = || {
        Process::start(
            service.dir.path(),
            "recipient",
            &service.keys[..],
            Vec::new(),
        )
    };
    let listener = start();
    let invite = listener.read().unwrap();
    let wrong_card = sender.direct.card();
    let wrong = Client::new(&recipient.direct, &wrong_card).unwrap();
    assert!(wrong.peek(&invite).await.is_err());
    let other = Client::new(&sender.direct, &service.card).unwrap();
    assert!(other.peek(&invite).await.is_err());
    let pending = client.peek(&invite).await.unwrap().unwrap();
    listener.finish();
    assert_eq!((pending.id(), pending.bytes()), (wire.id, wire.size()));

    let listener = start();
    assert_eq!(
        client.health(&listener.read().unwrap()).await.unwrap(),
        Health {
            pending: 1,
            bytes: wire.size()
        }
    );
    listener.finish();
}

#[tokio::test]
async fn authenticated_empty_view_promotes_a_staged_receipt_once_without_mls_or_ack() {
    use crate::client::{Client, Failure, read_accepted};
    use crate::receipt::{self, Inbox};
    use iarsee_private_store::Store;

    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let dir = tempfile::tempdir_in(service.dir.path().parent().unwrap()).unwrap();
    let path = dir.path().join("inbox");
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    let (from, to) = (sender.mls.pin(), recipient.mls.pin());
    receipt::provision(&path, &key, &from, &to).unwrap();
    let open = || Store::open_existing(&path, *key).unwrap();
    // Model the boundary after authenticated staging and service expiry.
    // No queue mutation, time injection or MLS access during recovery.
    let wire = sender.seal(&recipient, b"staged");
    drop(Inbox::attempt_head(open(), &from, Some(&wire), &recipient.mls, Inbox::commit).unwrap());
    drop(recipient.mls);
    let read = || read_accepted(&path, &key, &from, &to, wire.id);
    assert!(matches!(read(), Err(Failure::Unknown)));
    let client = Client::new(&recipient.direct, &service.card).unwrap();
    assert!(client.observe("invalid").await.is_err());
    let staged = open().read().unwrap().unwrap().0;
    for attempt in 0..3 {
        let listener = Process::start(
            service.dir.path(),
            "recipient",
            &service.keys[..],
            Vec::new(),
        );
        let view = client.observe(&listener.read().unwrap()).await.unwrap();
        listener.finish();
        if attempt == 0 {
            assert!(matches!(
                view.recover(&path, &key, &to, &from),
                Err(Failure::Route)
            ));
            assert_eq!(open().read().unwrap().unwrap().0, staged);
            assert!(matches!(read(), Err(Failure::Unknown)));
        } else {
            assert!(view.recover(&path, &key, &from, &to).unwrap().is_none());
            assert_eq!(open().read().unwrap().unwrap().0, staged + 1);
            assert_eq!(read().unwrap().as_slice(), b"staged");
        }
    }
}

#[tokio::test]
async fn library_reopens_accepted_text_and_recovers_ack_without_mls() {
    use crate::client::{Client, Failure, Recipient, read_accepted};
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let dir = tempfile::tempdir_in(service.dir.path().parent().unwrap()).unwrap();
    let path = dir.path().join("inbox");
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    let from = sender.mls.pin();
    let receiver = Recipient(recipient.mls);
    let to = receiver.pin();
    receiver.provision(&path, &key, &from).unwrap();
    assert_eq!(
        receiver.provision(&path, &key, &from),
        Err(Failure::Conflict)
    );
    let (publication, package) = receiver.publish().unwrap();
    let wire = sender.mls.seal(&to, &package, 1, b"accepted").unwrap();
    assert!(matches!(
        service.request(&sender, Request::Put(wire)).await,
        Reply::Stored
    ));
    let start = || {
        Process::start(
            service.dir.path(),
            "recipient",
            &service.keys[..],
            Vec::new(),
        )
    };
    let client = Client::new(&recipient.direct, &service.card).unwrap();
    let listener = start();
    let pending = client
        .peek(&listener.read().unwrap())
        .await
        .unwrap()
        .unwrap();
    listener.finish();
    let withheld = pending
        .accept(&path, &key, &from, &to, &publication)
        .unwrap();
    drop(publication);
    assert!(matches!(
        read_accepted(&path, &key, &to, &from, 1),
        Err(Failure::Route)
    ));
    assert_eq!(
        read_accepted(&path, &key, &from, &to, 1)
            .unwrap()
            .as_slice(),
        b"accepted"
    );
    // Re-fetch the pending envelope. The original authority is never used.
    let _ = withheld;
    let listener = start();
    let pending = client
        .peek(&listener.read().unwrap())
        .await
        .unwrap()
        .unwrap();
    listener.finish();
    let recovered = pending.recover(&path, &key, &from, &to).unwrap().unwrap();
    let listener = start();
    recovered.send(&listener.read().unwrap()).await.unwrap();
    listener.finish();
    service.check_health(0, 0);
}

#[tokio::test]
async fn delivery_across_one_shot_service_restarts() {
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let body = b"See you tomorrow";
    let wire = sender.seal(&recipient, body);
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
    assert!(recipient.mls.open(&sender.mls.pin(), &head).unwrap() == body);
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

#[tokio::test]
async fn reversed_one_way_services_ack_independently_across_restarts() {
    let alice = Endpoint::new("Alice");
    let bob = Endpoint::new("Bob");
    let outbound = Service::init(&alice, &bob);
    let inbound = Service::init(&bob, &alice);
    assert!(fingerprint(&outbound.card).unwrap() != fingerprint(&inbound.card).unwrap());

    // Both queues have a live ID 1 before either recipient acknowledges it.
    let question = b"Meet at noon?";
    let answer = b"See you then";
    let forward = alice.seal(&bob, question);
    let reverse = bob.seal(&alice, answer);
    assert_eq!(forward.id, reverse.id);
    let routes = [
        (&outbound, &alice, &bob, &forward, &question[..]),
        (&inbound, &bob, &alice, &reverse, &answer[..]),
    ];
    for (service, sender, recipient, wire, _) in routes {
        assert!(matches!(
            service.request(recipient, Request::Put(wire.clone())).await,
            Reply::Rejected
        ));
        assert!(matches!(
            service.request(sender, Request::Put(wire.clone())).await,
            Reply::Stored
        ));
        assert!(matches!(
            service.request(sender, Request::Peek).await,
            Reply::Rejected
        ));
        assert!(matches!(
            service.request(sender, Request::Ack(wire.id)).await,
            Reply::Rejected
        ));
        service.check_health(1, wire.size());
    }

    for (service, sender, recipient, wire, body) in routes {
        let Reply::Head(Some(head)) = service.request(recipient, Request::Peek).await else {
            panic!("missing pending envelope on independent route");
        };
        assert!(&head == wire);
        assert!(recipient.mls.open(&sender.mls.pin(), &head).unwrap() == body);
        assert!(matches!(
            service.request(recipient, Request::Ack(head.id)).await,
            Reply::Acknowledged
        ));
        // Each check starts a fresh process. A cleared head alone would not
        // establish that the acknowledged ID remains retired.
        service.check_health(0, 0);
        assert!(matches!(
            service.request(sender, Request::Put(wire.clone())).await,
            Reply::Rejected
        ));
        assert!(matches!(
            service.request(recipient, Request::Peek).await,
            Reply::Head(None)
        ));
    }
}

#[tokio::test]
async fn reinit_and_missing_or_changed_keys_preserve_pending_delivery() {
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    service.check_health(0, 0);
    let body = b"Pending across restarts";
    let wire = sender.seal(&recipient, body);
    assert!(matches!(
        service.request(&sender, Request::Put(wire.clone())).await,
        Reply::Stored
    ));
    service.check_health(1, wire.size());

    // Neither a retry nor a valid replacement route may publish a card.
    let keys = &service.keys[..];
    service.expect_refusal("init", keys, route(&sender, &recipient));
    service.expect_refusal("init", keys, route(&recipient, &sender));
    for len in [0, 32, 63] {
        service.expect_refusal("health", &keys[..len], Vec::new());
    }
    service.expect_refusal("sender", &keys[..32], Vec::new());
    for offset in [0, 32] {
        let mut changed = service.keys.clone();
        changed[offset] ^= 1;
        service.expect_refusal("health", &changed[..], Vec::new());
        service.expect_refusal("recipient", &changed[..], Vec::new());
    }

    service.check_health(1, wire.size());
    let Reply::Head(Some(head)) = service.request(&recipient, Request::Peek).await else {
        panic!("pending envelope lost across failed restarts");
    };
    assert!(head == wire);
    assert!(recipient.mls.open(&sender.mls.pin(), &head).unwrap() == body);
    assert!(matches!(
        service.request(&recipient, Request::Ack(head.id)).await,
        Reply::Acknowledged
    ));
    service.check_health(0, 0);
}

#[test]
fn restarts_never_complete_or_replace_partial_provisioning() {
    let sender = Endpoint::new("sender");
    let recipient = Endpoint::new("recipient");
    let service = Service::init(&sender, &recipient);
    let keys = &service.keys[..];
    let check_partial = || {
        service.expect_refusal("init", keys, route(&sender, &recipient));
        service.expect_refusal("health", keys, Vec::new());
        service.expect_refusal("sender", keys, Vec::new());
    };

    // Recreate interrupted states between child runs, without racing a kill.
    // Neither surviving database alone permits a fresh initialization.
    let dir = service.dir.path();
    let config = dir.join("config.sqlite");
    let queue = dir.join("mailbox.sqlite");
    let saved = dir.join("saved");
    fs::rename(&config, &saved).unwrap();
    check_partial();
    fs::rename(&saved, &config).unwrap();
    fs::rename(&queue, &saved).unwrap();
    check_partial();

    // Config committed, queue only reserved, then authenticated at revision
    // zero. Neither boundary has a committed mailbox checkpoint.
    drop(fs::File::create_new(&queue).unwrap());
    check_partial();
    drop(iarsee_private_store::Store::open(&queue, keys[32..].try_into().unwrap()).unwrap());
    check_partial();

    fs::remove_file(&queue).unwrap();
    fs::rename(&saved, &queue).unwrap();
    service.check_health(0, 0);
}

#[tokio::test]
async fn public_sender_retries_one_sealed_delivery_until_recipient_ack() {
    use crate::client::{Client, Failure, PutStatus, Recipient, Sender, read_accepted};

    let alice = Device::generate().unwrap();
    let bob = Device::generate().unwrap();
    let sender = Sender::generate("Alice").unwrap();
    let recipient = Recipient::generate("Bob").unwrap();
    let from = sender.pin();
    let to = recipient.pin();
    let register = |card: &str, pin| crate::registration(&alice.card(), from.clone(), card, pin);
    assert!(register(&alice.card(), to.clone()).is_err());
    assert!(register(&bob.card(), from.clone()).is_err());
    assert!(register("invalid", to.clone()).is_err());
    assert!(register(&"x".repeat(16_385), to.clone()).is_err());
    let config = register(&bob.card(), to.clone()).unwrap();
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(&scratch).unwrap();
    let mut keys = Zeroizing::new([0; 64]);
    SystemRandom::new().fill(&mut *keys).unwrap();
    let init = Process::start(dir.path(), "init", &keys[..], config);
    let card = init.read().expect("missing service card");
    init.finish();
    let service = Service {
        dir,
        keys,
        card,
        sender: alice.fingerprint(),
    };
    let start = |role| Process::start(service.dir.path(), role, &service.keys[..], Vec::new());
    let send = Client::new(&alice, &service.card).unwrap();
    let receive = Client::new(&bob, &service.card).unwrap();

    // The application's inbox and key stay outside the service directory.
    let app = tempfile::tempdir_in(&scratch).unwrap();
    let inbox = app.path().join("inbox");
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    recipient.provision(&inbox, &key, &from).unwrap();
    let (publication, package) = recipient.publish().unwrap();
    let body = b"One sealed delivery";
    let sealed = sender.seal(&send, &to, &package, 42, body).unwrap();
    assert_eq!(sealed.id(), 42);
    assert!(sealed.bytes() > body.len());

    let listener = start("sender");
    assert!(matches!(
        sealed.put(&listener.read().unwrap()).await,
        Ok(PutStatus::Stored)
    ));
    listener.finish();
    let listener = start("sender");
    assert!(matches!(
        sealed.put(&listener.read().unwrap()).await,
        Ok(PutStatus::AlreadyPending)
    ));
    listener.finish();
    service.check_health(1, sealed.bytes());

    let listener = start("recipient");
    let pending = receive
        .peek(&listener.read().unwrap())
        .await
        .unwrap()
        .unwrap();
    listener.finish();
    assert_eq!(pending.id(), sealed.id());
    assert_eq!(pending.bytes(), sealed.bytes());
    let read = || read_accepted(&inbox, &key, &from, &to, sealed.id());
    assert!(matches!(read(), Err(Failure::Unknown)));
    let ack = pending
        .accept(&inbox, &key, &from, &to, &publication)
        .unwrap();
    drop(publication);
    assert_eq!(read().unwrap().as_slice(), body);
    service.check_health(1, sealed.bytes());

    let listener = start("recipient");
    ack.send(&listener.read().unwrap()).await.unwrap();
    listener.finish();
    service.check_health(0, 0);
    let listener = start("sender");
    assert!(matches!(
        sealed.put(&listener.read().unwrap()).await,
        Err("Mailbox operation refused.")
    ));
    listener.finish();
    let listener = start("recipient");
    let head = receive.peek(&listener.read().unwrap()).await.unwrap();
    assert!(head.is_none());
    listener.finish();
    assert_eq!(read().unwrap().as_slice(), body);
}
