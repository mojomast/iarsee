//! Alice lives only in the child. The trusted test pipes bind public pins;
//! The first test keeps both survivors together; the second isolates Charlie.
#[path = "creator_exit/three_process.rs"]
mod three_process;

use super::{
    CommitLog, CredentialWithKey, Device, GroupId, LeafNodeParameters, MlsGroup, invite_pair,
};
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ROLE: &str = "IARSEE_MLS_CREATOR_CHILD";
const ARGS: [&str; 2] = ["--exact", "creator_exit::peers_continue_after_creator_exit"];
const LIMIT: usize = 64 * 1024;

type Invitations = [(CredentialWithKey, Vec<u8>); 2];

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    creator: CredentialWithKey,
    id: GroupId,
    epoch: u64,
    welcome: Vec<u8>,
}

fn write_frame(mut pipe: impl Write, value: &impl serde::Serialize) {
    let bytes = serde_json::to_vec(value).unwrap();
    assert!((1..=LIMIT).contains(&bytes.len()));
    pipe.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    pipe.write_all(&bytes).unwrap();
    pipe.flush().unwrap();
}

fn read_frame<T: serde::de::DeserializeOwned>(mut pipe: impl Read) -> T {
    let mut size = [0; 4];
    pipe.read_exact(&mut size).unwrap();
    let len = u32::from_be_bytes(size) as usize;
    assert!((1..=LIMIT).contains(&len));
    let mut bytes = vec![0; len];
    pipe.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn create_as_alice() {
    assert!(std::env::args_os().skip(1).eq(ARGS));
    let mut input = io::stdin().lock();
    let requests: Invitations = read_frame(&mut input);
    let alice = Device::new("Alice");
    let packages = requests.map(|(pin, wire)| alice.validate_package(&wire, &pin));
    let (group, welcome) = invite_pair(&alice, packages);
    // libtest owns stdout. Only public metadata and the MLS Welcome go back.
    write_frame(
        io::stderr().lock(),
        &Bootstrap {
            creator: alice.credential.clone(),
            id: group.group_id().clone(),
            epoch: group.epoch().as_u64(),
            welcome,
        },
    );
    let mut ack = [0; 1];
    input.read_exact(&mut ack).unwrap();
    assert_eq!(ack, [1]);
    drop((group, alice));
}

fn check_member_view(group: &MlsGroup, pins: &[&CredentialWithKey; 3], id: &GroupId, epoch: u64) {
    assert_eq!(group.group_id(), id);
    assert_eq!(group.epoch().as_u64(), epoch);
    assert_eq!(group.members().count(), pins.len());
    for &pin in pins {
        assert_eq!(
            group
                .members()
                .filter(|m| super::is_pinned(&[pin], &m.credential, &m.signature_key))
                .count(),
            1
        );
    }
}

fn check_peers(
    b: &MlsGroup,
    c: &MlsGroup,
    pins: &[&CredentialWithKey; 3],
    id: &GroupId,
    epoch: u64,
) {
    check_member_view(b, pins, id, epoch);
    check_member_view(c, pins, id, epoch);
    assert!(b.epoch_authenticator().as_slice() == c.epoch_authenticator().as_slice());
}

#[test]
fn peers_continue_after_creator_exit() {
    if std::env::var_os(ROLE).is_some() {
        return create_as_alice();
    }

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(ARGS)
        .env(ROLE, "Alice")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stderr.take().unwrap();
    // Keep both directions off the waiting thread, including the join ACK.
    let setup = thread::spawn(move || {
        let bob = Device::new("Bob");
        let charlie = Device::new("Charlie");
        let requests: Invitations =
            [&bob, &charlie].map(|peer| (peer.credential.clone(), peer.public_package()));
        write_frame(&mut input, &requests);
        let boot: Bootstrap = read_frame(&mut output);
        let pins = [&boot.creator, &bob.credential, &charlie.credential];
        let b = bob.join(&boot.welcome, &pins);
        let c = charlie.join(&boot.welcome, &pins);
        check_peers(&b, &c, &pins, &boot.id, boot.epoch);
        input.write_all(&[1]).unwrap();
        drop(input);
        assert_eq!(output.read(&mut [0]).unwrap(), 0);
        (bob, b, charlie, c, boot)
    });

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if setup.is_finished() => {
                assert!(status.success(), "Alice exited with {status}");
                break;
            }
            Ok(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let until = Instant::now() + Duration::from_secs(1);
                while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                    thread::sleep(Duration::from_millis(10));
                }
                panic!("Alice handshake timed out or child wait failed");
            }
        }
    }
    let (bob, mut b, charlie, mut c, boot) = setup.join().unwrap();
    let pins = [&boot.creator, &bob.credential, &charlie.credential];
    let exchange = |b: &mut MlsGroup, c: &mut MlsGroup, question: &[u8], answer: &[u8]| {
        charlie.receive(c, &bob.send(b, question), &bob, question);
        bob.receive(b, &charlie.send(c, answer), &charlie, answer);
    };
    exchange(&mut b, &mut c, b"Still here?", b"Yes");

    // Only the fixture orders Commits. Alice remains an offline member.
    let mut log = CommitLog::new(&b);
    let update = b
        .self_update(&bob.provider, &bob.signer, LeafNodeParameters::default())
        .unwrap();
    let wire = update.commit().to_bytes().unwrap();
    assert!(log.accept(&wire));
    assert!(!log.accept(&wire));
    b.merge_pending_commit(&bob.provider).unwrap();
    let selected = log.next(&c).unwrap();
    charlie.apply_commit(&mut c, selected, &pins).unwrap();
    check_peers(&b, &c, &pins, &boot.id, boot.epoch + 1);
    exchange(&mut b, &mut c, b"New epoch?", b"Confirmed");
}
