//! Disposable supervisor and real CLI. Only loopback is ever bound or joined.
use iarsee_direct::{Device, fingerprint, inspect};
use irc_mailbox::{
    Operator,
    client::{Client, PutStatus, Recipient, Sender},
    persistent::{Action, Binding, Delivery, Endpoint, Role},
    registration,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, sync_channel},
    time::Duration,
};
use zeroize::Zeroizing;

fn key() -> Zeroizing<[u8; 32]> {
    let mut bytes = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *bytes).unwrap();
    bytes
}

struct Server {
    child: Child,
    lines: Receiver<String>,
}

impl Server {
    fn start(dir: &Path, config: &[u8; 32], queue: &[u8; 32], flags: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mailbox"))
            .arg("run")
            .arg(dir)
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = sync_channel(1);
        std::thread::spawn(move || {
            loop {
                let mut line = String::new();
                if (&mut output).take(16384).read_line(&mut line).is_err()
                    || line.pop() != Some('\n')
                    || tx.send(line).is_err()
                {
                    break;
                }
            }
        });
        let mut server = Self { child, lines };
        server.write(config);
        server.write(queue);
        server
    }

    fn write(&mut self, bytes: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(10))
            .expect("missing operator output")
    }

    fn expect(&self, expected: &str) {
        // Never print unexpected output: it may be an invitation.
        assert!(self.line() == expected);
    }

    fn invite(&mut self, role: &str, service: &str, device: &Device) -> String {
        self.invite_for(role, service, device.fingerprint())
    }

    fn session(&mut self, service: &str, binding: &Binding) -> String {
        let role = match binding.role {
            Role::Sender => "sender",
            Role::Recipient => "recipient",
        };
        self.invite_for(role, service, fingerprint(&binding.card).unwrap())
    }

    fn invite_for(&mut self, role: &str, service: &str, expected: [u8; 32]) -> String {
        self.write(format!("{role}\n").as_bytes());
        let invitation = self.line();
        let (addr, host, guest) = inspect(&invitation).unwrap();
        assert!(addr.ip() == Ipv4Addr::LOCALHOST);
        assert!(host == fingerprint(service).unwrap());
        assert!(guest == expected);
        invitation
    }

    fn stop(mut self) {
        self.write(b"stop\n");
        self.expect("stopped");
        self.finish(true);
    }

    fn finish(mut self, success: bool) {
        drop(self.child.stdin.take());
        assert!(matches!(
            self.lines.recv_timeout(Duration::from_secs(10)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        assert_eq!(
            self.child.wait().unwrap().code(),
            Some(if success { 0 } else { 1 })
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn address_policy_is_ipv4_loopback_or_rfc1918_only() {
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.1.1",
    ] {
        assert!(Operator::allows_address(ip.parse().unwrap()));
    }
    for ip in [
        "0.0.0.0",
        "169.254.1.1",
        "100.64.0.1",
        "172.15.0.1",
        "172.32.0.1",
        "192.0.2.1",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "fc00::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(!Operator::allows_address(ip.parse().unwrap()));
    }
}

#[tokio::test]
async fn durable_clients_resume_after_service_stop_and_verify_ack_deletion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    let scratch = || tempfile::tempdir_in(&root).unwrap();
    let (operator, origin, destination) = (scratch(), scratch(), scratch());
    let (config, queue, ai, ad, bi, bd) = (key(), key(), key(), key(), key(), key());
    let alice = Endpoint::create(origin.path(), &ai, &ad, Role::Sender, "origin")
        .unwrap()
        .binding()
        .clone();
    let bob = Endpoint::create(destination.path(), &bi, &bd, Role::Recipient, "destination")
        .unwrap()
        .binding()
        .clone();
    let route = registration(&alice.card, alice.pin.clone(), &bob.card, bob.pin.clone()).unwrap();
    let service = Operator::provision(operator.path(), &config, &queue, &route).unwrap();
    let start = || {
        let server = Server::start(operator.path(), &config, &queue, &[]);
        server.expect("ready");
        server
    };
    // Only one endpoint is live at a time. Retain public review inputs and
    // synthetic host keys, never an MLS provider or private publication.
    let open = |role, revision| {
        let (dir, identity, state, local, peer) = match role {
            Role::Sender => (origin.path(), &ai, &ad, &alice, &bob),
            Role::Recipient => (destination.path(), &bi, &bd, &bob, &alice),
        };
        let mut ep = Endpoint::open_existing(
            dir,
            identity,
            state,
            role,
            (revision != 1).then_some(service.as_str()),
            revision,
        )
        .unwrap();
        if revision == 1 {
            let review = ep.review(peer.clone(), &service).unwrap();
            assert!(review.bindings() == (local, peer, service.as_str()));
            review.confirm().unwrap();
        }
        ep.verify_route(local, peer, &service).unwrap();
        ep
    };
    drop(open(Role::Sender, 1));
    let mut package = open(Role::Recipient, 1).publish().unwrap();
    for (id, sender_rev, published_rev, text) in [
        (17, 3, 3, b"before restart".as_slice()),
        (42, 5, 6, b"after rotation".as_slice()),
    ] {
        open(Role::Sender, sender_rev - 1)
            .seal(&package, id, text)
            .unwrap();
        let mut server = start();
        let invite = server.session(&service, &alice);
        assert_eq!(
            open(Role::Sender, sender_rev).put(&invite).await,
            Ok(PutStatus::Stored)
        );
        server.expect("replied");
        server.stop();

        let mut resumed = start();
        let retry = resumed.session(&service, &alice);
        assert!(retry != invite);
        assert_eq!(
            open(Role::Sender, sender_rev).put(&retry).await,
            Ok(PutStatus::AlreadyPending)
        );
        resumed.expect("replied");
        let accepted_rev = published_rev + 2;
        for (rev, expected) in [
            (published_rev, Delivery::Accepted(id)),
            (accepted_rev, Delivery::Recovered(id)),
        ] {
            let peek = resumed.session(&service, &bob);
            assert_eq!(
                open(Role::Recipient, rev).receive(&peek).await,
                Ok(expected)
            );
            resumed.expect("replied");
        }
        {
            let recipient = open(Role::Recipient, accepted_rev);
            assert!(recipient.read_accepted(id).unwrap().as_slice() == text);
            let peek = resumed.session(&service, &bob);
            let ack = recipient.prepare_ack(&peek).await.unwrap().unwrap();
            resumed.expect("replied");
            ack.send(&resumed.session(&service, &bob)).await.unwrap();
            resumed.expect("replied");
        }
        resumed.stop();

        // Confirm both sides of deletion after a clean process boundary.
        let mut checked = start();
        checked.write(b"health\n");
        checked.expect("pending=0 bytes=0");
        let peek = checked.session(&service, &bob);
        assert_eq!(
            open(Role::Recipient, accepted_rev).receive(&peek).await,
            Ok(Delivery::Empty)
        );
        checked.expect("replied");
        checked.stop();
        let sent = open(Role::Sender, sender_rev)
            .review_transition(Action::Retire)
            .unwrap()
            .delivery();
        let accepted = {
            let mut recipient = open(Role::Recipient, accepted_rev);
            assert!(recipient.read_accepted(id).unwrap().as_slice() == text);
            assert!(recipient.read_accepted(17).unwrap().as_slice() == b"before restart");
            let review = recipient.review_transition(Action::Rotate).unwrap();
            let accepted = review.delivery();
            assert_eq!(sent, accepted);
            if id == 17 {
                review.confirm(&alice, &service, sent).unwrap();
                let fresh = recipient.publish().unwrap();
                assert!(package != fresh);
                package = fresh;
            }
            accepted
        };
        open(Role::Sender, sender_rev)
            .review_transition(Action::Retire)
            .unwrap()
            .confirm(&bob, &service, accepted)
            .unwrap();
    }
}

#[tokio::test]
async fn supervisor_reuses_operator_but_never_an_invitation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    let scratch = tempfile::tempdir_in(root).unwrap();
    let dir = scratch.path();
    let (config, queue, inbox) = (key(), key(), key());
    let (alice, bob) = (Device::generate().unwrap(), Device::generate().unwrap());
    let sender = Sender::generate("sender").unwrap();
    let recipient = Recipient::generate("recipient").unwrap();
    let (from, to) = (sender.pin(), recipient.pin());
    let route = registration(&alice.card(), from.clone(), &bob.card(), to.clone()).unwrap();
    let service = Operator::provision(dir, &config, &queue, &route).unwrap();
    let path = dir.join("inbox.sqlite");
    recipient.provision(&path, &inbox, &from).unwrap();
    let (publication, package) = recipient.publish().unwrap();
    let a = Client::new(&alice, &service).unwrap();
    let b = Client::new(&bob, &service).unwrap();
    let sealed = sender.seal(&a, &to, &package, 17, b"local test").unwrap();
    let mut server = Server::start(dir, &config, &queue, &[]);
    server.expect("ready");
    server.write(b"health\r\n");
    server.expect("pending=0 bytes=0");

    // A disconnected authorized guest costs one session. A fresh invitation
    // still works in this same process.
    let abandoned = server.invite("recipient", &service, &bob);
    drop(iarsee_direct::join(&bob, &abandoned).await.unwrap());
    server.expect("interrupted");
    let first = server.invite("sender", &service, &alice);
    assert!(b.health(&first).await.is_err());
    assert_eq!(sealed.put(&first).await, Ok(PutStatus::Stored));
    server.expect("replied");
    assert!(sealed.put(&first).await.is_err());
    let retry = server.invite("sender", &service, &alice);
    assert!(first != retry);
    // A queued stop must drain the active exchange before shutdown.
    server.write(b"health\nstop\n");
    assert_eq!(sealed.put(&retry).await, Ok(PutStatus::AlreadyPending));
    server.expect("replied");
    server.expect(&format!("pending=1 bytes={}", sealed.bytes()));
    server.expect("stopped");
    server.finish(true);

    let mut resumed = Server::start(dir, &config, &queue, &["--bind", "127.0.0.1"]);
    resumed.expect("ready");
    let peek = resumed.invite("recipient", &service, &bob);
    let head = b.peek(&peek).await.unwrap().unwrap();
    resumed.expect("replied");
    let ack = head
        .accept(&path, &inbox, &from, &to, &publication)
        .unwrap();
    let invitation = resumed.invite("recipient", &service, &bob);
    assert!(peek != invitation);
    ack.send(&invitation).await.unwrap();
    resumed.expect("replied");
    resumed.write(b"health\n");
    resumed.expect("pending=0 bytes=0");
    drop(resumed.child.stdin.take());
    resumed.expect("stopped");
    resumed.finish(true);

    // No invitation or status line for a malformed/truncated command.
    for invalid in [b"sender".as_slice(), b"sender extra\n", b"0123456789abcdef"] {
        let mut bad = Server::start(dir, &config, &queue, &[]);
        bad.expect("ready");
        bad.write(invalid);
        bad.finish(false);
    }
}
