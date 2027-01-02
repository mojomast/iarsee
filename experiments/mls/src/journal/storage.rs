use super::{Anchor, Error, Pin, Result, Scope, State, Zeroizing};
use iarsee_private_store::{MAX_SNAPSHOT_BYTES, Store};
use openmls_rust_crypto::RustCrypto;
use openmls_traits::{crypto::OpenMlsCrypto, types::HashType};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

/// Confidential independent evidence. The digest distinguishes forks at
/// the same store revision. Never reconstruct this from a recovered file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    revision: u64,
    digest: [u8; 32],
}

impl Checkpoint {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn new(revision: u64, bytes: &[u8]) -> Result<Self> {
        let digest = RustCrypto::default()
            .hash(HashType::Sha2_256, bytes)
            .map_err(|_| Error::Storage)?
            .try_into()
            .map_err(|_| Error::Storage)?;
        Ok(Self { revision, digest })
    }
}

/// One separately protected journal lineage per installation. Every load
/// and CAS must verify the **whole current Anchor** against independent
/// custody, including its binding to local identity, signing key, device,
/// operator, group and vault. `None` means positively verified unused slot;
/// missing, stale or unavailable evidence is an error. Serialize with MLS.
pub trait Retention {
    fn load(&self, current: &Anchor, local: &Pin) -> Result<Option<Checkpoint>>;
    /// Durable atomic CAS of the entire checkpoint. Never lower the revision
    /// or permit a second successor if the database write is interrupted.
    fn replace(
        &mut self,
        current: &Anchor,
        local: &Pin,
        expected: Option<&Checkpoint>,
        next: &Checkpoint,
    ) -> Result<()>;
    /// Check independent authenticated transport evidence binding this exact
    /// scope and ciphertext to the paired sender. Never trust envelope fields.
    fn authenticated(&self, current: &Anchor, scope: &Scope, wire: &[u8]) -> bool;
    /// Independently confirm that the vault is still at the witnessed
    /// revision, with no in-flight or ambiguous MLS transaction for this
    /// reservation. A timeout or absent output is insufficient.
    fn unstarted(&self, _current: &Anchor, _scope: &Scope) -> bool {
        false
    }
}

pub struct Journal<R> {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    pub(super) local: Pin,
    pub(super) retention: R,
    checkpoint: Option<Checkpoint>,
    stopped: bool,
}

impl<R: Retention> Journal<R> {
    fn new(
        path: &Path,
        key: [u8; 32],
        local: &Pin,
        current: &Anchor,
        retention: R,
    ) -> Result<Self> {
        let key = Zeroizing::new(key);
        Self::verify(current, local)?;
        let checkpoint = retention.load(current, local)?;
        Ok(Self {
            path: std::path::absolute(path).map_err(|_| Error::Storage)?,
            key,
            local: local.clone(),
            retention,
            checkpoint,
            stopped: false,
        })
    }

    fn verify(current: &Anchor, local: &Pin) -> Result<()> {
        if current.awaiting_registration()
            || current.view().group_id().len() != 32
            || current.view().role(local).is_none()
            || current.revision() == 0
            || current.generation() == 0
        {
            return Err(Error::Unverified);
        }
        Ok(())
    }

    pub fn create(
        path: &Path,
        key: [u8; 32],
        local: &Pin,
        current: &Anchor,
        retention: R,
    ) -> Result<Self> {
        let mut this = Self::new(path, key, local, current, retention)?;
        if this.checkpoint.is_some() || current.view().revision() != 0 {
            return Err(Error::Conflict);
        }
        File::create_new(&this.path).map_err(|_| Error::Storage)?;
        let store = Store::open(&this.path, *this.key).map_err(|_| Error::Storage)?;
        let state = State {
            version: 1,
            local: local.into(),
            view: current.view().clone(),
            revision: current.revision(),
            generation: current.generation(),
            sent: 0,
            received: vec![],
            queued: None,
            pending: None,
            history: vec![],
        };
        this.write(current, store, &state)?;
        Ok(this)
    }

    pub fn open_existing(
        path: &Path,
        key: [u8; 32],
        local: &Pin,
        current: &Anchor,
        retention: R,
    ) -> Result<Self> {
        let this = Self::new(path, key, local, current, retention)?;
        this.read(current)?;
        Ok(this)
    }

    fn store(&self) -> Result<Store> {
        Store::open_existing(&self.path, *self.key).map_err(|_| Error::Storage)
    }

    pub(super) fn read(&self, current: &Anchor) -> Result<State> {
        if self.stopped {
            return Err(Error::Uncertain);
        }
        Self::verify(current, &self.local)?;
        let expected = self.checkpoint.as_ref().ok_or(Error::Unverified)?;
        if self.retention.load(current, &self.local)?.as_ref() != Some(expected) {
            return Err(Error::Conflict);
        }
        let (revision, bytes) = self
            .store()?
            .read()
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Conflict)?;
        let bytes = Zeroizing::new(bytes);
        if Checkpoint::new(revision, &bytes)? != *expected {
            return Err(Error::Conflict);
        }
        let mut state: State = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        let view = current.view();
        if state.version != 1
            || state.local != (&self.local).into()
            || state.view.group_id() != view.group_id()
            || state.revision > current.revision()
            || state.generation > current.generation()
            || state.view.epoch() > view.epoch()
            || state.view.revision() > view.revision()
            || (state.view != *view
                && (state.view.revision() == view.revision()
                    || state.revision == current.revision()
                    || state.pending.is_some()
                    || state.queued.is_some()))
        {
            return Err(Error::Conflict);
        }
        state.view = view.clone();
        state.revision = current.revision();
        state.generation = current.generation();
        Ok(state)
    }

    pub(super) fn update<T>(
        &mut self,
        current: &Anchor,
        change: impl FnOnce(&mut State) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.read(current)?;
        let output = change(&mut state)?;
        self.write(current, self.store()?, &state)?;
        Ok(output)
    }

    fn write(&mut self, current: &Anchor, mut store: Store, state: &State) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(state).map_err(|_| Error::Invalid)?);
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Capacity);
        }
        let old = self.checkpoint.as_ref();
        let revision = old.map_or(0, Checkpoint::revision);
        let next = Checkpoint::new(revision.checked_add(1).ok_or(Error::Capacity)?, &bytes)?;
        // Claim the only acceptable successor first. A crash in this gap
        // deliberately blocks the old snapshot, even if it still decrypts.
        self.stopped = true;
        self.retention
            .replace(current, &self.local, old, &next)
            .map_err(|_| Error::Uncertain)?;
        if self
            .retention
            .load(current, &self.local)
            .map_err(|_| Error::Uncertain)?
            .as_ref()
            != Some(&next)
            || store
                .commit(revision, &bytes)
                .map_err(|_| Error::Uncertain)?
                != next.revision
        {
            return Err(Error::Uncertain);
        }
        drop(store);
        self.checkpoint = Some(next);
        self.stopped = false;
        if self.read(current).is_err() {
            self.stopped = true;
            return Err(Error::Uncertain);
        }
        Ok(())
    }
}
