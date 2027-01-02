//! Operator-only native vault probe. Never resolve the application data directory.
use super::super::room_layout;
use super::super::tests::TestDirectory;
use super::tests::{SESSION, TEXT};
use super::*;
use iarsee_delivery::transcript::{self, Line, Source};
use iarsee_workspaces::{BundledTemplate, PersonalLayout, WindowRect};
use std::{cell::OnceCell, env, fs::TryLockError, io::Write, process::Command};

const OPT_IN: &str = "IARSEE_TEST_OUTBOX_VAULT";
const CHILD: &str = "IARSEE_OUTBOX_CHILD";
const REVISION: &str = "IARSEE_OUTBOX_PROBE_REVISION";
const SERVICE: &str = "com.mojomast.iarsee.test.outbox.v1";
const DRAFT: &[u8] = b"disposable unsent draft";
const CHAT: &str = "disposable received line";

const LAYOUT: PersonalLayout = PersonalLayout {
    preset: BundledTemplate::Friends,
    board: Some(WindowRect {
        x: -525,
        y: 37,
        width: 500,
        height: 620,
    }),
    checklist: None,
};

fn profiles(directory: &Path) -> [Profile; 4] {
    ["outbox", "draft", "chat", "layout"].map(|kind| {
        let mut p = Profile::open(directory).unwrap();
        p.service = SERVICE;
        p.account.push_str(&format!(".probe-{kind}"));
        #[cfg(target_os = "linux")]
        {
            p.label = "iarsee disposable outbox test";
        }
        p
    })
}

fn assert_missing(profile: &Profile) {
    assert_eq!(profile.service, SERVICE);
    assert!(
        matches!(
            vault::Native.with_profile(profile, || vault::Native.load(profile)),
            Ok(Err(IdentityError::Missing))
        ),
        "test target occupied or unavailable"
    );
}

// Keep the exact attempted key even if the OS reports a write error after
// committing. Never remove an occupied, malformed or subsequently changed item.
struct Disposable<'a> {
    profile: &'a Profile,
    attempted: OnceCell<Entry>,
}

impl<'a> Disposable<'a> {
    fn new(profile: &'a Profile) -> Self {
        assert_missing(profile);
        eprintln!("Disposable vault target: {SERVICE}/{}", profile.account);
        Self {
            profile,
            attempted: OnceCell::new(),
        }
    }

    fn locked<T>(&self, work: impl FnOnce() -> T) -> T {
        vault::Native.with_profile(self.profile, work).unwrap()
    }

    fn cleanup(&mut self) -> Result<(), IdentityError> {
        if self.attempted.get().is_none() {
            return Ok(());
        }
        let p = self.profile;
        vault::Native.with_profile(p, || {
            match self.forget(p) {
                Ok(()) | Err(IdentityError::Missing) => {}
                Err(error) => return Err(error),
            }
            match vault::Native.load(p) {
                Err(IdentityError::Missing) => Ok(()),
                _ => Err(IdentityError::Vault),
            }
        })??;
        self.attempted.take();
        Ok(())
    }
}

impl Vault for Disposable<'_> {
    fn save_new(&self, p: &Profile, entry: &Entry) -> Result<(), IdentityError> {
        assert!(std::ptr::eq(p, self.profile));
        self.attempted
            .set(entry.clone())
            .map_err(|_| IdentityError::Exists)?;
        vault::Native.save_new(p, entry)
    }

    fn load(&self, p: &Profile) -> Result<Entry, IdentityError> {
        assert!(std::ptr::eq(p, self.profile));
        let entry = vault::Native.load(p)?;
        if self.attempted.get().is_none_or(|saved| **saved != *entry) {
            return Err(IdentityError::Invalid);
        }
        Ok(entry)
    }

    fn forget(&self, p: &Profile) -> Result<(), IdentityError> {
        self.load(p)?;
        vault::Native.forget(p)
    }
}

impl Drop for Disposable<'_> {
    fn drop(&mut self) {
        if self.cleanup().is_err() {
            let _ = writeln!(
                std::io::stderr(),
                "Verify cleanup manually: {SERVICE}/{}",
                self.profile.account
            );
        }
    }
}

fn lines() -> [Line; 1] {
    [Line {
        source: Source::Peer,
        text: Zeroizing::new(CHAT.into()),
    }]
}

