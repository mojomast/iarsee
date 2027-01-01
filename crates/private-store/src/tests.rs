use super::*;
use std::{fs, path::PathBuf, process::Command, sync::Barrier, thread};

const KEY: [u8; 32] = [73; 32];
const WRONG_KEY: [u8; 32] = [74; 32];
const OLD: &[u8] = b"profile/draft/outbox snapshot before interruption";
const NEW: &[u8] = b"profile/draft/outbox snapshot during interruption";

fn database() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = directory.path().join("snapshot.sqlite");
    (directory, path)
}

#[test]
fn existing_only_never_creates_or_initializes_a_database() {
    let (directory, path) = database();
    assert!(Store::open_existing(&path, KEY).is_err());
    assert!(fs::read_dir(directory.path()).unwrap().next().is_none());

    fs::File::create_new(&path).unwrap();
    assert!(matches!(
        Store::open_existing(&path, KEY),
        Err(Error::UnsupportedFormat)
    ));
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);

    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 0)
        .unwrap();
    let pristine = fs::read(&path).unwrap();
    assert!(!pristine.is_empty());
    assert!(matches!(
        Store::open_existing(&path, KEY),
        Err(Error::UnsupportedFormat)
    ));
    assert!(fs::read(&path).unwrap() == pristine);

    let invalid = [0x42; 512];
    fs::write(&path, invalid).unwrap();
    assert!(Store::open_existing(&path, KEY).is_err());
    assert!(fs::read(&path).unwrap() == invalid);
}

#[test]
fn existing_only_requires_an_authenticated_snapshot_even_at_revision_zero() {
    let (_directory, path) = database();
    drop(Store::open(&path, KEY).unwrap());
    assert!(matches!(
        Store::open_existing(&path, WRONG_KEY),
        Err(Error::AuthenticationFailed)
    ));
    let store = Store::open_existing(&path, KEY).unwrap();
    assert!(store.read().unwrap().is_none());
    store
        .connection
        .execute("DELETE FROM snapshot", [])
        .unwrap();
    drop(store);
    let schema_only = fs::read(&path).unwrap();
    assert!(matches!(
        Store::open_existing(&path, KEY),
        Err(Error::InvalidSnapshot)
    ));
    assert!(fs::read(&path).unwrap() == schema_only);
}

#[test]
fn round_trip_and_empty_store_key_verification() {
    let (_directory, path) = database();
    let mut store = Store::open(&path, KEY).unwrap();
    assert_eq!(store.read().unwrap(), None);
    assert!(matches!(
        Store::open(&path, WRONG_KEY),
        Err(Error::AuthenticationFailed)
    ));
    assert_eq!(store.commit(0, OLD).unwrap(), 1);
    drop(store);

    assert!(matches!(
        Store::open(&path, WRONG_KEY),
        Err(Error::AuthenticationFailed)
    ));
    let mut reopened = Store::open(&path, KEY).unwrap();
    assert_eq!(reopened.read().unwrap(), Some((1, OLD.to_vec())));
    assert_eq!(reopened.commit(1, &[]).unwrap(), 2);
    assert_eq!(reopened.read().unwrap(), Some((2, Vec::new())));
}

