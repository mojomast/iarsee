//! The supervisor owns the loopback operator and storage keys. Only a child
//! opens its own endpoint. Every child exits before the next one is started.
use irc_mailbox::{
    Operator, Role as ListenerRole,
    client::PutStatus,
    persistent::{Binding, Delivery, Endpoint, Role, State},
    registration,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
};
use tempfile::TempDir;
use zeroize::Zeroizing;

const WORKER: &str = "MAILBOX_PROCESS_DELIVERY_WORKER";
const ACK_RESULT_LOST: i32 = 42;
const ID: u64 = 17;

#[derive(Serialize, Deserialize)]
enum Step {
    Create(Role),
    Publish(Binding),
    Seal(Binding, Vec<u8>),
    Put,
    Retry,
    Accept,
    Recover,
    LoseAckResult,
    CheckEmpty,
}

impl Step {
    fn requests(&self) -> usize {
        match self {
            Self::Create(_) | Self::Publish(_) | Self::Seal(..) => 0,
            Self::Recover | Self::LoseAckResult | Self::CheckEmpty => 2,
            Self::Put | Self::Retry | Self::Accept => 1,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Job {
    dir: PathBuf,
    name: String,
    local: Option<Binding>,
    service: String,
    step: Step,
}

fn body(sender: &str) -> &'static [u8] {
    match sender {
        "alice" => b"Can you read this offline?",
        "bob" => b"Yes, received.",
        _ => panic!("unknown participant"),
    }
}

fn line(input: &mut impl BufRead) -> String {
    let mut text = String::new();
    input.take(128 * 1024).read_line(&mut text).unwrap();
    assert_eq!(text.pop(), Some('\n'));
    text
}

// libtest owns stdout. This separate pipe carries only public bindings and
// the published KeyPackage; the supervisor never prints its contents.
fn export(value: &impl Serialize) {
    let mut pipe = io::stderr().lock();
    serde_json::to_writer(&mut pipe, value).unwrap();
    pipe.flush().unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "started only by the process delivery supervisor"]
async fn endpoint_worker() {
    if std::env::var_os(WORKER).is_none() {
        return;
    }
    let mut input = io::stdin().lock();
    let mut identity = Zeroizing::new([0; 32]);
    let mut state = Zeroizing::new([0; 32]);
    input.read_exact(&mut *identity).unwrap();
    input.read_exact(&mut *state).unwrap();
    let Job {
        dir,
        name,
        local,
        service,
        step,
    } = serde_json::from_str(&line(&mut input)).unwrap();
    if let Step::Create(role) = step {
        let endpoint = Endpoint::create(&dir, &identity, &state, role, &name).unwrap();
        assert_eq!(endpoint.revision(), 1);
        export(endpoint.binding());
        return;
    }

    // Revisions are expectations from the supervisor's script, never inferred
    // from the databases being tested.
    let revision = match step {
        Step::Publish(_) | Step::Seal(..) => 1,
        Step::Put | Step::Retry | Step::Accept => 3,
        Step::Recover | Step::LoseAckResult | Step::CheckEmpty => 5,
        Step::Create(_) => unreachable!(),
    };
    let local = local.unwrap();
    let mut endpoint = Endpoint::open_existing(
        &dir,
        &identity,
        &state,
        local.role,
        (revision != 1).then_some(service.as_str()),
        revision,
    )
    .unwrap();
    assert!(endpoint.binding() == &local);
    if let Step::Publish(peer) | Step::Seal(peer, _) = &step {
        let review = endpoint.review(peer.clone(), &service).unwrap();
        assert!(review.bindings() == (&local, peer, service.as_str()));
        review.confirm().unwrap();
    }
    let mut invite = || line(&mut input);
    match step {
        Step::Create(_) => unreachable!(),
        Step::Publish(_) => {
            export(&endpoint.publish().unwrap());
            assert_eq!(endpoint.state(), Ok(State::Published));
            assert_eq!(endpoint.revision(), 3);
        }
        Step::Seal(_, package) => {
            endpoint.seal(&package, ID, body(&name)).unwrap();
            assert_eq!(endpoint.revision(), 3);
        }
        Step::Put | Step::Retry => {
            assert_eq!(endpoint.state(), Ok(State::Sealed(ID)));
            let expected = if matches!(step, Step::Put) {
                PutStatus::Stored
            } else {
                PutStatus::AlreadyPending
            };
            assert_eq!(endpoint.put(&invite()).await, Ok(expected));
        }
        Step::Accept | Step::Recover | Step::LoseAckResult | Step::CheckEmpty => {
            match step {
                Step::Accept => {
                    assert_eq!(endpoint.state(), Ok(State::Published));
                    assert_eq!(
                        endpoint.receive(&invite()).await,
                        Ok(Delivery::Accepted(ID))
                    );
                }
                Step::Recover => {
                    assert_eq!(
                        endpoint.receive(&invite()).await,
                        Ok(Delivery::Recovered(ID))
                    );
                    // Lose the prepared ACK before submission. The next process
                    // must review a fresh service observation to authorize it.
                    assert!(endpoint.prepare_ack(&invite()).await.unwrap().is_some());
                }
                Step::LoseAckResult => {
                    let ack = endpoint.prepare_ack(&invite()).await.unwrap().unwrap();
                    // Discard the application result unconditionally. The
                    // supervisor verifies commit independently after restart.
                    let _ = ack.send(&invite()).await;
                    process::exit(ACK_RESULT_LOST);
                }
                Step::CheckEmpty => {
                    assert_eq!(endpoint.receive(&invite()).await, Ok(Delivery::Empty));
                    assert!(endpoint.prepare_ack(&invite()).await.unwrap().is_none());
                }
                _ => unreachable!(),
            }
            assert_eq!(endpoint.state(), Ok(State::Accepted(ID)));
            assert_eq!(endpoint.revision(), 5);
            assert!(endpoint.publish().is_err());
            let other = if name == "alice" { "bob" } else { "alice" };
            assert!(endpoint.read_accepted(ID).unwrap().as_slice() == body(other));
        }
    }
}

struct Profile {
    dir: TempDir,
    name: &'static str,
    keys: Zeroizing<[[u8; 32]; 2]>,
    binding: Option<Binding>,
}

// Also reap a child waiting for an invitation if a listener fails mid-step.
struct Worker(Option<process::Child>);

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Profile {
    fn new(root: &Path, name: &'static str) -> Self {
        let mut keys = Zeroizing::new([[0; 32]; 2]);
        for key in keys.iter_mut() {
            SystemRandom::new().fill(key).unwrap();
        }
        Self {
            dir: tempfile::tempdir_in(root).unwrap(),
            name,
            keys,
            binding: None,
        }
    }

    async fn create(&mut self, role: Role) -> Binding {
        let output = self.run(Step::Create(role), "", None).await;
        let binding: Binding = serde_json::from_slice(&output).unwrap();
        assert_eq!(binding.role, role);
        self.binding = Some(binding.clone());
        binding
    }

    async fn run(&self, step: Step, service: &str, mut operator: Option<&mut Operator>) -> Vec<u8> {
        let job = Job {
            dir: self.dir.path().to_owned(),
            name: self.name.into(),
            local: self.binding.clone(),
            service: service.into(),
            step,
        };
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "endpoint_worker", "--ignored", "--nocapture"])
            .env(WORKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut worker = Worker(Some(child));
        let mut pipe = worker.0.as_mut().unwrap().stdin.take().unwrap();
        for key in self.keys.iter() {
            pipe.write_all(key).unwrap();
        }
        pipe.write_all(&serde_json::to_vec(&job).unwrap()).unwrap();
        pipe.write_all(b"\n").unwrap();
        for _ in 0..job.step.requests() {
            let role = match self.binding.as_ref().unwrap().role {
                Role::Sender => ListenerRole::Sender,
                Role::Recipient => ListenerRole::Recipient,
            };
            let listener = operator.as_deref_mut().unwrap().listen(role).await.unwrap();
            writeln!(pipe, "{}", listener.invitation()).unwrap();
            listener.serve().await.unwrap();
        }
        drop(pipe);
        let output = worker.0.take().unwrap().wait_with_output().unwrap();
        let expected = if matches!(job.step, Step::LoseAckResult) {
            ACK_RESULT_LOST
        } else {
            0
        };
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{} endpoint failed",
            self.name
        );
        output.stderr
    }
}