fn check_in_fresh_process(directory: &Path, phase: &str, revision: u64) {
    let test = module_path!().split_once("::").unwrap().1;
    let output = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "--nocapture"])
        .arg(format!("{test}::disposable_outbox"))
        .env(CHILD, phase)
        .env(REVISION, revision.to_string())
        .env("IARSEE_OUTBOX_DIR_NAME", directory.file_name().unwrap())
        .output()
        .unwrap();
    // A misspelled libtest filter also exits successfully with zero tests.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stderr.lines().any(|s| s == "probe completed"),
        "{phase} child failed: {stderr}"
    );
}

// A broken lease must fail the child before it can change any vault entry.
struct ChildVault;

impl Vault for ChildVault {
    fn load(&self, p: &Profile) -> Result<Entry, IdentityError> {
        assert_eq!(p.service, SERVICE);
        vault::Native.load(p)
    }

    fn save_new(&self, _: &Profile, _: &Entry) -> Result<(), IdentityError> {
        panic!("probe child attempted to create a key")
    }

    fn forget(&self, _: &Profile) -> Result<(), IdentityError> {
        panic!("probe child attempted to remove a key")
    }
}

fn check_child(phase: &str) {
    let name = env::var("IARSEE_OUTBOX_DIR_NAME").unwrap();
    let id = name.strip_prefix("iarsee-rooms-test-").unwrap();
    assert!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let directory = env::temp_dir().join(name);
    assert!(fs::symlink_metadata(&directory).unwrap().is_dir());
    let [outbox, draft, chat, layout] = profiles(&directory);
    // Children only read completed stores. Never resume staging or provision.
    assert_eq!(file_len(&directory.join(TEMP)).unwrap(), None);
    assert_eq!(file_len(&directory.join(MARKER)).unwrap(), Some(0));
    if phase == "cleaned" {
        for profile in [&outbox, &draft, &chat, &layout] {
            assert_missing(profile);
        }
        return;
    }
    // The production lease maps all lock errors to BUSY. Check the OS result
    // directly, then release our handle before exercising the slot operations.
    let marker = File::options()
        .read(true)
        .write(true)
        .open(directory.join(MARKER))
        .unwrap();
    if phase == "busy" {
        assert!(matches!(marker.try_lock(), Err(TryLockError::WouldBlock)));
    } else {
        marker.try_lock().unwrap();
    }
    drop(marker);

    let revision = env::var(REVISION).unwrap().parse::<u64>().unwrap();
    let slot = Slot {
        vault: &ChildVault,
        profile: &outbox,
        local: SESSION.local_pin,
    };
    vault::Native
        .with_profile(&outbox, || match phase {
            "busy" => {
                assert_eq!(slot.inspect().unwrap_err(), BUSY);
                assert_eq!(slot.open(SESSION, false).err().as_deref(), Some(BUSY));
                assert_eq!(slot.delete(SESSION, revision, [0; 32]).unwrap_err(), BUSY);
            }
            "restart" => {
                assert_eq!(slot.inspect().unwrap(), SESSION);
                let (delivery, _lease) = slot.open(SESSION, false).unwrap();
                let saved = delivery.checkpoint().unwrap();
                assert_eq!(saved.revision, revision);
                assert_eq!(saved.pending.len(), 1);
                let item = &saved.pending[0];
                assert_eq!((item.sequence, item.attempt), (1, [7; 16]));
                assert!(item.body.as_bytes() == TEXT);
            }
            "deleted" | "cleared" => assert_eq!(slot.inspect().unwrap_err(), MISSING),
            _ => panic!("unknown probe phase"),
        })
        .unwrap();
    if phase != "busy" {
        let read = |p: &Profile, file: &str| {
            vault::Native
                .with_profile(p, || {
                    let entry = vault::Native.load(p).unwrap();
                    open_published(&directory.join(file), &entry).unwrap()
                })
                .unwrap()
        };
        let draft = Delivery::open(read(&draft, "draft.sqlite3"), SESSION, false).unwrap();
        assert!(draft.checkpoint().unwrap().draft.unwrap().as_bytes() == DRAFT);
        assert!(transcript::read(read(&chat, "chat.sqlite3"), SESSION).unwrap() == lines());
        let current = vault::Native
            .with_profile(&layout, || room_layout::probe(&ChildVault, &layout, None))
            .unwrap()
            .unwrap();
        assert_eq!(
            current,
            if phase == "cleared" {
                (2, None)
            } else {
                (1, Some(LAYOUT))
            }
        );
    }
}