#[test]
fn two_writers_cannot_commit_the_same_revision() {
    let (_directory, path) = database();
    let mut first = Store::open(&path, KEY).unwrap();
    let mut second = Store::open(&path, KEY).unwrap();
    let ready = Barrier::new(2);
    let (a, b) = thread::scope(|threads| {
        let a = threads.spawn(|| {
            ready.wait();
            first.commit(0, OLD)
        });
        let b = threads.spawn(|| {
            ready.wait();
            second.commit(0, NEW)
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    let winner = match (a, b) {
        (
            Ok(1),
            Err(Error::Conflict {
                expected: 0,
                actual: 1,
            }),
        ) => OLD,
        (
            Err(Error::Conflict {
                expected: 0,
                actual: 1,
            }),
            Ok(1),
        ) => NEW,
        other => panic!("unexpected writer results: {other:?}"),
    };
    assert_eq!(first.read().unwrap(), Some((1, winner.to_vec())));
    assert_eq!(second.commit(1, NEW).unwrap(), 2);
    assert_eq!(first.read().unwrap(), Some((2, NEW.to_vec())));
}

#[test]
fn enforces_payload_and_revision_bounds() {
    let (_directory, path) = database();
    let mut store = Store::open(&path, KEY).unwrap();
    let too_large = vec![1; MAX_SNAPSHOT_BYTES + 1];
    assert!(matches!(
        store.commit(0, &too_large),
        Err(Error::SnapshotTooLarge)
    ));
    assert_eq!(store.read().unwrap(), None);
    let largest = &too_large[..MAX_SNAPSHOT_BYTES];
    assert_eq!(store.commit(0, largest).unwrap(), 1);
    assert_eq!(store.read().unwrap().unwrap().1, largest);

    let sealed = seal(&KEY, i64::MAX, OLD).unwrap();
    store
        .connection
        .execute(
            "UPDATE snapshot SET revision = ?1, sealed = ?2",
            params![i64::MAX, sealed.as_slice()],
        )
        .unwrap();
    assert!(matches!(
        store.commit(i64::MAX as u64, NEW),
        Err(Error::RevisionExhausted)
    ));
    assert_eq!(store.read().unwrap(), Some((i64::MAX as u64, OLD.to_vec())));
}

#[test]
fn refuses_tampered_ciphertext_revision_and_missing_snapshot() {
    let (_directory, path) = database();
    let mut store = Store::open(&path, KEY).unwrap();
    store.commit(0, OLD).unwrap();
    let mut sealed: Vec<u8> = store
        .connection
        .query_row("SELECT sealed FROM snapshot", [], |row| row.get(0))
        .unwrap();
    sealed[SALT_LEN] ^= 1;
    store
        .connection
        .execute("UPDATE snapshot SET sealed = ?1", [sealed])
        .unwrap();
    assert!(matches!(store.read(), Err(Error::AuthenticationFailed)));
    assert!(matches!(
        store.commit(1, NEW),
        Err(Error::AuthenticationFailed)
    ));

    let sealed = seal(&KEY, 1, OLD).unwrap();
    store
        .connection
        .execute(
            "UPDATE snapshot SET revision = 2, sealed = ?1",
            [sealed.as_slice()],
        )
        .unwrap();
    assert!(matches!(store.read(), Err(Error::AuthenticationFailed)));
    store
        .connection
        .execute("DELETE FROM snapshot", [])
        .unwrap();
    assert!(matches!(store.read(), Err(Error::InvalidSnapshot)));
    assert!(matches!(store.commit(0, NEW), Err(Error::InvalidSnapshot)));
    drop(store);
    assert!(matches!(
        Store::open(&path, KEY),
        Err(Error::InvalidSnapshot)
    ));
}

#[test]
fn refuses_legacy_plaintext_database_without_modifying_it() {
    let (_directory, path) = database();
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute("CREATE TABLE legacy (bytes BLOB)", [])
        .unwrap();
    legacy
        .execute("INSERT INTO legacy VALUES (?1)", [OLD])
        .unwrap();
    drop(legacy);
    let original = fs::read(&path).unwrap();
    assert!(matches!(
        Store::open(&path, KEY),
        Err(Error::UnsupportedFormat)
    ));
    assert_eq!(fs::read(&path).unwrap(), original);

    let legacy = Connection::open(&path).unwrap();
    legacy.pragma_update(None, "secure_delete", "OFF").unwrap();
    legacy.execute("DROP TABLE legacy", []).unwrap();
    drop(legacy);
    let original = fs::read(&path).unwrap();
    assert!(matches!(
        Store::open(&path, KEY),
        Err(Error::UnsupportedFormat)
    ));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn refuses_wal_database_without_checkpointing() {
    let (_directory, path) = database();
    let legacy = Connection::open(&path).unwrap();
    legacy
        .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
    legacy
        .execute("CREATE TABLE legacy (bytes BLOB)", [])
        .unwrap();
    legacy
        .execute("INSERT INTO legacy VALUES (?1)", [OLD])
        .unwrap();
    drop(legacy);
    let wal = path.with_file_name("snapshot.sqlite-wal");
    let original = fs::read(&path).unwrap();
    let original_wal = fs::read(&wal).unwrap();
    assert!(matches!(
        Store::open(&path, KEY),
        Err(Error::UnsupportedJournalMode)
    ));
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(wal).unwrap(), original_wal);
}

#[test]
fn newer_format_blocks_open_handles_and_reopen_without_modifying_data() {
    let (_directory, path) = database();
    let mut store = Store::open(&path, KEY).unwrap();
    store.commit(0, OLD).unwrap();
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", FORMAT_VERSION + 1)
        .unwrap();
    let original = fs::read(&path).unwrap();
    assert!(matches!(store.read(), Err(Error::UnsupportedFormat)));
    assert!(matches!(
        store.commit(1, NEW),
        Err(Error::UnsupportedFormat)
    ));
    assert!(matches!(
        Store::open(&path, KEY),
        Err(Error::UnsupportedFormat)
    ));
    assert_eq!(fs::read(&path).unwrap(), original);

    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", FORMAT_VERSION)
        .unwrap();
    assert_eq!(
        Store::open(&path, KEY).unwrap().read().unwrap(),
        Some((1, OLD.to_vec()))
    );
}

#[test]
fn equivalent_plaintext_uses_distinct_salts_and_ciphertext() {
    let first = seal(&KEY, 1, OLD).unwrap();
    let retry = seal(&KEY, 1, OLD).unwrap();
    assert_ne!(&first[..SALT_LEN], &retry[..SALT_LEN]);
    assert_ne!(&first[SALT_LEN..], &retry[SALT_LEN..]);
}

#[test]
fn recovers_from_process_exit_with_hot_ciphertext_only_journal() {
    let (_directory, path) = database();
    let original = OLD.repeat(8192);
    let mut store = Store::open(&path, KEY).unwrap();
    store.commit(0, &original).unwrap();
    drop(store);
    let committed = fs::read(&path).unwrap();

    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::interrupted_writer"])
        .env("IARSEE_TEST_INTERRUPTED_STORE", &path)
        .status()
        .unwrap();
    assert!(status.success());

    let journal_path = path.with_file_name("snapshot.sqlite-journal");
    let journal = fs::read(&journal_path).unwrap();
    // SQLite's rollback-journal magic is written after the journal is synced.
    assert_eq!(
        &journal[..8],
        &[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]
    );
    let interrupted_db = fs::read(&path).unwrap();
    assert_ne!(
        interrupted_db, committed,
        "writer must have spilled dirty pages"
    );
    for artifact in [&committed, &interrupted_db, &journal] {
        for marker in [OLD, NEW, KEY.as_slice()] {
            assert!(!artifact.windows(marker.len()).any(|bytes| bytes == marker));
        }
    }

    let mut recovered = Store::open_existing(&path, KEY).unwrap();
    assert_eq!(recovered.read().unwrap(), Some((1, original)));
    assert!(!journal_path.exists());
    assert_eq!(recovered.commit(1, NEW).unwrap(), 2);
    drop(recovered);
    assert_eq!(
        Store::open(&path, KEY).unwrap().read().unwrap(),
        Some((2, NEW.to_vec()))
    );
}

#[test]
fn interrupted_writer() {
    let Some(path) = std::env::var_os("IARSEE_TEST_INTERRUPTED_STORE") else {
        return;
    };
    let mut store = Store::open(Path::new(&path), KEY).unwrap();
    store
        .connection
        .pragma_update(None, "cache_size", 5)
        .unwrap();
    let tx = store
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let sealed = seal(&KEY, 2, &NEW.repeat(8192)).unwrap();
    tx.execute(
        "UPDATE snapshot SET revision = 2, sealed = ?1",
        [sealed.as_slice()],
    )
    .unwrap();
    // Exit with the write and file handles live, bypassing Rust/SQLite rollback.
    std::process::exit(0);
}
