//! Native vault credentials scoped to the local iarsee data profile.
use super::{Identity, NetworkLease, PeerService};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

pub(crate) mod provider;
mod rooms;
mod vault;

pub(crate) use rooms::{
    copies, definitions, group_custody, group_keys, mailbox, mailbox_preferences, native_store,
    outbox, room_layout,
};

const ENTRY_LEN: usize = 64;
type Entry = Zeroizing<[u8; ENTRY_LEN]>;

struct Profile {
    directory: std::path::PathBuf,
    account: String,
    service: &'static str,
    #[cfg(target_os = "linux")]
    label: &'static str,
}

impl Profile {
    fn open(directory: &Path) -> Result<Self, IdentityError> {
        let directory = fs::canonicalize(directory).map_err(|_| IdentityError::Profile)?;
        let account = format!(
            "{:x}",
            Sha256::digest(directory.as_os_str().as_encoded_bytes())
        );
        Ok(Self {
            directory,
            account,
            service: "com.mojomast.iarsee.tailcat.v1",
            #[cfg(target_os = "linux")]
            label: "iarsee Tailcat device identity",
        })
    }
}

trait Vault {
    // The caller holds the profile lock. A backend without compare-and-replace
    // support must refuse instead of deleting and recreating the credential.
    fn replace(&self, _: &Profile, _: &Entry, _: &Entry) -> Result<(), IdentityError> {
        Err(IdentityError::Vault)
    }
    fn save_new(&self, profile: &Profile, entry: &Entry) -> Result<(), IdentityError>;
    fn load(&self, profile: &Profile) -> Result<Entry, IdentityError>;
    fn forget(&self, profile: &Profile) -> Result<(), IdentityError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IdentityError {
    Busy,
    Exists,
    Missing,
    Invalid,
    Profile,
    Vault,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "Finish or close the contact or group session first.",
            Self::Exists => "This profile already has a saved identity. Restore it or explicitly forget it.",
            Self::Missing => "No saved Tailcat identity was found for this profile.",
            Self::Invalid => "The saved Tailcat identity is invalid. Your current key was kept.",
            Self::Profile => "The local iarsee data profile is unavailable.",
            Self::Vault => "The system vault is locked, unavailable, or denied access. Your current key was kept.",
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    Save,
    Restore,
    Forget,
}

enum Change {
    Saved,
    Restored(Identity),
    Forgotten(Identity),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Saved,
    Restored { changed: bool },
    Forgotten,
}

fn operate(
    vault: &impl Vault,
    profile: &Profile,
    current: &Identity,
    operation: Operation,
) -> Result<Change, IdentityError> {
    match operation {
        Operation::Save => {
            let secret = Zeroizing::new(current.export_secret());
            let mut entry = Zeroizing::new([0; ENTRY_LEN]);
            entry[..32].copy_from_slice(&secret[..]);
            entry[32..].copy_from_slice(&current.public_key().to_bytes());
            vault.save_new(profile, &entry)?;
            Ok(Change::Saved)
        }
        Operation::Restore => {
            let entry = vault.load(profile)?;
            let mut secret = Zeroizing::new([0; 32]);
            secret.copy_from_slice(&entry[..32]);
            let identity = Identity::from_secret(*secret).map_err(|_| IdentityError::Invalid)?;
            if identity.public_key().to_bytes() != entry[32..] {
                return Err(IdentityError::Invalid);
            }
            Ok(Change::Restored(identity))
        }
        Operation::Forget => {
            let replacement = Identity::generate();
            vault.forget(profile)?;
            Ok(Change::Forgotten(replacement))
        }
    }
}

pub(crate) struct PendingIdentity {
    lease: NetworkLease,
    result: oneshot::Receiver<Result<Change, IdentityError>>,
}

impl PeerService {
    pub(crate) fn begin_identity(
        &self,
        operation: Operation,
    ) -> Result<PendingIdentity, IdentityError> {
        let directory = crate::platform::data_dir();
        self.begin_identity_work(move |current| {
            if matches!(operation, Operation::Save) {
                fs::create_dir_all(&directory).map_err(|_| IdentityError::Profile)?;
            }
            let profile = Profile::open(&directory)?;
            vault::Native.with_profile(&profile, || {
                operate(&vault::Native, &profile, &current, operation)
            })?
        })
    }

    fn begin_identity_work(
        &self,
        work: impl FnOnce(Identity) -> Result<Change, IdentityError> + Send + 'static,
    ) -> Result<PendingIdentity, IdentityError> {
        let active = self.active.lock().unwrap();
        if active.is_some() {
            return Err(IdentityError::Busy);
        }
        let lease = NetworkLease::acquire(&self.network_in_use).map_err(|_| IdentityError::Busy)?;
        let current = self.identity.clone();
        let (send, result) = oneshot::channel();
        self.runtime.spawn_blocking(move || {
            let _ = send.send(work(current));
        });
        Ok(PendingIdentity { lease, result })
    }

    pub(crate) fn poll_identity(
        &mut self,
        pending: &mut PendingIdentity,
    ) -> Option<Result<Outcome, IdentityError>> {
        use oneshot::error::TryRecvError;
        let change = match pending.result.try_recv() {
            Ok(Ok(change)) => change,
            Ok(Err(error)) => return Some(Err(error)),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Closed) => return Some(Err(IdentityError::Vault)),
        };
        Some(Ok(match change {
            Change::Saved => Outcome::Saved,
            Change::Restored(identity) => {
                let changed = identity != self.identity;
                if changed {
                    self.install_identity(identity, &mut pending.lease);
                }
                Outcome::Restored { changed }
            }
            Change::Forgotten(identity) => {
                self.install_identity(identity, &mut pending.lease);
                Outcome::Forgotten
            }
        }))
    }

    fn install_identity(&mut self, identity: Identity, lease: &mut NetworkLease) {
        // Leave the old lease permanently occupied so a stale GroupService
        // cannot connect using its clone of the previous identity.
        let new_network = Arc::new(AtomicBool::new(true));
        self.network_in_use = new_network.clone();
        lease.0 = new_network;
        self.partial = Default::default();
        self.identity = identity;
    }
}

#[cfg(test)]
mod tests;
