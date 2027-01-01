//! Native, encrypted storage for one opaque application snapshot.
//!
//! Supply a dedicated random key from the OS vault and a path in an
//! application-private directory on a local filesystem. Only the snapshot is
//! encrypted: SQLite metadata, revisions, and snapshot lengths are visible on
//! disk. Authenticating a revision does not detect restoration of a previous
//! valid database. Keep live MLS state out of this store.
//!
//! The database format is versioned independently of the application payload.
//! Unknown database formats are rejected; application payload migrations should
//! read and decode first, then write the migrated bytes with a revision check.
//! There is no legacy plaintext import or in-place key rotation.

#![cfg(not(target_family = "wasm"))]

use std::{fmt, mem, path::Path, time::Duration};

use ring::{
    aead::{self, AES_256_GCM, Aad, LessSafeKey, Nonce},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior, config::DbConfig, limits::Limit, params,
    types::ValueRef,
};
use zeroize::{Zeroize, Zeroizing};

/// Maximum size of an application snapshot in bytes.
pub const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

const APPLICATION_ID: i64 = 0x4941_5250; // IARP
const FORMAT_VERSION: i64 = 1;
const SCHEMA: &str = "CREATE TABLE snapshot (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    sealed BLOB NOT NULL
) STRICT";

const SALT_LEN: usize = 32;
const TAG_LEN: usize = 16; // AES-GCM's full authentication tag.
const MAX_SEALED_BYTES: usize = MAX_SNAPSHOT_BYTES + SALT_LEN + TAG_LEN;

