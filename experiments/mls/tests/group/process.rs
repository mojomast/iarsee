//! A single-use transfer between trusted copies of this test binary.
use super::super::restart::{Handoff, RecoveryError};
use super::{
    AppReview, Checkpoint, CredentialWithKey, GroupId, Id, LIMIT, Local, Offline, Package,
    Participant, Roster, Scope, assert_roster, group, transcript::Chat,
};
use std::{
    io::{self, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const ROLE: &str = "IARSEE_MLS_TEST_CHILD";
const ARGS: [&str; 2] = ["--exact", "journey::process::child_reopens_checkpoint"];
const INTERRUPTED: i32 = 73;
const BEFORE: [(usize, &str); 3] = [(0, "start"), (1, "listening"), (2, "ready")];
const MISSED: &str = "Bob, are you back?";
const AFTER: &str = "back in the group";
const FOLLOW_UP: &str = "Can you see this too?";
const CONFIRMED: &str = "both messages received";

fn assert_after_reply(chat: &Chat) {
    assert_eq!(chat.progress(), ([2, 2, 1], [2, 2, 1], 5));
    assert_eq!(
        chat.visible(),
        [BEFORE[0], BEFORE[1], BEFORE[2], (0, MISSED), (1, AFTER)]
    );
}

fn assert_complete(chat: &Chat) {
    assert_eq!(chat.progress(), ([3, 3, 1], [3, 3, 1], 7));
    // Alice's follow-up and Bob's first reply are concurrent. Roster order
    // breaks the tie even for a participant who saw Bob's reply first.
    assert_eq!(
        chat.visible(),
        [
            BEFORE[0],
            BEFORE[1],
            BEFORE[2],
            (0, MISSED),
            (0, FOLLOW_UP),
            (1, AFTER),
            (1, CONFIRMED),
        ]
    );
}

// The two random wrapping keys are written directly to the private pipe,
// never to a serializable structure or the test harness's output.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    handoff: Handoff,
    id: GroupId,
    fingerprint: Id,
    room: Id,
    instance: Id,
    roster: Roster,
    messages: [Vec<u8>; 2],
}

fn transfer(
    saved: Offline,
    messages: [Vec<u8>; 2],
    mut pipe: ChildStdin,
) -> io::Result<tempfile::TempDir> {
    assert_eq!(saved.me, 1);
    let (directory, handoff) = saved
        .checkpoint
        .handoff(&mut pipe)
        .map_err(|_| io::Error::other("checkpoint transfer failed"))?;
    pipe.write_all(saved.workspace_key.as_ref())?;
    let setup = Setup {
        handoff,
        id: saved.id,
        fingerprint: saved.fingerprint,
        room: saved.scope.room,
        instance: saved.scope.instance,
        roster: saved.roster,
        messages,
    };
    serde_json::to_writer(&mut pipe, &setup)?;
    Ok(directory)
}

fn reopen(second: bool) -> (Participant, [CredentialWithKey; 3], [Vec<u8>; 2]) {
    let mut input = io::stdin().lock();
    let mut key = Zeroizing::new([0; 32]);
    let mut workspace_key = Zeroizing::new([0; 32]);
    input.read_exact(key.as_mut()).unwrap();
    input.read_exact(workspace_key.as_mut()).unwrap();
    let mut bytes = Vec::new();
    input
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= LIMIT);
    let setup: Setup = serde_json::from_slice(&bytes).expect("invalid parent metadata");
    let pins = setup.roster.pins.clone();
    let saved = Offline {
        checkpoint: Checkpoint::from_parent(setup.handoff, key).unwrap(),
        workspace_key,
        id: setup.id,
        fingerprint: setup.fingerprint,
        me: 1,
        scope: Scope {
            room: setup.room,
            instance: setup.instance,
            package: Package::PixelBoard,
        },
        roster: setup.roster,
    };
    // Only the first child explicitly approves Bob's board writes. Alice's
    // original grant and then Bob's fresh grant must both lapse on restart.
    let approvals = if second {
        [None; 3]
    } else {
        [None, Some(2), None]
    };
    let bob = saved.resume(&pins, approvals, AppReview::Enabled).unwrap();
    assert_roster(&bob.group, &pins);
    assert_eq!(
        bob.grants.map(|grant| grant.active),
        [false, !second, false]
    );
    assert_eq!(
        bob.grants.map(|grant| grant.generation),
        if second { [2, 2, 3] } else { [1, 2, 2] }
    );
    (bob, pins, setup.messages)
}

