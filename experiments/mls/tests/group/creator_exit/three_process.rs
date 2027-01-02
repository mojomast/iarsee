//! The parent hosts Bob and the trusted test sequencer. Neither child hosts
//! another peer. Only public setup data, MLS wire messages and ACKs cross pipes.
use super::{
    ARGS, Bootstrap, CommitLog, CredentialWithKey, Device, LeafNodeParameters, ROLE,
    check_member_view, read_frame, write_frame,
};
use std::{
    io::{self, Read, Write},
    process::{Child, ChildStderr, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const CHARLIE_ARGS: [&str; 2] = [
    "--exact",
    "creator_exit::three_process::independent_peers_after_creator_exit",
];
const ROUNDS: [(&[u8], &[u8]); 2] = [
    (b"Still connected?", b"Charlie here"),
    (b"Update received?", b"New epoch confirmed"),
];

fn run_charlie() {
    assert!(std::env::args_os().skip(1).eq(CHARLIE_ARGS));
    let mut input = io::stdin().lock();
    let mut output = io::stderr().lock();
    let charlie = Device::new("Charlie");
    write_frame(
        &mut output,
        &(&charlie.credential, charlie.public_package()),
    );
    let (boot, bob): (Bootstrap, CredentialWithKey) = read_frame(&mut input);
    let pins = [&boot.creator, &bob, &charlie.credential];
    let mut group = charlie.join(&boot.welcome, &pins);
    check_member_view(&group, &pins, &boot.id, boot.epoch);
    write_frame(&mut output, &boot.epoch);

    for (round, (question, answer)) in ROUNDS.into_iter().enumerate() {
        if round == 1 {
            let selected: Vec<u8> = read_frame(&mut input);
            charlie.apply_commit(&mut group, &selected, &pins).unwrap();
            check_member_view(&group, &pins, &boot.id, boot.epoch + 1);
        }
        let wire: Vec<u8> = read_frame(&mut input);
        let received = charlie.open_application(&mut group, &wire, &bob).unwrap();
        assert_eq!(received, question);
        write_frame(&mut output, &charlie.send(&mut group, answer));
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
}

// Keep ownership of both children on the supervisor thread even if spawning
// the second child fails, a pipe stalls or the protocol worker panics.
struct Guard(Child);

impl Guard {
    fn start(args: [&str; 2], role: &str) -> (Self, ChildStdin, ChildStderr) {
        let mut guard = Self(
            Command::new(std::env::current_exe().unwrap())
                .args(args)
                .env(ROLE, role)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let input = guard.0.stdin.take().unwrap();
        let output = guard.0.stderr.take().unwrap();
        (guard, input, output)
    }

    fn require_success(&mut self, deadline: Instant, name: &str) {
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success(), "{name} exited with {status}");
                return;
            }
            assert!(Instant::now() < deadline, "{name} timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until && matches!(self.0.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[test]
fn independent_peers_after_creator_exit() {
    if let Some(role) = std::env::var_os(ROLE) {
        assert_eq!(role, "Charlie");
        return run_charlie();
    }

    let deadline = Instant::now() + Duration::from_secs(30);
    let (mut alice, mut to_alice, mut from_alice) = Guard::start(ARGS, "Alice");
    let (mut charlie, mut to_charlie, mut from_charlie) = Guard::start(CHARLIE_ARGS, "Charlie");
    let (exited, gate) = mpsc::channel();
    let worker = thread::spawn(move || {
        let bob = Device::new("Bob");
        let (pin, package): (CredentialWithKey, Vec<u8>) = read_frame(&mut from_charlie);
        let requests = [(&bob.credential, bob.public_package()), (&pin, package)];
        write_frame(&mut to_alice, &requests);
        let boot: Bootstrap = read_frame(&mut from_alice);
        let pins = [&boot.creator, &bob.credential, &pin];
        let mut group = bob.join(&boot.welcome, &pins);
        check_member_view(&group, &pins, &boot.id, boot.epoch);
        write_frame(&mut to_charlie, &(&boot, &bob.credential));
        assert_eq!(read_frame::<u64>(&mut from_charlie), boot.epoch);
        to_alice.write_all(&[1]).unwrap();
        drop(to_alice);
        assert_eq!(from_alice.read(&mut [0]).unwrap(), 0);
        // EOF alone cannot establish successful exit. The supervisor must reap Alice.
        gate.recv().unwrap();

        let mut log = CommitLog::new(&group);
        for (round, (question, answer)) in ROUNDS.into_iter().enumerate() {
            if round == 1 {
                let update = group
                    .self_update(&bob.provider, &bob.signer, LeafNodeParameters::default())
                    .unwrap();
                let wire = update.commit().to_bytes().unwrap();
                assert!(log.accept(&wire));
                assert!(!log.accept(&wire));
                let selected = log.next(&group).unwrap();
                group.merge_pending_commit(&bob.provider).unwrap();
                check_member_view(&group, &pins, &boot.id, boot.epoch + 1);
                write_frame(&mut to_charlie, &selected);
            }
            write_frame(&mut to_charlie, &bob.send(&mut group, question));
            let reply: Vec<u8> = read_frame(&mut from_charlie);
            let received = bob.open_application(&mut group, &reply, &pin).unwrap();
            assert_eq!(received, answer);
        }
        drop(to_charlie);
        assert_eq!(from_charlie.read(&mut [0]).unwrap(), 0);
    });
    alice.require_success(deadline, "Alice");
    exited.send(()).unwrap();
    charlie.require_success(deadline, "Charlie");
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "Bob timed out");
        thread::sleep(Duration::from_millis(10));
    }
    worker.join().unwrap();
}
