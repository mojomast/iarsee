//! The single-restart cases host Bob in the parent. The dual restart uses
//! a peer-free supervisor. Each unread recovery pipe goes to its own successor.
//! Witnesses outlive only this supervised restart.
use super::super::{
    Rejection, is_pinned,
    restart::{Checkpoint, RecoveryError, checkpoint_directory},
};
use super::{
    ARGS, Bootstrap, CommitLog, CredentialWithKey, Device, GroupId, LeafNodeParameters, MlsGroup,
    ROLE, check_member_view, read_frame, write_frame,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const REFUSED: i32 = 74;
const KEY_AND_REVISION: usize = 32 + 8;
const HANDOFF_BYTES: usize = KEY_AND_REVISION + 32;
const DIRECTORY: &str = "IARSEE_MLS_CHARLIE_SCRATCH";
const REQUEST: &str = "restart-request";
const QUESTION: &[u8] = b"Back after restart?";
const ANSWER: &[u8] = b"Same Charlie, same group";
const CHARLIE_ARGS: [&str; 2] = [
    "--exact",
    "creator_exit::three_process::independent_peers_after_creator_exit",
];
const ROUNDS: [(&[u8], &[u8]); 3] = [
    (b"Still connected?", b"Charlie here"),
    (b"Update received?", b"New epoch confirmed"),
    (b"Who remains?", b"Bob and Charlie"),
];

fn check_after_commit(
    group: &MlsGroup,
    boot: &Bootstrap,
    pins: &[&CredentialWithKey; 3],
    round: usize,
) {
    if round == 1 {
        return check_member_view(group, pins, &boot.id, boot.epoch + 1);
    }
    assert_eq!(round, 2);
    let [alice, bob, charlie] = *pins;
    assert!(
        !group
            .members()
            .any(|m| is_pinned(&[alice], &m.credential, &m.signature_key))
    );
    check_survivors(group, &boot.id, boot.epoch + 2, [bob, charlie]);
}

fn check_survivors(group: &MlsGroup, id: &GroupId, epoch: u64, pins: [&CredentialWithKey; 2]) {
    assert_eq!(group.group_id(), id);
    assert_eq!(group.epoch().as_u64(), epoch);
    assert_eq!(group.members().count(), 2);
    for pin in pins {
        let matches = group
            .members()
            .filter(|m| is_pinned(&[pin], &m.credential, &m.signature_key))
            .count();
        assert_eq!(matches, 1);
    }
}

fn ordered_change(
    bob: &Device,
    group: &mut MlsGroup,
    log: &mut CommitLog,
    creator: &CredentialWithKey,
    round: usize,
) -> Vec<u8> {
    let wire = if round == 1 {
        let update = group
            .self_update(&bob.provider, &bob.signer, LeafNodeParameters::default())
            .unwrap();
        update.commit().to_bytes().unwrap()
    } else {
        assert_eq!(round, 2);
        let index = group
            .members()
            .find(|m| is_pinned(&[creator], &m.credential, &m.signature_key))
            .unwrap()
            .index;
        let (remove, _, _) = group
            .remove_members(&bob.provider, &bob.signer, &[index])
            .unwrap();
        remove.to_bytes().unwrap()
    };
    assert!(log.accept(&wire));
    assert!(!log.accept(&wire));
    let selected = log.next(group).unwrap().to_vec();
    group.merge_pending_commit(&bob.provider).unwrap();
    selected
}

fn run_charlie(withhold_witness: bool) {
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
        if round > 0 {
            let selected: Vec<u8> = read_frame(&mut input);
            // Only Bob has fixture authority for these two ordered changes.
            charlie
                .apply_commit(&mut group, &selected, &[&bob])
                .unwrap();
            check_after_commit(&group, &boot, &pins, round);
        }
        let wire: Vec<u8> = read_frame(&mut input);
        let received = charlie.open_application(&mut group, &wire, &bob).unwrap();
        assert_eq!(received, question);
        write_frame(&mut output, &charlie.send(&mut group, answer));
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    // Bob has consumed the last response and closed his input pipe. From
    // here only the replacement child reads this pipe, including the raw key.
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    if withhold_witness {
        // Save normally. Lose only the external digest before the pipe
        // handoff, leaving the protected database and its key intact.
        let mut handoff = Zeroizing::new([0u8; HANDOFF_BYTES]);
        let mut sink = &mut handoff[..];
        Checkpoint::save_for_successor(directory, charlie, group, &mut sink).unwrap();
        assert!(sink.is_empty());
        output.write_all(&handoff[..KEY_AND_REVISION]).unwrap();
        output.flush().unwrap();
    } else {
        Checkpoint::save_for_successor(directory, charlie, group, &mut output).unwrap();
    }
}

// Supplied by the still-live trusted Bob after the first Charlie exited.
// This file contains public bindings and ciphertexts only, never a Welcome,
// wrapping key, witness, provider state or epoch authenticator.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: GroupId,
    epoch: u64,
    bob: CredentialWithKey,
    charlie: CredentialWithKey,
    consumed: Vec<u8>,
    fresh: Vec<u8>,
}

