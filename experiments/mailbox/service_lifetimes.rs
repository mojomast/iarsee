//! Sequential clients. The supervisor registers public bindings and starts
//! a separate one-shot service for every operation. Only services open queues.
use super::*;
use crate::transport::{Reply, Request, call};
use iarsee_direct::{Device as Tls, fingerprint, inspect};
use std::io::{self, BufRead, BufReader, PipeWriter};
use std::process::Child;
use tempfile::TempDir;

const CLIENT: &str = "queue::checkpoint::inbox::lifetimes::service_lifetimes::registered_client";
const SERVICE: &str = "service_tests::service_child";
const ROLE: &str = "IARSEE_MAILBOX_REGISTERED_CLIENT";
const RECOVER_REPLY: u8 = 52;
const DISCARD_ACK_RESULT: u8 = 53;
const CHECK_GONE: u8 = 54;
const LIMIT: u64 = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    card: String,
    pin: Pin,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    alice: Binding,
    bob: Binding,
    outbound: String,
    inbound: String,
}

fn register(dir: &Path, key: &Key, pin: Pin) -> Tls {
    let tls = Tls::generate().unwrap();
    let mut store = Store::open(&dir.join("tls.sqlite"), *key).unwrap();
    assert_eq!(store.commit(0, &tls.export()).unwrap(), 1);
    let card = tls.card();
    assert!(fingerprint(&card).unwrap() == tls.fingerprint());
    // Dedicated private output pipe. No exports, packages or messages.
    let mut output = io::stderr().lock();
    serde_json::to_writer(&mut output, &Binding { card, pin }).unwrap();
    output.write_all(b"\n").unwrap();
    output.flush().unwrap();
    tls
}

fn reload_tls(dir: &Path, key: &Key, binding: &Binding) -> Tls {
    let store = Store::open_existing(&dir.join("tls.sqlite"), *key).unwrap();
    let (revision, bytes) = store.read().unwrap().unwrap();
    let bytes = Zeroizing::new(bytes);
    assert_eq!(revision, 1);
    let tls = Tls::restore(&bytes).unwrap();
    assert!(tls.card() == binding.card);
    assert!(tls.fingerprint() == fingerprint(&binding.card).unwrap());
    tls
}

fn read_json<T: serde::de::DeserializeOwned>(input: &mut impl BufRead) -> T {
    let mut line = String::new();
    input.take(LIMIT).read_line(&mut line).unwrap();
    assert!(line.ends_with('\n'));
    serde_json::from_str(&line).expect("invalid registration")
}

// libtest may prefix the card or invitation with its test name on the same line.
fn service_line(input: &mut impl BufRead) -> String {
    let mut bounded = input.take(LIMIT);
    let mut line = String::new();
    loop {
        bounded.read_line(&mut line).unwrap();
        assert!(line.ends_with('\n'), "missing or oversized service output");
        if let Some(start) = line.find("iarsee-") {
            return line[start..].trim_end().to_owned();
        }
        line.clear();
    }
}

struct Client {
    tls: Tls,
    input: BufReader<io::Stdin>,
}

fn verify_receipt(
    dir: &Path,
    history: &Key,
    sender: &Binding,
    recipient: &Binding,
    head: &Envelope,
    body: &[u8],
) {
    let store = Store::open_existing(&dir.join("inbox.sqlite"), *history).unwrap();
    let (revision, saved) = Inbox::read(&store, &sender.pin, &recipient.pin).unwrap();
    assert_eq!((revision, saved.records.len()), (4, 1));
    assert!(matches!(saved.receive, Receive::Ready));
    assert!(&saved.records[0].wire == head && saved.records[0].body == body);
}

impl Client {
    async fn request(&mut self, service: &str, request: Request) -> Reply {
        let invite = service_line(&mut self.input);
        let (addr, host, guest) = inspect(&invite).unwrap();
        assert!(addr.ip().is_loopback());
        assert!(host == fingerprint(service).unwrap());
        assert!(guest == self.tls.fingerprint());
        call(&self.tls, service, &invite, request).await.unwrap()
    }

