use super::{ENTRY_LEN, Entry, IdentityError, Profile, Vault, vault};
use iarsee_private_store::Store;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File},
    io::ErrorKind,
    path::Path,
};
use zeroize::Zeroizing;

const SERVICE: &str = "com.mojomast.iarsee.native-rooms.v1";
const KEY_TAG: &[u8; 32] = b"iarsee-native-rooms-store-key-v1";
const DATABASE: &str = "native-rooms.sqlite3";
const STAGING: &str = "native-rooms.pending.sqlite3";

const PROFILE_ERROR: &str = "The local iarsee data profile is unavailable.";
const VAULT_ERROR: &str = "The system vault is unavailable for the native rooms store.";
const KEY_MISSING: &str = "The native rooms store key is missing from the system vault.";
const KEY_INVALID: &str = "The saved native rooms store key is invalid.";
const STORE_MISSING: &str = "The native rooms database is missing.";
const NOT_INITIALIZED: &str = "The native rooms store has not finished setup.";
const INCONSISTENT: &str = "The native rooms database files are inconsistent.";

/// Open the local native rooms snapshot store. Call on a blocking worker.
/// Only explicit creation can start or resume first setup.
pub(crate) fn native_store(create: bool) -> Result<Store, String> {
    let directory = crate::platform::data_dir();
    if create {
        fs::create_dir_all(&directory).map_err(|_| PROFILE_ERROR)?;
    }

    let profile = rooms_profile(&directory).map_err(|_| PROFILE_ERROR)?;
    vault::Native
        .with_profile(&profile, || open_store(&vault::Native, &profile, create))
        .map_err(|_| VAULT_ERROR)?
}

fn rooms_profile(directory: &Path) -> Result<Profile, IdentityError> {
    let mut profile = Profile::open(directory)?;
    profile.account.push_str(".native-rooms");
    profile.service = SERVICE;
    #[cfg(target_os = "linux")]
    {
        profile.label = "iarsee native rooms store key";
    }
    Ok(profile)
}

// The profile lock covers this entire operation, including vault access.
fn open_store(vault: &impl Vault, profile: &Profile, create: bool) -> Result<Store, String> {
    let database = profile.directory.join(DATABASE);
    let staging = profile.directory.join(STAGING);
    let database_len = file_len(&database)?;
    let staging_len = file_len(&staging)?;
    let entry = match vault.load(profile) {
        Ok(entry) if &entry[32..] == KEY_TAG => Some(entry),
        Ok(_) | Err(IdentityError::Invalid) => return Err(KEY_INVALID.into()),
        Err(IdentityError::Missing) => None,
        Err(_) => return Err(VAULT_ERROR.into()),
    };

    if let Some(length) = database_len {
        let entry = entry.ok_or(KEY_MISSING)?;
        if length == 0 || staging_len.is_some() {
            return Err(INCONSISTENT.into());
        }
        return open_published(&database, &entry);
    }
    if has_sidecars(&profile.directory, DATABASE)? {
        return Err(INCONSISTENT.into());
    }

    if entry.is_some() && staging_len.is_none() {
        return Err(STORE_MISSING.into());
    }
    if entry.is_none()
        && (staging_len.is_some_and(|length| length != 0)
            || has_sidecars(&profile.directory, STAGING)?)
    {
        return Err(KEY_MISSING.into());
    }
    if !create {
        return Err(NOT_INITIALIZED.into());
    }

    // Reserve the staging path durably before storing the key. SQLite only
    // initializes the staging file. Its presence distinguishes a resumable
    // setup from loss of an already published database.
    let entry = match entry {
        Some(entry) => entry,
        None => {
            if staging_len.is_none() {
                File::create_new(&staging)
                    .and_then(|file| file.sync_all())
                    .map_err(|_| PROFILE_ERROR)?;
            }
            sync_directory(&profile.directory)?;
            let entry = new_entry()?;
            vault.save_new(profile, &entry).map_err(|_| VAULT_ERROR)?;
            entry
        }
    };
    let store = open_with_key(&staging, &entry)?;
    if store.read().map_err(|error| error.to_string())?.is_some() {
        return Err(INCONSISTENT.into());
    }
    drop(store);
    if has_sidecars(&profile.directory, STAGING)? || file_len(&database)?.is_some() {
        return Err(INCONSISTENT.into());
    }
    publish(&staging, &database)?;
    sync_directory(&profile.directory)?;
    open_published(&database, &entry)
}

fn new_entry() -> Result<Entry, String> {
    let mut entry = Zeroizing::new([0; ENTRY_LEN]);
    SystemRandom::new()
        .fill(&mut entry[..32])
        .map_err(|_| "Could not generate the native rooms store key.")?;
    entry[32..].copy_from_slice(KEY_TAG);
    Ok(entry)
}

fn open_published(path: &Path, entry: &Entry) -> Result<Store, String> {
    // Store::open can initialize a pristine SQLite file. A published path
    // must already have a schema, including after SQLite journal recovery.
    use rusqlite::{Connection, OpenFlags, config::DbConfig};
    let check = || -> rusqlite::Result<bool> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        connection.pragma_update(None, "trusted_schema", "OFF")?;
        connection.pragma_update(None, "synchronous", "EXTRA")?;
        connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |row| {
            row.get(0)
        })
    };
    if !check().map_err(|_| INCONSISTENT)? {
        return Err(INCONSISTENT.into());
    }
    open_with_key(path, entry)
}

fn open_with_key(path: &Path, entry: &Entry) -> Result<Store, String> {
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&entry[..32]);
    Store::open(path, *key).map_err(|error| error.to_string())
}

fn file_len(path: &Path) -> Result<Option<u64>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
        Ok(_) => Err(INCONSISTENT.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(PROFILE_ERROR.into()),
    }
}

fn has_sidecars(directory: &Path, name: &str) -> Result<bool, String> {
    for suffix in ["-journal", "-wal", "-shm"] {
        if file_len(&directory.join(format!("{name}{suffix}")))?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let from: Vec<_> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<_> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // Without MOVEFILE_REPLACE_EXISTING the destination must not exist.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(PROFILE_ERROR.into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish(from: &Path, to: &Path) -> Result<(), String> {
    // The directory lock serializes publication by all iarsee instances.
    fs::rename(from, to).map_err(|_| PROFILE_ERROR.into())
}

fn sync_directory(directory: &Path) -> Result<(), String> {
    #[cfg(unix)]
    File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| PROFILE_ERROR)?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(test)]
mod tests;