fn resume_charlie() {
    assert!(std::env::args_os().skip(1).eq(CHARLIE_ARGS));
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    let limit = HANDOFF_BYTES as u64 + 1;
    let mut input = io::stdin().lock().take(limit);
    let mut saved = match Checkpoint::from_predecessor(directory.clone(), &mut input) {
        Ok(saved) => saved,
        Err(RecoveryError::MissingWitness) => {
            // Require exactly the key and revision, followed by EOF. Neither
            // a broken pipe nor an empty handoff qualifies as the injected loss.
            assert_eq!(limit - input.limit(), KEY_AND_REVISION as u64);
            assert_eq!(input.read(&mut [0]).unwrap(), 0);
            std::process::exit(REFUSED);
        }
        Err(error) => panic!("unexpected recovery failure: {error:?}"),
    };
    let mut file = File::open(directory.join(REQUEST)).unwrap();
    let request: Request = read_frame(&mut file);
    assert_eq!(file.read(&mut [0]).unwrap(), 0);
    let pins = [&request.bob, &request.charlie];
    let (charlie, mut group, ()) = saved
        .restore_with(&request.id, &request.charlie, &pins)
        .unwrap();
    assert!(matches!(
        saved.restore_with::<()>(&request.id, &request.charlie, &pins),
        Err(RecoveryError::MissingWitness)
    ));
    check_survivors(&group, &request.id, request.epoch, pins);
    assert_eq!(
        charlie.open_application(&mut group, &request.consumed, &request.bob),
        Err(Rejection::InvalidMessage)
    );
    let text = charlie
        .open_application(&mut group, &request.fresh, &request.bob)
        .unwrap();
    assert_eq!(text, QUESTION);
    write_frame(io::stderr().lock(), &charlie.send(&mut group, ANSWER));
}

// Keep ownership on the supervisor thread across spawn failures, stalled
// pipes and worker panics.
struct Guard(Child);