    async fn send(
        &mut self,
        service: &str,
        device: &Device,
        target: &Binding,
        offer: (&Path, &Key),
        body: &[u8],
    ) {
        let (pin, package): (Pin, Vec<u8>) = trusted(&offer.0.join("offer.sqlite"), offer.1);
        assert!(pin == target.pin);
        let wire = device.seal(&target.pin, &package, 1, body).unwrap();
        assert!(matches!(
            self.request(service, Request::Put(wire)).await,
            Reply::Stored
        ));
    }

    async fn accept(
        &mut self,
        service: &str,
        dir: &Path,
        keys: (&Key, &Key),
        sender: &Binding,
        recipient: &Binding,
        body: &[u8],
    ) -> (Device, AckRequest) {
        let Reply::Head(Some(head)) = self.request(service, Request::Peek).await else {
            panic!("missing service head");
        };
        assert_eq!(head.id, 1);
        let (private, history) = keys;
        let path = dir.join("inbox.sqlite");
        let checkpoint = dir.join("publication.sqlite");
        let device = restore(&checkpoint, private, &recipient.pin).unwrap();
        assert!(device.pin() == recipient.pin);
        let spent = Store::open_existing(&checkpoint, *private).unwrap();
        let (revision, marker) = spent.read().unwrap().unwrap();
        assert!(revision == 2 && marker == b"spent");
        drop(spent);
        initialize_route(&path, history, &sender.pin, &recipient.pin);
        let store = Store::open_existing(&path, *history).unwrap();
        let ack = Inbox::attempt_head(store, &sender.pin, Some(&head), &device, Inbox::commit)
            .unwrap()
            .confirm(&path, history)
            .unwrap();
        assert!(ack.0 == head);
        verify_receipt(dir, history, sender, recipient, &head, body);
        (device, ack)
    }

    async fn acknowledge(&mut self, service: &str, ack: &AckRequest) {
        assert!(matches!(
            self.request(service, Request::Ack(ack.0.id)).await,
            Reply::Acknowledged
        ));
        assert!(matches!(
            self.request(service, Request::Peek).await,
            Reply::Head(None)
        ));
    }

    // This phase has no publication key or MLS device. Only a matching,
    // already accepted receipt can authorize the explicitly requested ACK.
    async fn recover_reply(&mut self, dir: &Path, history: &Key, route: &Registration) {
        let Reply::Head(Some(head)) = self.request(&route.inbound, Request::Peek).await else {
            panic!("lost ACK must leave the reply pending");
        };
        assert_eq!(head.id, 1);
        let path = dir.join("inbox.sqlite");
        let from = &route.bob;
        let to = &route.alice;
        verify_receipt(dir, history, from, to, &head, REPLY);
        assert_eq!(
            Inbox::reconcile(&path, history, &to.pin, &from.pin, Some(&head)),
            Err(Failure::Route)
        );
        assert_eq!(
            Inbox::reconcile(&path, history, &from.pin, &to.pin, Some(&head)),
            Ok(Decision::RetryAck)
        );
        let ack = AckRequest(head);
        self.acknowledge(&route.inbound, &ack).await;
        verify_receipt(dir, history, from, to, &ack.0, REPLY);
        assert_eq!(
            Inbox::reconcile(&path, history, &from.pin, &to.pin, None),
            Ok(Decision::Gone)
        );
    }
}

