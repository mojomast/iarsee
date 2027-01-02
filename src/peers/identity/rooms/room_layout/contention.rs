//! Exercise the platform lock only. All credential operations use FakeVault.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

use super::*;
use crate::peers::identity::tests::FakeVault;
use Request::{Load, Save};
use std::{
    cell::OnceCell,
    env,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

struct Directory([u8; 16]);

fn directory(id: &[u8; 16]) -> PathBuf {
    env::temp_dir().join(format!("iarsee-layout-lock-{}", hex::encode(id)))
}

fn synthetic_profile(id: &[u8; 16]) -> Profile {
    let mut p = profile(&directory(id)).unwrap();
    p.service = "com.mojomast.iarsee.test.layout-lock.v1";
    p
}

impl Directory {
    fn new() -> Self {
        let id = rand::random();
        let path = directory(&id);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        #[cfg(windows)]
        fs::create_dir(path).unwrap();
        Self(id)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(directory(&self.0));
    }
}

// A zero-test libtest invocation exits successfully too. Require a distinct
// acknowledgement from the exact child test, and never accept a profile path.
const ACK: i32 = 42;

fn child_filter() -> String {
    let module = module_path!().split_once("::").unwrap().1;
    format!("{module}::reservation_excludes_another_process_and_stale_first_save")
}

fn probe(id: &[u8; 16], reserved: bool) {
    let mut child = Command::new(env::current_exe().unwrap())
        .arg("--exact")
        .arg(child_filter())
        .env("IARSEE_LAYOUT_LOCK_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let sent = pipe
        .write_all(id)
        .and_then(|_| pipe.write_all(&[u8::from(reserved)]));
    drop(pipe);
    // Windows waits up to two seconds on a contended mutex. Keep the parent's
    // reservation until the child exits, independent of process startup time.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            sent.unwrap();
            assert_eq!(status.code(), Some(ACK), "lock probe failed: {status}");
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("layout lock probe timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn lock_child() {
    assert!(env::args_os().skip(1).eq(["--exact", &child_filter()]));
    let mut input = [0; 17];
    std::io::stdin().read_exact(&mut input).unwrap();
    let p = synthetic_profile(input[..16].try_into().unwrap());
    let fake = FakeVault::default();
    assert_eq!(file_len(&p.directory.join(FILE)).unwrap(), None);
    let pending = file_len(&p.directory.join(PENDING)).unwrap();
    match input[16] {
        0 => {
            assert_eq!(pending, None);
            let review = vault::Native.with_profile(&p, || operate(&fake, &p, Load));
            assert_eq!(review.unwrap().unwrap(), (0, None));
        }
        1 => {
            assert_eq!(pending, Some(0));
            // Fail before a broken lock can let the child remove the reservation.
            let result = vault::Native.with_profile(&p, || {
                panic!("second writer reached provisioning while the reservation was held")
            });
            assert!(matches!(result, Err(IdentityError::Vault)));
        }
        _ => panic!("unknown lock probe"),
    }
    assert!(matches!(fake.load(&p), Err(IdentityError::Missing)));
    std::process::exit(ACK);
}

enum Scenario<'a> {
    Contention(&'a Directory),
    LostAck,
}

struct FirstWrite<'a> {
    fake: FakeVault,
    attempted: OnceCell<Entry>,
    scenario: Scenario<'a>,
}

impl Vault for FirstWrite<'_> {
    fn load(&self, p: &Profile) -> Result<Entry, IdentityError> {
        self.fake.load(p)
    }

    fn save_new(&self, p: &Profile, entry: &Entry) -> Result<(), IdentityError> {
        assert!(
            self.attempted.set(entry.clone()).is_ok(),
            "second provisioning"
        );
        let staging = p.directory.join(PENDING);
        assert_eq!(file_len(&staging).unwrap(), Some(0));
        match self.scenario {
            Scenario::Contention(dir) => {
                probe(&dir.0, true);
                assert_eq!(file_len(&staging).unwrap(), Some(0));
                assert_eq!(file_len(&p.directory.join(FILE)).unwrap(), None);
                self.fake.save_new(p, entry)
            }
            Scenario::LostAck => {
                self.fake.save_new(p, entry)?;
                Err(IdentityError::Vault)
            }
        }
    }

    fn forget(&self, _: &Profile) -> Result<(), IdentityError> {
        panic!("layout keys must never be removed")
    }
}

#[test]
fn reservation_excludes_another_process_and_stale_first_save() {
    if env::var("IARSEE_LAYOUT_LOCK_CHILD").as_deref() == Ok("1") {
        return lock_child();
    }
    let dir = Directory::new();
    let p = synthetic_profile(&dir.0);
    let vault = FirstWrite {
        fake: FakeVault::default(),
        attempted: OnceCell::new(),
        scenario: Scenario::Contention(&dir),
    };
    // Positive control: another process can lock and review this exact profile.
    probe(&dir.0, false);
    let locked = |request| {
        vault::Native
            .with_profile(&p, || operate(&vault, &p, request))
            .unwrap()
    };
    let layout = Some(PersonalLayout::default());
    assert_eq!(locked(Save(0, layout)).unwrap(), (1, layout));
    let path = p.directory.join(FILE);
    let published = fs::read(&path).unwrap();
    let stale = Some(PersonalLayout {
        preset: iarsee_workspaces::BundledTemplate::Friends,
        ..Default::default()
    });
    assert_eq!(locked(Save(0, stale)).unwrap_err(), CHANGED);
    assert_eq!(locked(Load).unwrap(), (1, layout));
    assert!(fs::read(path).unwrap() == published);
    assert_eq!(file_len(&p.directory.join(PENDING)).unwrap(), None);
    assert!(vault.load(&p).unwrap() == *vault.attempted.get().unwrap());
}

#[test]
fn persisted_key_with_lost_ack_blocks_replacement() {
    let dir = Directory::new();
    let p = synthetic_profile(&dir.0);
    let vault = FirstWrite {
        fake: FakeVault::default(),
        attempted: OnceCell::new(),
        scenario: Scenario::LostAck,
    };
    let layout = Some(PersonalLayout::default());
    assert_eq!(operate(&vault, &p, Save(0, layout)).unwrap_err(), UNCERTAIN);
    let key = vault.attempted.get().unwrap();
    let check_preserved = || {
        assert!(vault.load(&p).unwrap() == *key);
        assert_eq!(file_len(&p.directory.join(PENDING)).unwrap(), Some(0));
        assert_eq!(file_len(&p.directory.join(FILE)).unwrap(), None);
    };
    check_preserved();
    for request in [
        Load,
        Save(0, layout),
        Save(0, None),
        Save(1, layout),
        Save(1, None),
    ] {
        assert!(operate(&vault, &p, request).is_err());
        check_preserved();
    }
}