impl Guard {
    fn spawn(args: [&str; 2], role: &str, directory: &Path, input: Stdio) -> Self {
        Self(
            Command::new(std::env::current_exe().unwrap())
                .args(args)
                .env(ROLE, role)
                .env(DIRECTORY, directory)
                .stdin(input)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn start(args: [&str; 2], role: &str, directory: &Path) -> (Self, ChildStdin, ChildStderr) {
        let mut guard = Self::spawn(args, role, directory, Stdio::piped());
        let input = guard.0.stdin.take().unwrap();
        let output = guard.0.stderr.take().unwrap();
        (guard, input, output)
    }

    fn require_success(&mut self, deadline: Instant, name: &str) {
        self.require_exit(deadline, name, 0);
    }

    fn require_exit(&mut self, deadline: Instant, name: &str, code: i32) {
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert_eq!(status.code(), Some(code), "{name} exited with {status}");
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
        if role == "Resume" {
            return resume_charlie();
        }
        if role == "WithholdWitness" {
            return run_charlie(true);
        }
        assert_eq!(role, "Charlie");
        return run_charlie(false);
    }
    run_scenario(false);
}

#[test]
fn missing_witness_after_creator_removal_refuses_restart() {
    run_scenario(true);
}

fn run_scenario(withhold_witness: bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let directory = checkpoint_directory();
    let (mut alice, mut to_alice, mut from_alice) = Guard::start(ARGS, "Alice", directory.path());
    let role = if withhold_witness {
        "WithholdWitness"
    } else {
        "Charlie"
    };
    let (mut charlie, mut to_charlie, mut from_charlie) =
        Guard::start(CHARLIE_ARGS, role, directory.path());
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
        let mut consumed = Vec::new();
        for (round, (question, answer)) in ROUNDS.into_iter().enumerate() {
            if round > 0 {
                let selected = ordered_change(&bob, &mut group, &mut log, &boot.creator, round);
                check_after_commit(&group, &boot, &pins, round);
                write_frame(&mut to_charlie, &selected);
            }
            consumed = bob.send(&mut group, question);
            write_frame(&mut to_charlie, &consumed);
            let reply: Vec<u8> = read_frame(&mut from_charlie);
            let received = bob.open_application(&mut group, &reply, &pin).unwrap();
            assert_eq!(received, answer);
        }
        drop(to_charlie);
        (bob, group, pin, consumed, from_charlie)
    });
    alice.require_success(deadline, "Alice");
    exited.send(()).unwrap();
    charlie.require_success(deadline, "Charlie");
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "Bob timed out");
        thread::sleep(Duration::from_millis(10));
    }
    let (bob, mut group, pin, consumed, recovery) = worker.join().unwrap();
    if withhold_witness {
        // Stop before Bob advances his send ratchet or supplies a request.
        let mut successor = Guard::spawn(
            CHARLIE_ARGS,
            "Resume",
            directory.path(),
            Stdio::from(recovery),
        );
        let mut output = successor.0.stderr.take().unwrap();
        let reader = thread::spawn(move || output.read(&mut [0]));
        successor.require_exit(deadline, "Charlie without witness", REFUSED);
        while !reader.is_finished() {
            assert!(Instant::now() < deadline, "refusal pipe timed out");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(reader.join().unwrap().unwrap(), 0, "unexpected reply");
        return;
    }
    let request = Request {
        id: group.group_id().clone(),
        epoch: group.epoch().as_u64(),
        bob: bob.credential.clone(),
        charlie: pin,
        consumed,
        fresh: bob.send(&mut group, QUESTION),
    };
    write_frame(
        File::create_new(directory.path().join(REQUEST)).unwrap(),
        &request,
    );
    let mut successor = Guard::spawn(
        CHARLIE_ARGS,
        "Resume",
        directory.path(),
        Stdio::from(recovery),
    );
    let mut output = successor.0.stderr.take().unwrap();
    let reader = thread::spawn(move || {
        let reply: Vec<u8> = read_frame(&mut output);
        assert_eq!(output.read(&mut [0]).unwrap(), 0);
        reply
    });
    successor.require_success(deadline, "restarted Charlie");
    while !reader.is_finished() {
        assert!(Instant::now() < deadline, "Charlie reply timed out");
        thread::sleep(Duration::from_millis(10));
    }
    let reply = reader.join().unwrap();
    let text = bob
        .open_application(&mut group, &reply, &request.charlie)
        .unwrap();
    assert_eq!(text, ANSWER);
}

const PAIR_ARGS: [&str; 2] = [
    "--exact",
    "creator_exit::three_process::both_survivors_restart_after_removal",
];