#[derive(Debug)]
pub enum Error {
    InvalidPath,
    Database(rusqlite::Error),
    UnsupportedFormat,
    UnsupportedJournalMode,
    InvalidSnapshot,
    AuthenticationFailed,
    EncryptionFailed,
    SnapshotTooLarge,
    RevisionExhausted,
    Conflict { expected: u64, actual: u64 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("private store requires a database file path"),
            Self::Database(_) => f.write_str("private store database operation failed"),
            Self::UnsupportedFormat => f.write_str("unrecognized private store database format"),
            Self::UnsupportedJournalMode => {
                f.write_str("private store requires SQLite DELETE journaling")
            }
            Self::InvalidSnapshot => f.write_str("private store snapshot is missing or malformed"),
            Self::AuthenticationFailed => {
                f.write_str("private store snapshot authentication failed")
            }
            Self::EncryptionFailed => f.write_str("private store snapshot encryption failed"),
            Self::SnapshotTooLarge => {
                write!(
                    f,
                    "private store snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes"
                )
            }
            Self::RevisionExhausted => f.write_str("private store revision limit reached"),
            Self::Conflict { expected, actual } => {
                write!(
                    f,
                    "private store expected revision {expected}, found {actual}"
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

pub struct Store {
    connection: Connection,
    key: Zeroizing<[u8; 32]>,
}

impl Store {
    /// Open or initialize a store using the injected vault key. An initialized
    /// empty store also authenticates its key.
    pub fn open(path: &Path, mut key: [u8; 32]) -> Result<Self, Error> {
        Self::open_inner(path, &mut key, true)
    }

    /// Open an existing store without creating a file or initializing a schema.
    /// SQLite may recover a hot journal before the snapshot is authenticated.
    /// An authenticated revision zero is valid.
    pub fn open_existing(path: &Path, mut key: [u8; 32]) -> Result<Self, Error> {
        Self::open_inner(path, &mut key, false)
    }

    fn open_inner(path: &Path, key: &mut [u8; 32], create: bool) -> Result<Self, Error> {
        let mut vault_key = Zeroizing::new([0; 32]);
        vault_key.copy_from_slice(key);
        key.zeroize();

        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Err(Error::InvalidPath);
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut connection = Connection::open_with_flags(path, flags)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        // Reject a foreign WAL database without checkpointing it on close.
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        connection.pragma_update(None, "trusted_schema", "OFF")?;
        connection.pragma_update(None, "synchronous", "EXTRA")?;
        // Allow record overhead while bounding SQLite's row allocations.
        connection.set_limit(
            Limit::SQLITE_LIMIT_LENGTH,
            (MAX_SEALED_BYTES + 65536) as i32,
        )?;

        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if check_schema(&tx)? {
            snapshot(&tx, &vault_key)?;
        } else if create {
            tx.execute(SCHEMA, [])?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", FORMAT_VERSION)?;
            tx.execute(
                "INSERT INTO snapshot (id, revision, sealed) VALUES (1, 0, ?1)",
                [seal(&vault_key, 0, &[])?.as_slice()],
            )?;
        } else {
            return Err(Error::UnsupportedFormat);
        }
        tx.commit()?;
        Ok(Self {
            connection,
            key: vault_key,
        })
    }

    /// Read the current revision and plaintext. `None` is the initial revision
    /// 0; a committed zero-length payload still returns `Some`. The caller
    /// owns the returned plaintext and is responsible for clearing it.
    pub fn read(&self) -> Result<Option<(u64, Vec<u8>)>, Error> {
        let tx = self.connection.unchecked_transaction()?;
        require_schema(&tx)?;
        let (revision, mut bytes) = snapshot(&tx, &self.key)?;
        tx.commit()?;
        Ok((revision != 0).then(|| (revision as u64, mem::take(&mut *bytes))))
    }

    /// Atomically replace the snapshot if `expected_revision` still matches.
    /// On a conflict, read and reconcile before retrying. After an interrupted
    /// or ambiguous commit, reopen and read the recovered revision.
    pub fn commit(&mut self, expected_revision: u64, bytes: &[u8]) -> Result<u64, Error> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::SnapshotTooLarge);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_schema(&tx)?;
        let (current, _) = snapshot(&tx, &self.key)?;
        if current as u64 != expected_revision {
            return Err(Error::Conflict {
                expected: expected_revision,
                actual: current as u64,
            });
        }
        let next = current.checked_add(1).ok_or(Error::RevisionExhausted)?;
        tx.execute(
            "UPDATE snapshot SET revision = ?1, sealed = ?2 WHERE id = 1",
            params![next, seal(&self.key, next, bytes)?.as_slice()],
        )?;
        tx.commit()?;
        Ok(next as u64)
    }
}

// False means an uninitialized database; any unfamiliar existing layout fails.
fn check_schema(connection: &Connection) -> Result<bool, Error> {
    let journal_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if journal_mode != "delete" {
        return Err(Error::UnsupportedJournalMode);
    }
    let application_id: i64 =
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let (objects, recognized): (i64, i64) = connection.query_row(
        "SELECT count(*), count(*) FILTER (
            WHERE type = 'table' AND name = 'snapshot' AND sql = ?1
        ) FROM sqlite_schema",
        [SCHEMA],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    match (application_id, version, objects, recognized) {
        (0, 0, 0, 0) => {
            // A schema can be empty after a DROP while pages retain old data.
            let free_pages: i64 =
                connection.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
            let schema_version: i64 =
                connection.pragma_query_value(None, "schema_version", |row| row.get(0))?;
            if free_pages != 0 || schema_version != 0 {
                return Err(Error::UnsupportedFormat);
            }
            Ok(false)
        }
        (APPLICATION_ID, FORMAT_VERSION, 1, 1) => Ok(true),
        _ => Err(Error::UnsupportedFormat),
    }
}

fn require_schema(connection: &Connection) -> Result<(), Error> {
    if !check_schema(connection)? {
        return Err(Error::UnsupportedFormat);
    }
    Ok(())
}

fn snapshot(connection: &Connection, key: &[u8; 32]) -> Result<(i64, Zeroizing<Vec<u8>>), Error> {
    let mut statement = connection.prepare("SELECT revision, sealed FROM snapshot WHERE id = 1")?;
    let mut rows = statement.query([])?;
    let row = rows.next()?.ok_or(Error::InvalidSnapshot)?;
    let revision: i64 = row.get(0)?;
    let ValueRef::Blob(sealed) = row.get_ref(1)? else {
        return Err(Error::InvalidSnapshot);
    };
    if revision < 0 || !(SALT_LEN + TAG_LEN..=MAX_SEALED_BYTES).contains(&sealed.len()) {
        return Err(Error::InvalidSnapshot);
    }
    let (salt, ciphertext) = sealed.split_at(SALT_LEN);
    let mut bytes = Zeroizing::new(ciphertext.to_vec());
    let length = snapshot_key(key, salt)?
        .open_in_place(
            Nonce::assume_unique_for_key([0; aead::NONCE_LEN]),
            Aad::from(revision.to_be_bytes()),
            &mut bytes,
        )
        .map_err(|_| Error::AuthenticationFailed)?
        .len();
    if revision == 0 && length != 0 {
        return Err(Error::InvalidSnapshot);
    }
    bytes.truncate(length);
    Ok((revision, bytes))
}

fn seal(key: &[u8; 32], revision: i64, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut salt = [0; SALT_LEN];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| Error::EncryptionFailed)?;

    let mut sealed = Zeroizing::new(Vec::with_capacity(SALT_LEN + bytes.len() + TAG_LEN));
    sealed.extend_from_slice(&salt);
    sealed.extend_from_slice(bytes);
    let tag = snapshot_key(key, &salt)?
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key([0; aead::NONCE_LEN]),
            Aad::from(revision.to_be_bytes()),
            &mut sealed[SALT_LEN..],
        )
        .map_err(|_| Error::EncryptionFailed)?;
    sealed.extend_from_slice(tag.as_ref());
    Ok(sealed)
}

fn snapshot_key(key: &[u8; 32], salt: &[u8]) -> Result<LessSafeKey, Error> {
    // Each seal gets a fresh random salt and thus an independent AEAD key.
    // The fixed nonce is used once per derived key, even across failed commits
    // and database restores. The HKDF label binds keys to this format and use.
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(key);
    let info: &[&[u8]] = &[b"iarsee-private-store/snapshot/v1"];
    let okm = prk
        .expand(info, &AES_256_GCM)
        .map_err(|_| Error::EncryptionFailed)?;
    Ok(LessSafeKey::new(okm.into()))
}

#[cfg(test)]
mod tests;
