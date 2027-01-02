//! A single-use transfer between trusted copies of this test binary.
use super::super::restart::Handoff;
use super::{
    AppReview, Checkpoint, GroupId, Id, LIMIT, Offline, Package, Roster, Scope, assert_roster,
    group, transcript::Chat,
};
use std::{
    io::{self, Read, Write},
    process::{ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const BEFORE: [(usize, &str); 3] = [(0, "start"), (1, "listening"), (2, "ready")];
const MISSED: &str = "Bob, are you back?";
const AFTER: &str = "back in the group";

fn assert_complete(chat: &Chat) {
    assert_eq!(chat.progress(), ([2, 2, 1], [2, 2, 1], 5));
    assert_eq!(
        chat.visible(),
        [BEFORE[0], BEFORE[1], BEFORE[2], (0, MISSED), (1, AFTER)]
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
    missed: Vec<u8>,
}

fn transfer(
    saved: Offline,
    missed: Vec<u8>,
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
        missed,
    };
    serde_json::to_writer(&mut pipe, &setup)?;
    Ok(directory)
}

fn reopen() {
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
    let mut bob = saved.resume(&pins, [None; 3], AppReview::Enabled).unwrap();
    assert_roster(&bob.group, &pins);
    assert_eq!(bob.chat.progress(), ([1; 3], [1; 3], 3));
    assert_eq!(bob.chat.visible(), BEFORE);
    assert_eq!(bob.apply(&pins, &setup.missed), Ok(0));
    assert_eq!(bob.chat.progress(), ([2, 1, 1], [2, 1, 1], 4));
    let reply = bob.say(AFTER);
    assert_complete(&bob.chat);
    drop(bob);
    // libtest uses stdout. The parent dedicates the other pipe to exactly
    // one MLS ciphertext and discards it on any child failure.
    io::stderr().lock().write_all(&reply).unwrap();
}

#[test]
fn child_reopens_checkpoint() {
    const ROLE: &str = "IARSEE_MLS_TEST_CHILD";
    const ARGS: [&str; 2] = ["--exact", "journey::process::child_reopens_checkpoint"];
    if std::env::var_os(ROLE).is_some() {
        assert!(std::env::args_os().skip(1).eq(ARGS));
        return reopen();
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
    let saved = bob.suspend().unwrap();
    let missed = alice.say(MISSED);

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(ARGS)
        .env(ROLE, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep pipe I/O off the waiting thread so the deadline covers a child
    // that never reads its input as well as one that fails to exit.
    let input = child.stdin.take().unwrap();
    let output = child.stderr.take().unwrap();
    let for_bob = missed.clone();
    let pipes = thread::spawn(move || -> io::Result<_> {
        let directory = transfer(saved, for_bob, input)?;
        let mut reply = Vec::new();
        output.take(LIMIT as u64 + 1).read_to_end(&mut reply)?;
        Ok((directory, reply))
    });
    let deadline = Instant::now() + Duration::from_secs(15);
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
    assert_eq!(alice.apply(&pins, &reply), Ok(1));
    assert_complete(&alice.chat);

    // Bob's authenticated reply must depend on Alice's missing second line.
    assert_eq!(charlie.apply(&pins, &reply), Ok(1));
    assert_eq!(charlie.chat.progress(), ([1; 3], [2, 2, 1], 4));
    assert_eq!(charlie.chat.visible(), BEFORE);
    assert_eq!(charlie.apply(&pins, &missed), Ok(0));
    assert_eq!(charlie.chat, alice.chat);
}