#[tokio::test]
async fn registered_client() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    assert!(
        std::env::args_os()
            .skip(1)
            .eq(["--exact", CLIENT, "--nocapture"])
    );
    let root = std::env::current_dir().unwrap();
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    assert_eq!(root.parent(), Some(scratch.as_path()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".tmp")
    );
    let alice = root.join("alice");
    let bob = root.join("bob");
    let role = role.parse::<u8>().unwrap();
    let count = match role {
        RECOVER_REPLY | CHECK_GONE => 2,
        PUBLISH | READ_REPLY | LOSE_ACK | DISCARD_ACK_RESULT => 3,
        REQUEST | ANSWER => 4,
        _ => panic!("unexpected client phase"),
    };
    let mut input = BufReader::new(io::stdin());
    let mut keys = Zeroizing::new(vec![[0; 32]; count]);
    for key in keys.iter_mut() {
        input.read_exact(key).unwrap();
    }
    match (role, keys.as_slice()) {
        (PUBLISH, [tls, private, public]) => {
            std::fs::create_dir(&bob).unwrap();
            let mut store = Store::open(&bob.join("publication.sqlite"), *private).unwrap();
            let offer = Device::publish_once(&mut store);
            provision(&bob.join("offer.sqlite"), public, &offer);
            register(&bob, tls, offer.0);
        }
        (REQUEST, [tls, private, public, peer]) => {
            std::fs::create_dir(&alice).unwrap();
            let device = Device::new("alice");
            let tls = register(&alice, tls, device.pin());
            let route: Registration = read_json(&mut input);
            assert!(route.alice.card == tls.card() && route.alice.pin == device.pin());
            let mut client = Client { tls, input };
            client
                .send(&route.outbound, &device, &route.bob, (&bob, peer), TEXT)
                .await;
            let mut store = Store::open(&alice.join("publication.sqlite"), *private).unwrap();
            let offer = device.publish_fresh(&mut store);
            assert!(offer.0 == route.alice.pin);
            provision(&alice.join("offer.sqlite"), public, &offer);
            input = client.input;
        }
        (ANSWER, [tls, private, history, peer]) => {
            let route: Registration = read_json(&mut input);
            let tls = reload_tls(&bob, tls, &route.bob);
            let mut client = Client { tls, input };
            let (device, ack) = client
                .accept(
                    &route.outbound,
                    &bob,
                    (private, history),
                    &route.alice,
                    &route.bob,
                    TEXT,
                )
                .await;
            client.acknowledge(&route.outbound, &ack).await;
            verify_receipt(&bob, history, &route.alice, &route.bob, &ack.0, TEXT);
            client
                .send(&route.inbound, &device, &route.alice, (&alice, peer), REPLY)
                .await;
            input = client.input;
        }
        (READ_REPLY | LOSE_ACK | DISCARD_ACK_RESULT, [tls, private, history]) => {
            let route: Registration = read_json(&mut input);
            let tls = reload_tls(&alice, tls, &route.alice);
            let mut client = Client { tls, input };
            let (_, ack) = client
                .accept(
                    &route.inbound,
                    &alice,
                    (private, history),
                    &route.bob,
                    &route.alice,
                    REPLY,
                )
                .await;
            if role == READ_REPLY {
                client.acknowledge(&route.inbound, &ack).await;
                verify_receipt(&alice, history, &route.bob, &route.alice, &ack.0, REPLY);
            } else if role == DISCARD_ACK_RESULT {
                // The transport completes, but no result survives this client.
                let _ = client.request(&route.inbound, Request::Ack(ack.0.id)).await;
            }
            // LOSE_ACK discards the confirmed request before submission.
            input = client.input;
        }
        (RECOVER_REPLY, [tls, history]) => {
            let route: Registration = read_json(&mut input);
            let tls = reload_tls(&alice, tls, &route.alice);
            let mut client = Client { tls, input };
            client.recover_reply(&alice, history, &route).await;
            input = client.input;
        }
        (CHECK_GONE, [tls, history]) => {
            let route: Registration = read_json(&mut input);
            let tls = reload_tls(&alice, tls, &route.alice);
            let mut client = Client { tls, input };
            let Reply::Head(None) = client.request(&route.inbound, Request::Peek).await else {
                panic!("expected a drained reply queue");
            };
            // Absence alone cannot distinguish a committed ACK from expiry.
            // Require the durable local receipt and never send a second ACK.
            let path = alice.join("inbox.sqlite");
            let from = &route.bob.pin;
            let to = &route.alice.pin;
            assert_eq!(
                Inbox::reconcile(&path, history, from, to, None),
                Ok(Decision::Gone)
            );
            let store = Store::open_existing(&path, *history).unwrap();
            let (revision, saved) = Inbox::read(&store, from, to).unwrap();
            assert_eq!((revision, saved.records.len()), (4, 1));
            assert!(matches!(saved.receive, Receive::Ready));
            assert_eq!(saved.records[0].wire.id, 1);
            assert!(saved.records[0].body == REPLY);
            input = client.input;
        }
        _ => unreachable!(),
    }
    // Let the final service flush its libtest trailer before closing the pipe.
    let mut trailer = String::new();
    input.take(LIMIT).read_to_string(&mut trailer).unwrap();
    assert!(trailer.len() < LIMIT as usize && !trailer.contains("iarsee-"));
    drop(keys);
    std::process::exit(i32::from(role));
}