fn create_reply(bob: &mut Participant, pins: &[CredentialWithKey; 3], missed: &[u8]) -> Vec<u8> {
    assert_eq!(bob.chat.progress(), ([1; 3], [1; 3], 3));
    assert_eq!(bob.chat.visible(), BEFORE);
    assert_eq!(bob.apply(pins, missed), Ok(0));
    assert_eq!(bob.chat.progress(), ([2, 1, 1], [2, 1, 1], 4));
    let reply = bob.say(AFTER);
    assert_after_reply(&bob.chat);
    reply
}

fn child(role: &str) {
    assert!(std::env::args_os().skip(1).eq(ARGS));
    match role {
        "1" | "interrupt" => {
            let (mut bob, pins, messages) = reopen(false);
            let reply = create_reply(&mut bob, &pins, &messages[0]);
            if role == "interrupt" {
                // Inject an early, complete reply on the private pipe. Exit
                // with Bob still live, before any advanced checkpoint exists.
                assert!(!reply.is_empty());
                {
                    let mut output = io::stderr().lock();
                    serde_json::to_writer(&mut output, &reply).unwrap();
                    output.flush().unwrap();
                }
                std::process::exit(INTERRUPTED);
            }
            let advanced = bob.suspend().unwrap();
            // The new database has its own wrapping keys and one-use witness.
            // Move them directly to the next child, never up the reply pipe.
            let last: Vec<u8> = run_child("2", advanced, messages).unwrap();
            serde_json::to_writer(io::stderr().lock(), &[reply, last]).unwrap();
        }
        "2" => {
            let (mut bob, pins, [missed, follow_up]) = reopen(true);
            assert_after_reply(&bob.chat);
            assert_eq!(bob.apply(&pins, &missed), Err("MLS"));
            assert_eq!(bob.apply(&pins, &follow_up), Ok(0));
            assert_eq!(bob.chat.progress(), ([3, 2, 1], [3, 2, 1], 6));
            let last = bob.say(CONFIRMED);
            assert_complete(&bob.chat);
            drop(bob);
            serde_json::to_writer(io::stderr().lock(), &last).unwrap();
        }
        _ => panic!("unknown child role"),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ChildFailure {
    ExitedWithOutput(Option<i32>),
    Timeout,
    Io,
    InvalidOutput,
}

fn stop_child(child: &mut Child) {
    // Neither a failed kill nor an inherited pipe may turn a deadline into
    // an unbounded wait. Give the direct child a short window to be reaped.
    let _ = child.kill();
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
        thread::sleep(Duration::from_millis(10));
    }
}

fn run_child<R: serde::de::DeserializeOwned>(
    role: &str,
    saved: Offline,
    messages: [Vec<u8>; 2],
) -> Result<R, ChildFailure> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(ARGS)
        .env(ROLE, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| ChildFailure::Io)?;
    // Keep pipe I/O off the waiting thread so the deadline covers a child
    // that never reads its input as well as one that fails to exit.
    let input = child.stdin.take().unwrap();
    let output = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = transfer(saved, messages, input).and_then(|directory| {
            let mut reply = Zeroizing::new(Vec::new());
            output.take(LIMIT as u64 + 1).read_to_end(&mut reply)?;
            Ok((directory, reply))
        });
        let _ = tx.send(result);
    });
    let deadline = Instant::now() + Duration::from_secs(if role == "1" { 30 } else { 15 });
    let status = loop {
        if Instant::now() >= deadline {
            stop_child(&mut child);
            return Err(ChildFailure::Timeout);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                stop_child(&mut child);
                return Err(ChildFailure::Io);
            }
        }
        thread::sleep(Duration::from_millis(10));
    };
    let (_directory, reply) = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => ChildFailure::Timeout,
            mpsc::RecvTimeoutError::Disconnected => ChildFailure::Io,
        })?
        .map_err(|_| ChildFailure::Io)?;
    if !(1..=LIMIT).contains(&reply.len()) {
        return Err(ChildFailure::InvalidOutput);
    }
    // libtest uses stdout. Only accept the expected ciphertexts on stderr
    // after the child (including any nested handoff) exited successfully.
    if !status.success() {
        return Err(ChildFailure::ExitedWithOutput(status.code()));
    }
    serde_json::from_slice(&reply).map_err(|_| ChildFailure::InvalidOutput)
}

