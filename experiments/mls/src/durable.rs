//! Experimental native OpenMLS 0.10 vault. Use one private local path and
//! a fresh, dedicated OS-managed random key per device. The private store
//! encrypts the whole snapshot; lengths and revisions remain visible. Old
//! encrypted copies plus the vault key can recover old ratchets. Zeroization
//! here covers owned buffers, not all temporaries or OpenMLS allocations.
//!
//! Keep the expected revision independently, serialized with publication.
//! Never infer it from a database after a crash. A counter cannot detect
//! joint rollback or divergent copies at the same revision. If the external
//! checkpoint is lost or cannot be reconciled, retire the session. This is
//! an experiment, not a production freshness service or a backup protocol.
//!
//! Only trusted, side-effect-free closures may run here. Load groups and
//! signers afresh inside each transaction; propagate every MLS failure as
//! `Error::Aborted`. Never retain a group, publish from a closure, or write
//! through captured references. Rust cannot enforce those restrictions.
//! For recoverable delivery put the exact pending wire bytes (or inbox
//! result and deduplication cursor) in application state in the same call.
//! Advance the independent checkpoint before delivering returned output.
//!
//! The encrypted envelope pins the OpenMLS release line, storage trait
//! version and private row schema. Changes to entity serde formats require
//! migration review even if upstream keeps the same trait version. Opening
//! checks the envelope and row structure; concrete entities are decoded on
//! use. The caller must validate group, epoch, roster and signer bindings.
//! Limit: 4096 records, 256 KiB application data, 4 MiB total encoded.

#[path = "durable/storage.rs"]
mod storage;

use iarsee_private_store::{Error as StoreError, MAX_SNAPSHOT_BYTES, Store};
use openmls_rust_crypto::RustCrypto;
use openmls_traits::{OpenMlsProvider, storage::CURRENT_VERSION};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::File,
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

pub use storage::Storage;

pub const MAX_APPLICATION_BYTES: usize = 256 * 1024;
const FORMAT: &str = "iarsee.openmls.0.10";
const VERSION: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyExists,
    Unavailable,
    Stale,
    Unsupported,
    Invalid,
    TooLarge,
    Aborted,
    /// Stop using this handle. Never blindly retry or assume rollback.
    Uncertain,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MLS vault: {self:?}")
    }
}
impl std::error::Error for Error {}

pub struct Application {
    bytes: Zeroizing<Vec<u8>>,
    failed: bool,
}

impl Application {
    fn empty() -> Self {
        Self {
            bytes: Zeroizing::new(Vec::new()),
            failed: false,
        }
    }

    pub fn get(&self) -> &[u8] {
        &self.bytes
    }

    pub fn replace(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.failed || bytes.len() > MAX_APPLICATION_BYTES {
            self.failed = true;
            return Err(Error::TooLarge);
        }
        self.bytes = Zeroizing::new(bytes.to_vec());
        Ok(())
    }
}

/// Only the vault constructs providers. All storage operations are staged.
pub struct Provider {
    crypto: RustCrypto,
    storage: Storage,
}

impl OpenMlsProvider for Provider {
    type CryptoProvider = RustCrypto;
    type RandProvider = RustCrypto;
    type StorageProvider = Storage;
    fn crypto(&self) -> &RustCrypto {
        &self.crypto
    }
    fn rand(&self) -> &RustCrypto {
        &self.crypto
    }
    fn storage(&self) -> &Storage {
        &self.storage
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    format: String,
    version: u16,
    storage_version: u16,
    rows: Vec<storage::Row>,
    // V1 stored provider records only. V2 requires a byte array, even if empty.
    #[serde(default, deserialize_with = "application")]
    application: Option<Vec<u8>>,
}

fn application<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.application.zeroize();
    }
}

impl Snapshot {
    fn encode(rows: Vec<storage::Row>, app: &mut Application) -> Result<Zeroizing<Vec<u8>>, Error> {
        if app.failed {
            return Err(Error::TooLarge);
        }
        let snapshot = Self {
            format: FORMAT.into(),
            version: VERSION,
            storage_version: CURRENT_VERSION,
            rows,
            application: Some(std::mem::take(&mut *app.bytes)),
        };
        let mut bytes = Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *bytes, &snapshot).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Result<(Provider, Application), Error> {
        let mut snapshot: Self = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if snapshot.format != FORMAT || snapshot.storage_version != CURRENT_VERSION {
            return Err(Error::Unsupported);
        }
        let bytes = match (snapshot.version, snapshot.application.take()) {
            (1, None) => Zeroizing::new(Vec::new()),
            (VERSION, Some(bytes)) => Zeroizing::new(bytes),
            (v, mut bytes) => {
                bytes.zeroize();
                return Err(if matches!(v, 1 | VERSION) {
                    Error::Invalid
                } else {
                    Error::Unsupported
                });
            }
        };
        if bytes.len() > MAX_APPLICATION_BYTES {
            return Err(Error::TooLarge);
        }
        let storage = Storage::load(std::mem::take(&mut snapshot.rows))?;
        Ok((
            Provider {
                crypto: RustCrypto::default(),
                storage,
            },
            Application {
                bytes,
                failed: false,
            },
        ))
    }
}

