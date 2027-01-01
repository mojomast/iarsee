//! One immutable, explicitly saved draft per profile. The lookup name reveals
//! neither the session nor its participants. Each new save gets a fresh key.
use super::*;
use iarsee_delivery::{Binding, Delivery};

const FILE: &str = "native-draft.sqlite3";
const TEMP: &str = "native-draft.pending.sqlite3";
const TAG: &[u8; 32] = b"iarsee-native-draft-store-key-v1";
const INVALID: &str = "The protected draft could not be verified. No replacement was made.";
const OCCUPIED: &str = "A draft is already saved. Review it in LAN Rooms before deleting it.";
const MISSING: &str = "No completed draft was found for this profile.";
const UNAVAILABLE: &str = "The system vault is unavailable for the protected draft.";
const UNCERTAIN: &str = "Could not confirm the save. Check Recover draft before trying again.";

pub(crate) enum Request {
    Save(Binding, Zeroizing<String>),
    Inspect,
    Reveal(Binding),
    Delete(Binding, Zeroizing<String>),
}

pub(crate) enum Reply {
    Saved,
    Review(Binding),
    Text(Binding, Zeroizing<String>),
    Deleted,
}

pub(crate) fn binding(session: crate::native::SessionBinding) -> Binding {
    Binding {
        room: session.room,
        local_pin: session.local_pin,
        peer_pin: session.peer_pin,
    }
}

fn profile(directory: &Path) -> Result<Profile, String> {
    let mut p = Profile::open(directory).map_err(|_| PROFILE_ERROR)?;
    p.service = "com.mojomast.iarsee.native-draft.v1";
    p.account.push_str(".native-draft");
    #[cfg(target_os = "linux")]
    {
        p.label = "iarsee protected LAN draft";
    }
    Ok(p)
}

/// Blocking. The caller must have explicitly saved or restored this device.
pub(crate) fn run(local: [u8; 32], request: Request) -> Result<Reply, String> {
    let p = profile(&crate::platform::data_dir())?;
    vault::Native
        .with_profile(&p, || operate(&vault::Native, &p, local, request))
        .map_err(|_| UNAVAILABLE)?
}

fn validate(binding: Binding, local: [u8; 32]) -> Result<(), String> {
    if binding.local_pin != local || binding.peer_pin == local {
        return Err("This draft does not match the restored device.".into());
    }
    Ok(())
}