struct Process(Child);

impl Process {
    fn finish(&mut self, deadline: Instant, code: u8) {
        let status = finish_restart(&mut self.0, deadline).expect("child timeout");
        assert_eq!(status.code(), Some(i32::from(code)));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = finish_restart(&mut self.0, Instant::now());
        }
    }
}

struct Service {
    dir: TempDir,
    config: Zeroizing<Key>,
    queue: Zeroizing<Key>,
}

impl Service {
    fn start(&self, role: &str, config: &[u8], output: Stdio, deadline: Instant) -> Process {
        let mut child = Process(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", SERVICE, "--nocapture"])
                .env("IARSEE_MAILBOX_TEST_SERVICE", role)
                .current_dir(self.dir.path())
                .stdin(Stdio::piped())
                .stdout(output)
                .spawn()
                .unwrap(),
        );
        let mut pipe = child.0.stdin.take().unwrap();
        let mut bytes = Zeroizing::new(Vec::new());
        bytes.extend_from_slice(&*self.config);
        bytes.extend_from_slice(&*self.queue);
        bytes.extend_from_slice(config);
        timed_io(deadline, move || pipe.write_all(&bytes)).expect("service input timeout");
        child
    }

    fn init(sender: &Binding, recipient: &Binding, deadline: Instant) -> (Self, String) {
        let service = Self {
            dir: database().0,
            config: secret(),
            queue: secret(),
        };
        let config = serde_json::to_vec(&serde_json::json!({
            "version": 1, "sender": sender, "recipient": recipient
        }))
        .unwrap();
        let mut child = service.start("init", &config, Stdio::piped(), deadline);
        let output = child.0.stdout.take().unwrap();
        let card = timed_io(deadline, move || {
            let mut reader = BufReader::new(output);
            let card = service_line(&mut reader);
            let mut tail = String::new();
            reader.take(LIMIT).read_to_string(&mut tail)?;
            assert!(tail.len() < LIMIT as usize && !tail.contains("iarsee-"));
            Ok(card)
        })
        .expect("service registration timeout");
        child.finish(deadline, 0);
        fingerprint(&card).unwrap();
        (service, card)
    }
}

struct Phase {
    child: Process,
    stream: PipeWriter,
    deadline: Instant,
    role: u8,
}

impl Phase {
    fn start(dir: &Path, role: u8, keys: &[&Key]) -> Self {
        let (reader, stream) = io::pipe().unwrap();
        let child = Process(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CLIENT, "--nocapture"])
                .env(ROLE, role.to_string())
                .current_dir(dir)
                .stdin(reader)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let phase = Self {
            child,
            stream,
            deadline: Instant::now() + TIMEOUT * 3,
            role,
        };
        let mut bytes = Zeroizing::new(Vec::new());
        for key in keys {
            bytes.extend_from_slice(*key);
        }
        phase.write(bytes);
        phase
    }

    fn write(&self, bytes: Zeroizing<Vec<u8>>) {
        let mut pipe = self.stream.try_clone().unwrap();
        timed_io(self.deadline, move || pipe.write_all(&bytes)).expect("client input timeout");
    }

    fn binding(&mut self) -> Binding {
        let output = self.child.0.stderr.take().unwrap();
        let binding: Binding = timed_io(self.deadline, move || {
            Ok(read_json(&mut BufReader::new(output)))
        })
        .expect("client registration timeout");
        fingerprint(&binding.card).unwrap();
        binding
    }

    fn route(&self, registration: &Registration) {
        let mut bytes = Zeroizing::new(serde_json::to_vec(registration).unwrap());
        bytes.push(b'\n');
        self.write(bytes);
    }

    fn serve(&self, service: &Service, role: &str) {
        // Send the invitation straight to the client. The supervisor never
        // receives a nonce or a TLS/MLS payload, and clients get no queue keys.
        let output = self.stream.try_clone().unwrap().into();
        let deadline = self.deadline.min(Instant::now() + TIMEOUT);
        service
            .start(role, &[], output, deadline)
            .finish(deadline, 0);
    }

    fn deliver(&self, service: &Service) {
        // Peek, ACK after durable confirmation, then Peek in a fresh service.
        for _ in 0..3 {
            self.serve(service, "recipient");
        }
    }

    fn finish(mut self) {
        drop(self.stream);
        self.child.finish(self.deadline, self.role);
    }
}