fn initial_bob() {
    let mut input = io::stdin().lock();
    let mut output = io::stderr().lock();
    let bob = Device::new("Bob");
    write_frame(&mut output, &(&bob.credential, bob.public_package()));
    let (boot, charlie): (Bootstrap, CredentialWithKey) = read_frame(&mut input);
    let pins = [&boot.creator, &bob.credential, &charlie];
    let mut group = bob.join(&boot.welcome, &pins);
    check_member_view(&group, &pins, &boot.id, boot.epoch);
    write_frame(&mut output, &boot.epoch);
    assert!(read_frame::<bool>(&mut input)); // Alice has been reaped.

    let mut log = CommitLog::new(&group);
    for (round, (question, answer)) in ROUNDS.into_iter().enumerate() {
        if round > 0 {
            let selected = ordered_change(&bob, &mut group, &mut log, &boot.creator, round);
            check_after_commit(&group, &boot, &pins, round);
            write_frame(&mut output, &selected);
        }
        write_frame(&mut output, &bob.send(&mut group, question));
        let reply: Vec<u8> = read_frame(&mut input);
        let text = bob.open_application(&mut group, &reply, &charlie).unwrap();
        assert_eq!(text, answer);
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    Checkpoint::save_for_successor(directory, bob, group, &mut output).unwrap();
}

// Both stdin handles are occupied by private handoffs. Use a separate
// disposable directory for public bindings, readiness and MLS ciphertexts.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRequest {
    id: GroupId,
    epoch: u64,
    pins: [CredentialWithKey; 2],
    consumed: [Vec<u8>; 2],
    exchange: PathBuf,
}

fn publish(path: &Path, value: &impl serde::Serialize) {
    let staging = path.with_extension("pending");
    write_frame(File::create_new(&staging).unwrap(), value);
    std::fs::rename(staging, path).unwrap();
}

fn receive<T: serde::de::DeserializeOwned>(path: &Path) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match File::open(path) {
            Ok(mut file) => {
                let value = read_frame(&mut file);
                assert_eq!(file.read(&mut [0]).unwrap(), 0);
                return value;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("supervised exchange failed: {e}"),
        }
    }
}

fn restored_peer(index: usize) {
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    let request: PairRequest = receive(&directory.join(REQUEST));
    let pins = request.pins.each_ref();
    let own = pins[index];
    let other = pins[1 - index];
    let mut saved = Checkpoint::from_predecessor(directory, &mut io::stdin().lock()).unwrap();
    let (device, mut group, ()) = saved.restore_with(&request.id, own, &pins).unwrap();
    assert!(matches!(
        saved.restore_with::<()>(&request.id, own, &pins),
        Err(RecoveryError::MissingWitness)
    ));
    check_survivors(&group, &request.id, request.epoch, pins);
    assert_eq!(
        device.open_application(&mut group, &request.consumed[index], other),
        Err(Rejection::InvalidMessage)
    );

    let ready = request.exchange.join("charlie-ready");
    let question = request.exchange.join("question");
    let answer = request.exchange.join("answer");
    if index == 0 {
        // Bob may advance his send ratchet only once both restores passed.
        assert_eq!(receive::<u64>(&ready), request.epoch);
        publish(&question, &device.send(&mut group, QUESTION));
        let wire: Vec<u8> = receive(&answer);
        let text = device.open_application(&mut group, &wire, other).unwrap();
        assert_eq!(text, ANSWER);
    } else {
        publish(&ready, &request.epoch);
        let wire: Vec<u8> = receive(&question);
        let text = device.open_application(&mut group, &wire, other).unwrap();
        assert_eq!(text, QUESTION);
        publish(&answer, &device.send(&mut group, ANSWER));
    }
    write_frame(io::stderr().lock(), &index);
}