async fn directed(root: &Path, from: &'static str, to: &'static str) {
    let mut sender = Profile::new(root, from);
    let mut recipient = Profile::new(root, to);
    let host = Profile::new(root, "operator");
    let a = sender.create(Role::Sender).await;
    let b = recipient.create(Role::Recipient).await;
    let route = registration(&a.card, a.pin.clone(), &b.card, b.pin.clone()).unwrap();
    let reversed = registration(&b.card, b.pin.clone(), &a.card, a.pin.clone()).unwrap();
    let dir = host.dir.path();
    let [config, queue] = &*host.keys;
    let service = Operator::provision(dir, config, queue, &route).unwrap();
    assert!(Operator::open_existing(dir, config, queue, &service, &reversed).is_err());
    let open = || Operator::open_existing(dir, config, queue, &service, &route).unwrap();
    let publication = recipient.run(Step::Publish(a), &service, None).await;
    let package = serde_json::from_slice(&publication).unwrap();
    sender.run(Step::Seal(b, package), &service, None).await;

    for (profile, step, pending) in [
        (&sender, Step::Put, 0),
        (&sender, Step::Retry, 1),
        (&recipient, Step::Accept, 1),
        (&recipient, Step::Recover, 1),
        (&recipient, Step::LoseAckResult, 1),
        (&recipient, Step::CheckEmpty, 0),
    ] {
        let mut operator = open();
        assert_eq!(operator.health().unwrap().pending, pending);
        profile.run(step, &service, Some(&mut operator)).await;
    }
    assert_eq!(open().health().unwrap().bytes, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn independent_processes_reconcile_delivery_in_both_directions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    directed(&root, "alice", "bob").await;
    // Endpoint roles are immutable. A reply needs its own fresh directed
    // profiles, reviewed registration, service and public package.
    directed(&root, "bob", "alice").await;
}