pub struct Vault {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    revision: u64,
    retired: Option<Error>,
}

struct Opened {
    store: Store,
    provider: Provider,
    app: Application,
    bytes: Zeroizing<Vec<u8>>,
}

impl Vault {
    /// Exclusive creation. An interruption may leave an unusable file; never
    /// silently initialize it again. The initial committed revision is one.
    pub fn create(path: &Path, key: [u8; 32]) -> Result<Self, Error> {
        let mut vault = Self::new(path, key, 0)?;
        File::create_new(&vault.path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Error::AlreadyExists,
            _ => Error::Unavailable,
        })?;
        let store = Store::open(&vault.path, *vault.key).map_err(|_| Error::Unavailable)?;
        vault.publish(
            store,
            &Snapshot::encode(Vec::new(), &mut Application::empty())?,
        )?;
        Ok(vault)
    }

    pub fn open_existing(
        path: &Path,
        key: [u8; 32],
        expected_revision: u64,
    ) -> Result<Self, Error> {
        let vault = Self::new(path, key, expected_revision)?;
        vault.read()?;
        Ok(vault)
    }

    fn new(path: &Path, key: [u8; 32], revision: u64) -> Result<Self, Error> {
        let key = Zeroizing::new(key);
        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Err(Error::Invalid);
        }
        let path = std::path::absolute(path).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            path,
            key,
            revision,
            retired: None,
        })
    }

    /// Last verified revision. After `Uncertain` this may already be obsolete.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn read(&self) -> Result<Opened, Error> {
        if let Some(reason) = self.retired {
            return Err(reason);
        }
        let store = Store::open_existing(&self.path, *self.key).map_err(|_| Error::Unavailable)?;
        let (revision, bytes) = store
            .read()
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::Invalid)?;
        let bytes = Zeroizing::new(bytes);
        if revision != self.revision {
            return Err(Error::Stale);
        }
        let (provider, app) = Snapshot::decode(&bytes)?;
        Ok(Opened {
            store,
            provider,
            app,
            bytes,
        })
    }

    /// A successful call always advances the revision, including read-only
    /// closures. V1 upgrades only on successful commit. On abort or unwind the
    /// transaction-local provider and application state are discarded.
    pub fn transact<T>(
        &mut self,
        operation: impl FnOnce(&Provider, &mut Application) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let Opened {
            store,
            provider,
            mut app,
            ..
        } = self.read().inspect_err(|error| {
            // A later disk rollback must never revive a stale writer.
            if *error == Error::Stale {
                self.retired = Some(Error::Stale);
            }
        })?;
        let output = operation(&provider, &mut app)?;
        let candidate = Snapshot::encode(provider.storage.finish()?, &mut app)?;
        self.publish(store, &candidate)?;
        Ok(output)
    }

    fn publish(&mut self, mut store: Store, candidate: &[u8]) -> Result<(), Error> {
        self.retired = Some(Error::Uncertain);
        let next = match store.commit(self.revision, candidate) {
            Ok(next) => next,
            Err(StoreError::Conflict { .. }) => {
                self.retired = Some(Error::Stale);
                return Err(Error::Stale);
            }
            Err(_) => return Err(Error::Uncertain),
        };
        drop(store);
        let check = Self::new(&self.path, *self.key, next).map_err(|_| Error::Uncertain)?;
        let saved = check.read().map_err(|_| Error::Uncertain)?;
        if saved.bytes.as_slice() != candidate {
            return Err(Error::Uncertain);
        }
        self.revision = next;
        self.retired = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_commit_but_different_reopened_candidate_poisons_handle() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let path = dir.path().join("original");
        let fork = dir.path().join("fork");
        let key = [48; 32];
        let mut vault = Vault::create(&path, key).unwrap();
        std::fs::copy(&path, &fork).unwrap();
        let mut other = Vault::open_existing(&fork, key, 1).unwrap();
        other.transact(|_, app| app.replace(b"other")).unwrap();

        // Model a path replacement after the write connection is opened.
        // Both files will authenticate at revision 2 under the correct key.
        let Opened { store, mut app, .. } = vault.read().unwrap();
        app.replace(b"candidate").unwrap();
        let bytes = Snapshot::encode(Vec::new(), &mut app).unwrap();
        vault.path = fork;
        assert_eq!(vault.publish(store, &bytes), Err(Error::Uncertain));
        assert_eq!(vault.transact::<()>(|_, _| panic!()), Err(Error::Uncertain));
        assert_eq!(vault.revision(), 1);
        assert_eq!(
            Vault::open_existing(&path, key, 2)
                .unwrap()
                .read()
                .unwrap()
                .app
                .get(),
            b"candidate"
        );
    }
}
