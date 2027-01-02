//! A single-use transfer between trusted copies of this test binary.
use super::super::restart::{Handoff, RecoveryError};
use super::{
    AppReview, Checkpoint, CredentialWithKey, GroupId, Id, LIMIT, Local, Offline, Package,
    Participant, Roster, Scope, assert_roster, group, transcript::Chat,
};
use std::{
    io::{self, Read, Write},
    process::{ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const ROLE: &str = "IARSEE_MLS_TEST_CHILD";
const ARGS: [&str; 2] = ["--exact", "journey::process::child_reopens_checkpoint"];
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

fn reply_and_suspend(
    mut bob: Participant,
    pins: &[CredentialWithKey; 3],
    missed: &[u8],
) -> (Vec<u8>, Offline) {
    assert_eq!(bob.chat.progress(), ([1; 3], [1; 3], 3));
    assert_eq!(bob.chat.visible(), BEFORE);
    assert_eq!(bob.apply(pins, missed), Ok(0));
    assert_eq!(bob.chat.progress(), ([2, 1, 1], [2, 1, 1], 4));
    let reply = bob.say(AFTER);
    assert_after_reply(&bob.chat);
    (reply, bob.suspend().unwrap())
}

fn child(role: &str) {
    assert!(std::env::args_os().skip(1).eq(ARGS));
    match role {
        "1" => {
            let (bob, pins, messages) = reopen(false);
            let (reply, advanced) = reply_and_suspend(bob, &pins, &messages[0]);
            // The new database has its own wrapping keys and one-use witness.
            // Move them directly to the next child, never up the reply pipe.
            let last: Vec<u8> = run_child("2", advanced, messages);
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

fn run_child<R: serde::de::DeserializeOwned>(
    role: &str,
    saved: Offline,
    messages: [Vec<u8>; 2],
) -> R {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(ARGS)
        .env(ROLE, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep pipe I/O off the waiting thread so the deadline covers a child
    // that never reads its input as well as one that fails to exit.
    let input = child.stdin.take().unwrap();
    let output = child.stderr.take().unwrap();
    let pipes = thread::spawn(move || -> io::Result<_> {
        let directory = transfer(saved, messages, input)?;
        let mut reply = Vec::new();
        output.take(LIMIT as u64 + 1).read_to_end(&mut reply)?;
        Ok((directory, reply))
    });
    let deadline = Instant::now() + Duration::from_secs(if role == "1" { 30 } else { 15 });
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let result = pipes.join().unwrap();
    assert!(
        status.expect("child timed out").success(),
        "child restore failed"
    );
    let (_directory, reply) = result.unwrap();
    assert!((1..=LIMIT).contains(&reply.len()));
    // libtest uses stdout. Only accept the expected ciphertexts on stderr
    // after the child (including any nested handoff) exited successfully.
    serde_json::from_slice(&reply).expect("invalid child reply")
}

#[test]
fn child_reopens_checkpoint() {
    if let Some(role) = std::env::var_os(ROLE) {
        return child(role.to_str().unwrap());
    }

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
    let saved = bob.suspend().unwrap();
    let messages = [alice.say(MISSED), alice.say(FOLLOW_UP)];
    let [reply, last]: [Vec<u8>; 2] = run_child("1", saved, messages.clone());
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