#[test]
fn both_survivors_restart_after_removal() {
    if let Some(role) = std::env::var_os(ROLE) {
        assert!(std::env::args_os().skip(1).eq(PAIR_ARGS));
        return match role.to_str().unwrap() {
            "Bob" => initial_bob(),
            "RestoredBob" => restored_peer(0),
            "RestoredCharlie" => restored_peer(1),
            _ => panic!("unexpected survivor role"),
        };
    }

    let deadline = Instant::now() + Duration::from_secs(45);
    let [bob_dir, charlie_dir, exchange] = [(); 3].map(|_| checkpoint_directory());
    let (mut alice, mut to_a, mut from_a) = Guard::start(ARGS, "Alice", exchange.path());
    let (mut bob, mut to_b, mut from_b) = Guard::start(PAIR_ARGS, "Bob", bob_dir.path());
    let (mut charlie, mut to_c, mut from_c) =
        Guard::start(CHARLIE_ARGS, "Charlie", charlie_dir.path());
    let (exited, gate) = mpsc::channel();
    let relay = thread::spawn(move || {
        let (b, bp): (CredentialWithKey, Vec<u8>) = read_frame(&mut from_b);
        let (c, cp): (CredentialWithKey, Vec<u8>) = read_frame(&mut from_c);
        write_frame(&mut to_a, &[(&b, bp), (&c, cp)]);
        let boot: Bootstrap = read_frame(&mut from_a);
        write_frame(&mut to_b, &(&boot, &c));
        write_frame(&mut to_c, &(&boot, &b));
        assert_eq!(read_frame::<u64>(&mut from_b), boot.epoch);
        assert_eq!(read_frame::<u64>(&mut from_c), boot.epoch);
        to_a.write_all(&[1]).unwrap();
        drop(to_a);
        assert_eq!(from_a.read(&mut [0]).unwrap(), 0);
        gate.recv().unwrap();
        write_frame(&mut to_b, &true);

        let mut consumed: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        for round in 0..ROUNDS.len() {
            if round > 0 {
                let commit: Vec<u8> = read_frame(&mut from_b);
                write_frame(&mut to_c, &commit);
            }
            consumed[1] = read_frame(&mut from_b);
            write_frame(&mut to_c, &consumed[1]);
            consumed[0] = read_frame(&mut from_c);
            write_frame(&mut to_b, &consumed[0]);
        }
        // EOF authorizes each writer to checkpoint. No more reads here:
        // the remaining bytes belong exclusively to its replacement.
        drop((to_b, to_c));
        (boot.id, boot.epoch + 2, [b, c], consumed, from_b, from_c)
    });
    alice.require_success(deadline, "Alice");
    exited.send(()).unwrap();
    bob.require_success(deadline, "original Bob");
    charlie.require_success(deadline, "original Charlie");
    while !relay.is_finished() {
        assert!(Instant::now() < deadline, "survivor relay timed out");
        thread::sleep(Duration::from_millis(10));
    }
    let (id, epoch, pins, consumed, bob_pipe, charlie_pipe) = relay.join().unwrap();
    let request = PairRequest {
        id,
        epoch,
        pins,
        consumed,
        exchange: exchange.path().to_owned(),
    };
    for directory in [&bob_dir, &charlie_dir] {
        publish(&directory.path().join(REQUEST), &request);
    }
    let mut next_b = Guard::spawn(PAIR_ARGS, "RestoredBob", bob_dir.path(), bob_pipe.into());
    let mut next_c = Guard::spawn(
        PAIR_ARGS,
        "RestoredCharlie",
        charlie_dir.path(),
        charlie_pipe.into(),
    );
    let outputs = [
        next_b.0.stderr.take().unwrap(),
        next_c.0.stderr.take().unwrap(),
    ];
    let reader = thread::spawn(move || {
        for (index, mut output) in outputs.into_iter().enumerate() {
            assert_eq!(read_frame::<usize>(&mut output), index);
            assert_eq!(output.read(&mut [0]).unwrap(), 0);
        }
    });
    next_b.require_success(deadline, "restored Bob");
    next_c.require_success(deadline, "restored Charlie");
    while !reader.is_finished() {
        assert!(Instant::now() < deadline, "survivor results timed out");
        thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap();
}