#[test]
#[ignore = "writes disposable OS credentials; see docs/outbox-verification.md"]
fn disposable_outbox() {
    assert!(
        env::var(OPT_IN).as_deref() == Ok("disposable"),
        "explicit consent required; see docs/outbox-verification.md"
    );
    if let Some(phase) = env::var_os(CHILD) {
        check_child(phase.to_str().unwrap());
        eprintln!("probe completed");
        return;
    }

    let dir = TestDirectory::new();
    let directory = dir.profile().directory;
    let [outbox, draft, chat, layout] = profiles(&directory);
    let mut queue = Disposable::new(&outbox);
    let mut draft_key = Disposable::new(&draft);
    let mut chat_key = Disposable::new(&chat);
    let mut layout_key = Disposable::new(&layout);
    let slot = Slot {
        vault: &queue,
        profile: &outbox,
        local: SESSION.local_pin,
    };
    let (mut delivery, lease) = queue.locked(|| slot.open(SESSION, true)).unwrap();
    delivery.enqueue(1, [7; 16], TEXT, false).unwrap();
    let reviewed = delivery.checkpoint().unwrap();
    let revision = reviewed.revision;
    let digest = reviewed.content_digest().unwrap();
    drop(reviewed);
    drop(delivery);

    // Exercise the immutable copy formats directly; copies::run resolves
    // the operator's actual profile and must never be called by this test.
    let save = |key: &Disposable<'_>, file: &str, tag| {
        key.locked(|| {
            let entry = tagged_entry(tag).unwrap();
            key.save_new(key.profile, &entry).unwrap();
            open_with_key(&directory.join(file), &entry).unwrap()
        })
    };
    let store = save(
        &draft_key,
        "draft.sqlite3",
        b"iarsee-native-draft-store-key-v1",
    );
    drop(Delivery::create_with_draft(store, SESSION, DRAFT).unwrap());
    let store = save(
        &chat_key,
        "chat.sqlite3",
        b"iarsee-native-chat-store-key-v01",
    );
    transcript::create(store, SESSION, &lines()).unwrap();
    let write_layout = |revision, value| {
        layout_key.locked(|| room_layout::probe(&layout_key, &layout, Some((revision, value))))
    };
    assert_eq!(write_layout(0, Some(LAYOUT)).unwrap(), (1, Some(LAYOUT)));
    assert_eq!(write_layout(0, None).unwrap_err(), room_layout::CHANGED);
    let keys = [&queue, &draft_key, &chat_key, &layout_key].map(|key| key.attempted.get().unwrap());
    for (i, key) in keys.iter().enumerate() {
        assert!(keys[..i].iter().all(|other| other[..32] != key[..32]));
    }
    check_in_fresh_process(&directory, "busy", revision);
    assert_eq!(
        queue
            .locked(|| slot.delete(SESSION, revision, digest))
            .unwrap_err(),
        BUSY
    );
    drop(lease);
    for file in fs::read_dir(&directory).unwrap() {
        let file = file.unwrap();
        assert!(file.file_type().unwrap().is_file());
        let bytes = fs::read(file.path()).unwrap();
        for secret in [TEXT, DRAFT, CHAT.as_bytes(), &LAYOUT.encode()]
            .into_iter()
            .chain(keys.map(|k| &k[..32]))
        {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret));
        }
    }
    queue.locked(|| {
        let wrong = Binding {
            peer_pin: [9; 32],
            ..SESSION
        };
        assert_eq!(slot.open(wrong, false).err().as_deref(), Some(INVALID));
        assert_eq!(slot.open(SESSION, true).err().as_deref(), Some(OCCUPIED));
        assert!(slot.delete(SESSION, revision - 1, digest).is_err());
        assert!(slot.delete(SESSION, revision, [0; 32]).is_err());
    });
    check_in_fresh_process(&directory, "restart", revision);
    queue
        .locked(|| slot.delete(SESSION, revision, digest))
        .unwrap();
    check_in_fresh_process(&directory, "deleted", revision);
    assert_eq!(write_layout(1, None).unwrap(), (2, None));
    check_in_fresh_process(&directory, "cleared", revision);
    queue.cleanup().unwrap();
    draft_key.cleanup().unwrap();
    chat_key.cleanup().unwrap();
    layout_key.cleanup().unwrap();
    check_in_fresh_process(&directory, "cleaned", revision);

    // TestDirectory's fallback cleanup ignores errors. Require removal on success.
    fs::remove_dir_all(&directory).unwrap();
    drop(dir);
    assert!(matches!(
        fs::symlink_metadata(&directory),
        Err(error) if error.kind() == ErrorKind::NotFound
    ));
    eprintln!("IARSEE_OUTBOX_PROBE_COMPLETE_V2");
}
