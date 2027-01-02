use super::*;
use crate::peers::{PeerError, format_key};
use std::{collections::HashMap, sync::Mutex, time::Duration};

#[derive(Default)]
pub(super) struct FakeVault(Mutex<FakeState>);

#[derive(Default)]
struct FakeState {
    entries: HashMap<(&'static str, String), Entry>,
    unavailable: bool,
}

impl FakeVault {
    fn access(&self) -> Result<std::sync::MutexGuard<'_, FakeState>, IdentityError> {
        let state = self.0.lock().unwrap();
        if state.unavailable {
            return Err(IdentityError::Vault);
        }
        Ok(state)
    }

    pub(super) fn set_unavailable(&self, unavailable: bool) {
        self.0.lock().unwrap().unavailable = unavailable;
    }
}

impl Vault for FakeVault {
    fn replace(&self, profile: &Profile, old: &Entry, new: &Entry) -> Result<(), IdentityError> {
        let mut state = self.access()?;
        let slot = state
            .entries
            .get_mut(&(profile.service, profile.account.clone()))
            .ok_or(IdentityError::Missing)?;
        if slot != old {
            return Err(IdentityError::Invalid);
        }
        *slot = new.clone();
        Ok(())
    }
    fn save_new(&self, profile: &Profile, entry: &Entry) -> Result<(), IdentityError> {
        use std::collections::hash_map::Entry as Slot;
        match self
            .access()?
            .entries
            .entry((profile.service, profile.account.clone()))
        {
            Slot::Occupied(_) => Err(IdentityError::Exists),
            Slot::Vacant(slot) => {
                slot.insert(entry.clone());
                Ok(())
            }
        }
    }

    fn load(&self, profile: &Profile) -> Result<Entry, IdentityError> {
        self.access()?
            .entries
            .get(&(profile.service, profile.account.clone()))
            .cloned()
            .ok_or(IdentityError::Missing)
    }

    fn forget(&self, profile: &Profile) -> Result<(), IdentityError> {
        self.access()?
            .entries
            .remove(&(profile.service, profile.account.clone()))
            .map(|_| ())
            .ok_or(IdentityError::Missing)
    }
}

fn begin(
    service: &PeerService,
    vault: &Arc<FakeVault>,
    operation: Operation,
) -> Result<PendingIdentity, IdentityError> {
    let vault = vault.clone();
    service.begin_identity_work(move |current| {
        let profile = Profile::open(Path::new("."))?;
        operate(&*vault, &profile, &current, operation)
    })
}

async fn complete(
    service: &mut PeerService,
    mut pending: PendingIdentity,
) -> Result<Outcome, IdentityError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(result) = service.poll_identity(&mut pending) {
                break result;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("fake vault completes")
}

async fn apply(
    service: &mut PeerService,
    vault: &Arc<FakeVault>,
    operation: Operation,
) -> Result<Outcome, IdentityError> {
    let pending = begin(service, vault, operation)?;
    complete(service, pending).await
}

#[tokio::test]
async fn opts_in_restores_offline_and_retires_old_group_services() {
    let vault = Arc::new(FakeVault::default());
    let (mut original, _original_events) = PeerService::new(&tokio::runtime::Handle::current());
    let key = original.public_key();
    assert!(vault.access().unwrap().entries.is_empty());
    assert_eq!(
        apply(&mut original, &vault, Operation::Save).await,
        Ok(Outcome::Saved),
    );
    assert_eq!(original.public_key(), key);

    let (mut restarted, mut peer_events) = PeerService::new(&tokio::runtime::Handle::current());
    let new_key = restarted.public_key();
    assert_ne!(new_key, key);
    let (stale_group, mut stale_events) = restarted.group_service();
    assert_eq!(
        apply(&mut restarted, &vault, Operation::Save).await,
        Err(IdentityError::Exists),
    );
    assert_eq!(restarted.public_key(), new_key);
    assert_eq!(
        apply(&mut restarted, &vault, Operation::Restore).await,
        Ok(Outcome::Restored { changed: true }),
    );
    assert_eq!(restarted.public_key(), key);
    assert!(peer_events.try_recv().is_none());
    assert!(stale_events.try_recv().is_none());
    let guests = [
        format_key(Identity::generate().public_key()),
        format_key(Identity::generate().public_key()),
    ];
    assert_eq!(stale_group.host(&guests), Err(PeerError::Busy));
    assert!(NetworkLease::acquire(&restarted.network_in_use).is_ok());
    assert_eq!(
        apply(&mut restarted, &vault, Operation::Restore).await,
        Ok(Outcome::Restored { changed: false }),
    );
    assert_eq!(
        apply(&mut restarted, &vault, Operation::Forget).await,
        Ok(Outcome::Forgotten),
    );
    assert_ne!(restarted.public_key(), key);
    assert!(vault.access().unwrap().entries.is_empty());
    assert!(peer_events.try_recv().is_none());
}

#[tokio::test]
async fn missing_locked_corrupt_and_busy_leave_the_active_identity_intact() {
    let vault = Arc::new(FakeVault::default());
    let (mut service, _events) = PeerService::new(&tokio::runtime::Handle::current());
    let key = service.public_key();
    let lease = NetworkLease::acquire(&service.network_in_use).unwrap();
    assert!(matches!(
        begin(&service, &vault, Operation::Restore),
        Err(IdentityError::Busy),
    ));
    drop(lease);
    let pending = begin(&service, &vault, Operation::Restore).unwrap();
    assert!(matches!(
        begin(&service, &vault, Operation::Forget),
        Err(IdentityError::Busy),
    ));
    assert_eq!(
        complete(&mut service, pending).await,
        Err(IdentityError::Missing)
    );
    assert_eq!(
        apply(&mut service, &vault, Operation::Save).await,
        Ok(Outcome::Saved),
    );
    vault.set_unavailable(true);
    for operation in [Operation::Save, Operation::Restore, Operation::Forget] {
        assert_eq!(
            apply(&mut service, &vault, operation).await,
            Err(IdentityError::Vault),
        );
        assert_eq!(service.public_key(), key);
    }
    {
        let mut state = vault.0.lock().unwrap();
        state.unavailable = false;
        state.entries.values_mut().next().unwrap()[32] ^= 1;
    }
    assert_eq!(
        apply(&mut service, &vault, Operation::Restore).await,
        Err(IdentityError::Invalid),
    );
    assert_eq!(service.public_key(), key);
}

#[test]
fn separate_data_profiles_use_different_accounts() {
    let root = Profile::open(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let alternate = Profile::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).unwrap();
    let alias = Profile::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".")).unwrap();
    assert_eq!(root.account, alias.account);
    assert_ne!(root.account, alternate.account);
}