fn suspended_bob() -> (Participant, Participant, Offline, [CredentialWithKey; 3]) {
    let ([mut alice, mut bob, mut charlie], pins) = group();
    let first = alice.say(BEFORE[0].1);
    bob.apply(&pins, &first).unwrap();
    charlie.apply(&pins, &first).unwrap();
    let second = bob.say(BEFORE[1].1);
    alice.apply(&pins, &second).unwrap();
    charlie.apply(&pins, &second).unwrap();
    let third = charlie.say(BEFORE[2].1);
    alice.apply(&pins, &third).unwrap();
    bob.apply(&pins, &third).unwrap();
    bob.grants[0].active = true;
    (alice, charlie, bob.suspend().unwrap(), pins)
}

#[test]
fn child_reopens_checkpoint() {
    if let Some(role) = std::env::var_os(ROLE) {
        return child(role.to_str().unwrap());
    }

    let (mut alice, mut charlie, saved, pins) = suspended_bob();
    let messages = [alice.say(MISSED), alice.say(FOLLOW_UP)];
    let [reply, last]: [Vec<u8>; 2] = run_child("1", saved, messages.clone()).unwrap();
    assert_eq!(alice.apply(&pins, &reply), Ok(1));
    assert_eq!(alice.chat.progress(), ([3, 2, 1], [3, 2, 1], 6));

    // Bob's authenticated reply must depend on Alice's missing second line.
    assert_eq!(charlie.apply(&pins, &reply), Ok(1));
    assert_eq!(charlie.chat.progress(), ([1; 3], [2, 2, 1], 4));
    assert_eq!(charlie.chat.visible(), BEFORE);
    assert_eq!(charlie.apply(&pins, &messages[0]), Ok(0));
    assert_after_reply(&charlie.chat);
    assert_eq!(charlie.apply(&pins, &messages[1]), Ok(0));
    assert_eq!(charlie.chat, alice.chat);
    for peer in [&mut alice, &mut charlie] {
        assert_eq!(peer.apply(&pins, &last), Ok(1));
        assert_complete(&peer.chat);
    }
    assert_eq!(charlie.chat, alice.chat);
}

#[test]
fn interrupted_reply_is_withheld_and_surviving_peers_continue() {
    let (mut alice, mut charlie, saved, pins) = suspended_bob();
    let messages = [alice.say(MISSED), alice.say(FOLLOW_UP)];
    // Use the normal single-reply type. Check only the error so even an
    // accidentally published reply stays out of assertion diagnostics.
    assert_eq!(
        run_child::<Vec<u8>>("interrupt", saved, messages.clone()).err(),
        Some(ChildFailure::ExitedWithOutput(Some(INTERRUPTED)))
    );
    assert_eq!(alice.chat.progress(), ([3, 1, 1], [3, 1, 1], 5));
    assert_eq!(charlie.chat.visible(), BEFORE);
    for wire in messages {
        assert_eq!(charlie.apply(&pins, &wire), Ok(0));
    }
    let response = charlie.say("I see both questions");
    assert_eq!(alice.apply(&pins, &response), Ok(2));
    let confirmation = alice.say("thanks Charlie");
    assert_eq!(charlie.apply(&pins, &confirmation), Ok(0));
    assert_eq!(alice.chat, charlie.chat);
    assert_eq!(alice.chat.progress(), ([4, 1, 2], [4, 1, 2], 7));
    assert_eq!(
        alice.chat.visible(),
        [
            BEFORE[0],
            BEFORE[1],
            BEFORE[2],
            (0, MISSED),
            (0, FOLLOW_UP),
            (2, "I see both questions"),
            (0, "thanks Charlie"),
        ]
    );
}

#[test]
fn failed_application_restore_consumes_the_witness() {
    // A separate disposable checkpoint lets us inspect the failure without
    // retaining a second copy of either child's restore authority.
    let ([_, mut bob, _], pins) = group();
    bob.say("one use");
    let mut saved = bob.suspend().unwrap();
    let mut restore = |own| {
        saved
            .checkpoint
            .restore_with::<Local>(&saved.id, own, &pins.each_ref())
            .err()
    };
    assert_eq!(restore(&pins[0]), Some(RecoveryError::WrongDevice));
    assert_eq!(restore(&pins[1]), Some(RecoveryError::MissingWitness));
}
