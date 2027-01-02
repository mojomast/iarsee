use super::*;
use crate::peers::identity::tests::FakeVault;
use std::path::PathBuf;

pub(super) struct TestDirectory(PathBuf);

impl TestDirectory {
    pub(super) fn new() -> Self {
        let mut random = [0; 16];
        SystemRandom::new().fill(&mut random).unwrap();
        let suffix = u128::from_ne_bytes(random);
        let path = std::env::temp_dir().join(format!("iarsee-rooms-test-{suffix:032x}"));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(super) fn profile(&self) -> Profile {
        rooms_profile(&self.0).unwrap()
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_error(vault: &FakeVault, profile: &Profile, create: bool) -> String {
    open_store(vault, profile, create)
        .err()
        .expect("open must fail")
}

#[test]
fn explicit_creation_does_not_promote_or_overwrite_tailcat_identity() {
    let directory = TestDirectory::new();
    let profile = directory.profile();
    let legacy = Profile::open(&directory.0).unwrap();
    let vault = FakeVault::default();
    let legacy_entry = Zeroizing::new([72; ENTRY_LEN]);
    vault.save_new(&legacy, &legacy_entry).unwrap();
    assert_ne!(profile.account, legacy.account);
    assert_ne!(profile.service, legacy.service);
    assert_eq!(open_error(&vault, &profile, false), NOT_INITIALIZED);
    assert!(matches!(vault.load(&profile), Err(IdentityError::Missing)));
    assert!(fs::read_dir(&profile.directory).unwrap().next().is_none());

    let mut store = open_store(&vault, &profile, true).unwrap();
    assert_eq!(store.commit(0, b"native rooms").unwrap(), 1);
    drop(store);
    let saved = vault.load(&profile).unwrap();
    for create in [false, true] {
        assert_eq!(
            open_store(&vault, &profile, create)
                .unwrap()
                .read()
                .unwrap(),
            Some((1, b"native rooms".to_vec()))
        );
        assert!(*vault.load(&profile).unwrap() == *saved);
    }
    assert!(*vault.load(&legacy).unwrap() == *legacy_entry);
    assert!(!profile.directory.join(STAGING).exists());
}

#[test]
fn explicit_create_resumes_each_first_setup_stage() {
    let directory = TestDirectory::new();
    let profile = directory.profile();
    let staging = profile.directory.join(STAGING);
    let vault = FakeVault::default();
    File::create_new(&staging).unwrap();
    assert_eq!(open_error(&vault, &profile, false), NOT_INITIALIZED);
    assert!(
        open_store(&vault, &profile, true)
            .unwrap()
            .read()
            .unwrap()
            .is_none()
    );

    for initialized in [false, true] {
        let directory = TestDirectory::new();
        let profile = directory.profile();
        let staging = profile.directory.join(STAGING);
        let vault = FakeVault::default();
        File::create_new(&staging).unwrap();
        let entry = new_entry().unwrap();
        vault.save_new(&profile, &entry).unwrap();
        if initialized {
            drop(open_with_key(&staging, &entry).unwrap());
        }
        assert_eq!(open_error(&vault, &profile, false), NOT_INITIALIZED);
        let resumed = open_store(&vault, &profile, true).unwrap();
        assert_eq!(resumed.read().unwrap(), None);
        assert!(*vault.load(&profile).unwrap() == *entry);
        assert!(!staging.exists());
        assert!(profile.directory.join(DATABASE).exists());
    }
}

#[test]
fn missing_key_or_database_does_not_trigger_replacement() {
    let directory = TestDirectory::new();
    let profile = directory.profile();
    let database = profile.directory.join(DATABASE);
    let vault = FakeVault::default();
    let mut store = open_store(&vault, &profile, true).unwrap();
    store.commit(0, b"keep this").unwrap();
    drop(store);
    let original = vault.load(&profile).unwrap();
    vault.forget(&profile).unwrap();
    let existing = fs::read(&database).unwrap();
    for create in [false, true] {
        assert_eq!(open_error(&vault, &profile, create), KEY_MISSING);
        assert_eq!(fs::read(&database).unwrap(), existing);
        assert!(matches!(vault.load(&profile), Err(IdentityError::Missing)));
    }

    vault.save_new(&profile, &original).unwrap();
    fs::remove_file(&database).unwrap();
    for create in [false, true] {
        assert_eq!(open_error(&vault, &profile, create), STORE_MISSING);
        assert!(!database.exists());
        assert!(*vault.load(&profile).unwrap() == *original);
    }

    // A published path replaced with pristine SQLite must not be initialized.
    let empty = rusqlite::Connection::open(&database).unwrap();
    empty.pragma_update(None, "user_version", 0).unwrap();
    drop(empty);
    let pristine = fs::read(&database).unwrap();
    assert!(!pristine.is_empty());
    assert_eq!(open_error(&vault, &profile, true), INCONSISTENT);
    assert_eq!(fs::read(database).unwrap(), pristine);
}

#[test]
fn unavailable_invalid_and_mismatched_credentials_fail_closed() {
    let directory = TestDirectory::new();
    let profile = directory.profile();
    let database = profile.directory.join(DATABASE);
    let vault = FakeVault::default();
    vault.set_unavailable(true);
    assert_eq!(open_error(&vault, &profile, true), VAULT_ERROR);
    assert!(fs::read_dir(&profile.directory).unwrap().next().is_none());
    vault.set_unavailable(false);
    drop(open_store(&vault, &profile, true).unwrap());
    let original = fs::read(&database).unwrap();
    let entry = vault.load(&profile).unwrap();

    vault.forget(&profile).unwrap();
    vault
        .save_new(&profile, &Zeroizing::new([0; ENTRY_LEN]))
        .unwrap();
    assert_eq!(open_error(&vault, &profile, true), KEY_INVALID);

    vault.forget(&profile).unwrap();
    let mut wrong = entry.clone();
    wrong[0] ^= 1;
    vault.save_new(&profile, &wrong).unwrap();
    assert_eq!(
        open_error(&vault, &profile, true),
        iarsee_private_store::Error::AuthenticationFailed.to_string()
    );
    assert_eq!(fs::read(database).unwrap(), original);
    assert!(*vault.load(&profile).unwrap() == *wrong);
}

#[test]
fn incomplete_database_without_its_key_or_with_orphan_journal_is_preserved() {
    let directory = TestDirectory::new();
    let profile = directory.profile();
    let staging = profile.directory.join(STAGING);
    let vault = FakeVault::default();
    drop(open_with_key(&staging, &new_entry().unwrap()).unwrap());
    let original = fs::read(&staging).unwrap();
    assert_eq!(open_error(&vault, &profile, true), KEY_MISSING);
    assert_eq!(fs::read(&staging).unwrap(), original);

    fs::remove_file(staging).unwrap();
    let journal = profile.directory.join(format!("{DATABASE}-journal"));
    fs::write(&journal, b"orphan journal").unwrap();
    assert_eq!(open_error(&vault, &profile, true), INCONSISTENT);
    assert_eq!(fs::read(journal).unwrap(), b"orphan journal");
    assert!(matches!(vault.load(&profile), Err(IdentityError::Missing)));
}