struct ClientKeys {
    tls: Zeroizing<Key>,
    publication: Zeroizing<Key>,
    offer: Zeroizing<Key>,
    inbox: Zeroizing<Key>,
}

impl ClientKeys {
    fn new() -> Self {
        Self {
            tls: secret(),
            publication: secret(),
            offer: secret(),
            inbox: secret(),
        }
    }
}

#[test]
fn nonoverlapping_clients_exchange_through_registered_services() {
    exchange_through_services(READ_REPLY);
}

#[test]
fn nonoverlapping_clients_recover_lost_reply_ack_through_registered_service() {
    exchange_through_services(LOSE_ACK);
}

#[test]
fn nonoverlapping_clients_recheck_after_discarding_service_ack_result() {
    exchange_through_services(DISCARD_ACK_RESULT);
}

fn exchange_through_services(reply_phase: u8) {
    let (root, _) = database();
    let dir = root.path();
    let a = ClientKeys::new();
    let b = ClientKeys::new();

    let mut publish = Phase::start(dir, PUBLISH, &[&b.tls, &b.publication, &b.offer]);
    let bob = publish.binding();
    publish.finish();

    let mut request = Phase::start(dir, REQUEST, &[&a.tls, &a.publication, &a.offer, &b.offer]);
    let alice = request.binding();
    assert!(alice.pin.signing_key() != bob.pin.signing_key());
    assert!(fingerprint(&alice.card).unwrap() != fingerprint(&bob.card).unwrap());
    let (forward, outbound) = Service::init(&alice, &bob, request.deadline);
    let (reverse, inbound) = Service::init(&bob, &alice, request.deadline);
    assert!(fingerprint(&outbound).unwrap() != fingerprint(&inbound).unwrap());
    let registration = Registration {
        alice,
        bob,
        outbound,
        inbound,
    };
    request.route(&registration);
    request.serve(&forward, "sender");
    request.finish();

    let answer = Phase::start(dir, ANSWER, &[&b.tls, &b.publication, &b.inbox, &a.offer]);
    answer.route(&registration);
    answer.deliver(&forward);
    answer.serve(&reverse, "sender");
    answer.finish();

    let read = Phase::start(dir, reply_phase, &[&a.tls, &a.publication, &a.inbox]);
    read.route(&registration);
    if reply_phase == READ_REPLY {
        read.deliver(&reverse);
        read.finish();
        return;
    }
    // Reap Alice before the new process gets a fresh invitation, with
    // neither a publication nor an offer key.
    read.serve(&reverse, "recipient");
    if reply_phase == DISCARD_ACK_RESULT {
        read.serve(&reverse, "recipient");
        read.finish();
        let check = Phase::start(dir, CHECK_GONE, &[&a.tls, &a.inbox]);
        check.route(&registration);
        check.serve(&reverse, "recipient");
        check.finish();
        return;
    }
    read.finish();
    let recovery = Phase::start(dir, RECOVER_REPLY, &[&a.tls, &a.inbox]);
    recovery.route(&registration);
    recovery.deliver(&reverse);
    recovery.finish();
}