fn operate(
    vault: &impl Vault,
    p: &Profile,
    local: [u8; 32],
    request: Request,
) -> Result<Reply, String> {
    let path = p.directory.join(FILE);
    let temp = p.directory.join(TEMP);
    let published = file_len(&path)?.is_some();
    let staging = file_len(&temp)?;
    if (published && staging.is_some())
        || (!published && has_sidecars(&p.directory, FILE)?)
        || (staging.is_none() && has_sidecars(&p.directory, TEMP)?)
    {
        return Err(INVALID.into());
    }
    let entry = match vault.load(p) {
        Ok(entry) if &entry[32..] == TAG => Some(entry),
        Err(IdentityError::Missing) => None,
        Err(IdentityError::Invalid) | Ok(_) => return Err(INVALID.into()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    if let Request::Save(binding, text) = request {
        validate(binding, local)?;
        if !iarsee_room_core::printable(&text, 4096) {
            return Err("Save 1–4096 UTF-8 bytes of printable text.".into());
        }
        if published {
            return Err(OCCUPIED.into());
        }
        let entry = match entry {
            Some(entry) if staging.is_some() => entry,
            Some(_) => return Err(INVALID.into()),
            None => {
                if staging.is_some_and(|n| n != 0) || has_sidecars(&p.directory, TEMP)? {
                    return Err(INVALID.into());
                }
                if staging.is_none() {
                    File::create_new(&temp)
                        .and_then(|f| f.sync_all())
                        .map_err(|_| PROFILE_ERROR)?;
                }
                sync_directory(&p.directory)?;
                let entry = tagged_entry(TAG)?;
                vault.save_new(p, &entry).map_err(|_| UNAVAILABLE)?;
                entry
            }
        };
        let store = open_with_key(&temp, &entry).map_err(|_| INVALID)?;
        match Delivery::inspect_binding(&store) {
            Err(iarsee_delivery::Error::NotInitialized) => {}
            Ok(_) => return Err(OCCUPIED.into()),
            Err(_) => return Err(INVALID.into()),
        }
        drop(Delivery::create_with_draft(store, binding, text.as_bytes()).map_err(|_| UNCERTAIN)?);
        finish(p)?;
        return Ok(Reply::Saved);
    }

    if !published && staging.is_none() {
        return Err(if entry.is_some() { INVALID } else { MISSING }.into());
    }
    let entry = entry.ok_or(INVALID)?;
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&entry[..32]);
    let store =
        Store::open_existing(if published { &path } else { &temp }, *key).map_err(|_| INVALID)?;
    let binding = Delivery::inspect_binding(&store).map_err(|_| INVALID)?;
    validate(binding, local)?;
    if matches!(request, Request::Inspect) {
        drop(store);
        // A crash after the atomic draft commit can leave a complete staging file.
        if !published {
            finish(p)?;
        }
        return Ok(Reply::Review(binding));
    }
    let expected = match &request {
        Request::Reveal(b) | Request::Delete(b, _) if published => *b,
        _ => return Err(INVALID.into()),
    };
    let delivery = Delivery::open(store, expected, false).map_err(|_| INVALID)?;
    let checkpoint = delivery.checkpoint().map_err(|_| INVALID)?;
    let body = checkpoint.draft.ok_or(INVALID)?;
    let text = std::str::from_utf8(body.as_bytes()).map_err(|_| INVALID)?;
    if checkpoint.revision != 1 || !iarsee_room_core::printable(text, 4096) {
        return Err(INVALID.into());
    }
    if let Request::Delete(_, reviewed) = request {
        drop(delivery);
        if reviewed.as_str() != text || has_sidecars(&p.directory, FILE)? {
            return Err(INVALID.into());
        }
        // A failed vault removal leaves the protected file intact. A residual
        // file after key removal blocks reuse; never infer permission to erase it.
        vault.forget(p).map_err(|_| UNAVAILABLE)?;
        fs::remove_file(path)
            .map_err(|_| "Draft key removed. The encrypted file could not be removed.")?;
        sync_directory(&p.directory)?;
        return Ok(Reply::Deleted);
    }
    Ok(Reply::Text(binding, Zeroizing::new(text.to_owned())))
}

fn finish(p: &Profile) -> Result<(), String> {
    if has_sidecars(&p.directory, TEMP)? || file_len(&p.directory.join(FILE))?.is_some() {
        return Err(UNCERTAIN.into());
    }
    publish(&p.directory.join(TEMP), &p.directory.join(FILE)).map_err(|_| UNCERTAIN)?;
    sync_directory(&p.directory).map_err(|_| UNCERTAIN.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::identity::tests::FakeVault;

    const SESSION: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };
    const TEXT: &str = "private test draft · after restart";

    fn save() -> Request {
        Request::Save(SESSION, Zeroizing::new(TEXT.into()))
    }

    #[tokio::test]
    async fn authenticated_chat_then_fresh_service_recovers_offline() {
        use crate::native::{Event, Service};
        use tokio::{
            runtime::Handle,
            time::{Duration, sleep, timeout},
        };

        async fn next(service: &mut Service) -> Event {
            timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(event) = service.poll() {
                        return event;
                    }
                    sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap()
        }

        let dir = super::super::tests::TestDirectory::new();
        let device = dir.profile();
        let p = profile(&device.directory).unwrap();
        let vault = FakeVault::default();
        let runtime = Handle::current();
        let mut host = Service::new(&runtime);
        let mut guest = Service::new(&runtime);
        open_store(&vault, &device, true)
            .unwrap()
            .commit(0, &host.save_device().unwrap())
            .unwrap();
        host.host("Alice", "127.0.0.1", &guest.card().unwrap())
            .unwrap();
        let Event::Invitation(invitation) = next(&mut host).await else {
            panic!()
        };
        guest.join("Bob", &invitation).unwrap();
        assert!(matches!(next(&mut host).await, Event::Connected(_)));
        assert!(matches!(next(&mut guest).await, Event::Connected(_)));
        let session = binding(host.session_binding().unwrap());
        assert!(Some(session.peer_pin) == guest.device_pin());
        operate(
            &vault,
            &p,
            session.local_pin,
            Request::Save(session, Zeroizing::new(TEXT.into())),
        )
        .unwrap();
        host.leave();
        assert!(matches!(next(&mut guest).await, Event::Ended(_)));
        drop((host, guest));

        let mut fresh = Service::new(&runtime);
        assert!(operate(&vault, &p, fresh.device_pin().unwrap(), Request::Inspect).is_err());
        let (_, bytes) = open_store(&vault, &device, false)
            .unwrap()
            .read()
            .unwrap()
            .unwrap();
        fresh.restore_device(&Zeroizing::new(bytes)).unwrap();
        let pin = fresh.device_pin().unwrap();
        let Reply::Review(review) = operate(&vault, &p, pin, Request::Inspect).unwrap() else {
            panic!()
        };
        assert!(review == session);
        assert!(
            matches!(operate(&vault, &p, pin, Request::Reveal(review)), Ok(Reply::Text(_, text)) if text.as_str() == TEXT)
        );
        assert!(fresh.poll().is_none() && fresh.session_binding().is_none());
        assert!(fresh.send("offline").is_err());
    }

    #[test]
    fn draft_restart_requires_matching_device_and_review_and_rotates_after_deletion() {
        let dir = super::super::tests::TestDirectory::new();
        let device = dir.profile();
        let p = profile(&device.directory).unwrap();
        let vault = FakeVault::default();
        drop(open_store(&vault, &device, true).unwrap());
        let device_key = vault.load(&device).unwrap();
        let run = |request| operate(&vault, &p, SESSION.local_pin, request);
        assert!(run(Request::Inspect).is_err());
        assert!(vault.load(&p).is_err());
        assert!(matches!(run(save()), Ok(Reply::Saved)));
        let key = vault.load(&p).unwrap();
        assert!(key[..32] != device_key[..32]);
        assert!(run(save()).is_err());
        for file in fs::read_dir(&p.directory).unwrap() {
            let bytes = fs::read(file.unwrap().path()).unwrap();
            for secret in [
                TEXT.as_bytes(),
                &SESSION.local_pin,
                &SESSION.peer_pin,
                &SESSION.room,
                &key[..32],
            ] {
                assert!(!bytes.windows(secret.len()).any(|w| w == secret));
            }
        }
        let reopened = profile(&device.directory).unwrap();
        assert!(operate(&vault, &reopened, SESSION.peer_pin, Request::Inspect).is_err());
        let Reply::Review(binding) =
            operate(&vault, &reopened, SESSION.local_pin, Request::Inspect).unwrap()
        else {
            panic!()
        };
        assert!(binding == SESSION);
        for other in [
            Binding {
                room: [9; 32],
                ..binding
            },
            Binding {
                peer_pin: [9; 32],
                ..binding
            },
            Binding {
                local_pin: binding.peer_pin,
                peer_pin: binding.local_pin,
                ..binding
            },
        ] {
            assert!(run(Request::Reveal(other)).is_err());
            assert!(run(Request::Delete(other, Zeroizing::new(TEXT.into()))).is_err());
        }
        assert!(run(Request::Delete(binding, Zeroizing::new("stale".into()))).is_err());
        let Reply::Text(_, text) = run(Request::Reveal(binding)).unwrap() else {
            panic!()
        };
        assert!(text.as_str() == TEXT);
        assert!(matches!(
            run(Request::Delete(binding, text)),
            Ok(Reply::Deleted)
        ));
        assert!(vault.load(&p).is_err());
        assert!(!p.directory.join(FILE).exists());
        run(save()).unwrap();
        assert!(vault.load(&p).unwrap()[..32] != key[..32]);
        assert!(*vault.load(&device).unwrap() == *device_key);
    }

    #[test]
    fn interrupted_provisioning_and_publication_preserve_committed_text() {
        for step in 0..4 {
            let dir = super::super::tests::TestDirectory::new();
            let p = profile(&dir.profile().directory).unwrap();
            let vault = FakeVault::default();
            let temp = p.directory.join(TEMP);
            File::create_new(&temp).unwrap();
            let entry = tagged_entry(TAG).unwrap();
            if step > 0 {
                vault.save_new(&p, &entry).unwrap();
            }
            if step > 1 {
                let store = open_with_key(&temp, &entry).unwrap();
                if step == 3 {
                    drop(Delivery::create_with_draft(store, SESSION, TEXT.as_bytes()).unwrap());
                }
            }
            let run = |request| operate(&vault, &p, SESSION.local_pin, request);
            if step < 3 {
                assert!(run(Request::Inspect).is_err());
                run(save()).unwrap();
            } else {
                assert!(run(Request::Save(SESSION, Zeroizing::new("other".into()))).is_err());
                assert!(matches!(run(Request::Inspect), Ok(Reply::Review(_))));
            }
            assert!(!temp.exists());
            assert!(
                matches!(run(Request::Reveal(SESSION)), Ok(Reply::Text(_, text)) if text.as_str() == TEXT)
            );
        }
    }

    #[test]
    fn invalid_text_or_failed_vault_and_orphaned_files_never_trigger_replacement() {
        let dir = super::super::tests::TestDirectory::new();
        let p = profile(&dir.profile().directory).unwrap();
        let vault = FakeVault::default();
        let run = |request| operate(&vault, &p, SESSION.local_pin, request);
        for text in ["".into(), "x".repeat(4097), "spoof\u{202e}".into()] {
            assert!(run(Request::Save(SESSION, Zeroizing::new(text))).is_err());
        }
        vault.set_unavailable(true);
        assert!(run(save()).is_err());
        assert!(fs::read_dir(&p.directory).unwrap().next().is_none());
        vault.set_unavailable(false);
        let journal = p.directory.join(format!("{FILE}-journal"));
        fs::write(&journal, b"orphan").unwrap();
        assert!(run(save()).is_err());
        fs::remove_file(journal).unwrap();
        run(save()).unwrap();
        let path = p.directory.join(FILE);
        let bytes = fs::read(&path).unwrap();
        vault.forget(&p).unwrap();
        for missing in [true, false] {
            if !missing {
                vault.save_new(&p, &tagged_entry(TAG).unwrap()).unwrap();
            }
            assert!(run(Request::Inspect).is_err());
            assert!(run(save()).is_err());
            assert!(fs::read(&path).unwrap() == bytes);
        }
    }
}
