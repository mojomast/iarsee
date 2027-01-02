//! Independent, immutable draft and chat slots. Each explicit save gets a
//! fresh vault key. No lookup name identifies the session or participants.
use super::*;
use iarsee_delivery::{
    Binding, Delivery,
    transcript::{self, Line},
};

const INVALID: &str = "The protected copy could not be verified. No replacement was made.";
const OCCUPIED: &str = "A copy is already saved. Review it in LAN Rooms before deleting it.";
const MISSING: &str = "No completed copy was found for this profile.";
const UNAVAILABLE: &str = "The system vault is unavailable for the protected copy.";
const UNCERTAIN: &str = "Could not confirm the save. Check LAN Rooms before trying again.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Draft,
    Chat,
}

impl Slot {
    fn storage(self) -> (&'static str, &'static str, &'static [u8; 32]) {
        match self {
            Self::Draft => (
                "native-draft.sqlite3",
                "native-draft.pending.sqlite3",
                b"iarsee-native-draft-store-key-v1",
            ),
            Self::Chat => (
                "native-chat.sqlite3",
                "native-chat.pending.sqlite3",
                b"iarsee-native-chat-store-key-v01",
            ),
        }
    }

    fn profile(self, directory: &Path) -> Result<Profile, String> {
        let mut p = Profile::open(directory).map_err(|_| PROFILE_ERROR)?;
        match self {
            Self::Draft => {
                p.service = "com.mojomast.iarsee.native-draft.v1";
                p.account.push_str(".native-draft");
                #[cfg(target_os = "linux")]
                {
                    p.label = "iarsee protected LAN draft";
                }
            }
            Self::Chat => {
                p.service = "com.mojomast.iarsee.native-chat.v1";
                p.account.push_str(".native-chat");
                #[cfg(target_os = "linux")]
                {
                    p.label = "iarsee protected LAN chat";
                }
            }
        }
        Ok(p)
    }

    fn inspect(self, store: &Store) -> Result<Binding, iarsee_delivery::Error> {
        match self {
            Self::Draft => Delivery::inspect_binding(store),
            Self::Chat => transcript::inspect(store),
        }
    }

    fn read(self, store: Store, expected: Binding) -> Result<Content, String> {
        if self == Self::Chat {
            return transcript::read(store, expected)
                .map(Content::Chat)
                .map_err(|_| INVALID.into());
        }
        let delivery = Delivery::open(store, expected, false).map_err(|_| INVALID)?;
        let checkpoint = delivery.checkpoint().map_err(|_| INVALID)?;
        let body = checkpoint.draft.ok_or(INVALID)?;
        let text = std::str::from_utf8(body.as_bytes()).map_err(|_| INVALID)?;
        if checkpoint.revision != 1 || !iarsee_room_core::printable(text, 4096) {
            return Err(INVALID.into());
        }
        Ok(Content::Draft(Zeroizing::new(text.to_owned())))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Content {
    Draft(Zeroizing<String>),
    Chat(Vec<Line>),
}

impl Content {
    pub(crate) fn slot(&self) -> Slot {
        match self {
            Self::Draft(_) => Slot::Draft,
            Self::Chat(_) => Slot::Chat,
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::Draft(text) => iarsee_room_core::printable(text, 4096),
            Self::Chat(lines) => {
                (1..=128).contains(&lines.len())
                    && lines
                        .iter()
                        .all(|line| iarsee_room_core::printable(&line.text, 4096))
            }
        }
    }
}

pub(crate) enum Request {
    Save(Binding, Content),
    Inspect(Slot),
    Reveal(Slot, Binding),
    Delete(Binding, Content),
}

impl Request {
    pub(crate) fn slot(&self) -> Slot {
        match self {
            Self::Save(_, content) | Self::Delete(_, content) => content.slot(),
            Self::Inspect(slot) | Self::Reveal(slot, _) => *slot,
        }
    }
}

pub(crate) enum Reply {
    Saved(Slot),
    Review(Slot, Binding),
    Visible(Binding, Content),
    Deleted,
}

pub(crate) fn binding(session: crate::native::SessionBinding) -> Binding {
    Binding {
        room: session.room,
        local_pin: session.local_pin,
        peer_pin: session.peer_pin,
    }
}

/// Blocking. The caller must have explicitly saved or restored this device.
pub(crate) fn run(local: [u8; 32], request: Request) -> Result<Reply, String> {
    let p = request.slot().profile(&crate::platform::data_dir())?;
    vault::Native
        .with_profile(&p, || operate(&vault::Native, &p, local, request))
        .map_err(|_| UNAVAILABLE)?
}

fn validate(binding: Binding, local: [u8; 32]) -> Result<(), String> {
    if binding.local_pin != local || binding.peer_pin == local {
        return Err("This copy does not match the restored device.".into());
    }
    Ok(())
}

fn operate(
    vault: &impl Vault,
    p: &Profile,
    local: [u8; 32],
    request: Request,
) -> Result<Reply, String> {
    let slot = request.slot();
    let (file, staging_file, tag) = slot.storage();
    let path = p.directory.join(file);
    let temp = p.directory.join(staging_file);
    let published = file_len(&path)?.is_some();
    let staging = file_len(&temp)?;
    if (published && staging.is_some())
        || (!published && has_sidecars(&p.directory, file)?)
        || (staging.is_none() && has_sidecars(&p.directory, staging_file)?)
    {
        return Err(INVALID.into());
    }
    let entry = match vault.load(p) {
        Ok(entry) if &entry[32..] == tag => Some(entry),
        Err(IdentityError::Missing) => None,
        Err(IdentityError::Invalid) | Ok(_) => return Err(INVALID.into()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    if let Request::Save(binding, content) = request {
        validate(binding, local)?;
        if !content.valid() {
            return Err("The copy is empty or contains invalid text.".into());
        }
        if published {
            return Err(OCCUPIED.into());
        }
        let entry = match entry {
            Some(entry) if staging.is_some() => entry,
            Some(_) => return Err(INVALID.into()),
            None => {
                if staging.is_some_and(|n| n != 0) || has_sidecars(&p.directory, staging_file)? {
                    return Err(INVALID.into());
                }
                if staging.is_none() {
                    File::create_new(&temp)
                        .and_then(|f| f.sync_all())
                        .map_err(|_| PROFILE_ERROR)?;
                }
                sync_directory(&p.directory)?;
                let entry = tagged_entry(tag)?;
                vault.save_new(p, &entry).map_err(|_| UNAVAILABLE)?;
                entry
            }
        };
        let store = open_with_key(&temp, &entry).map_err(|_| INVALID)?;
        match slot.inspect(&store) {
            Err(iarsee_delivery::Error::NotInitialized) => {}
            Ok(_) => return Err(OCCUPIED.into()),
            Err(_) => return Err(INVALID.into()),
        }
        match content {
            Content::Draft(text) => {
                Delivery::create_with_draft(store, binding, text.as_bytes()).map(drop)
            }
            Content::Chat(lines) => transcript::create(store, binding, &lines),
        }
        .map_err(|_| UNCERTAIN)?;
        finish(p, slot)?;
        return Ok(Reply::Saved(slot));
    }

    if !published && staging.is_none() {
        return Err(if entry.is_some() { INVALID } else { MISSING }.into());
    }
    let entry = entry.ok_or(INVALID)?;
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&entry[..32]);
    let store =
        Store::open_existing(if published { &path } else { &temp }, *key).map_err(|_| INVALID)?;
    let binding = slot.inspect(&store).map_err(|_| INVALID)?;
    validate(binding, local)?;
    if matches!(request, Request::Inspect(_)) {
        drop(store);
        // A crash after the atomic commit can leave a complete staging file.
        if !published {
            finish(p, slot)?;
        }
        return Ok(Reply::Review(slot, binding));
    }
    let expected = match &request {
        Request::Reveal(_, b) | Request::Delete(b, _) if published => *b,
        _ => return Err(INVALID.into()),
    };
    if binding != expected {
        return Err(INVALID.into());
    }
    let content = slot.read(store, expected)?;
    if let Request::Delete(_, reviewed) = request {
        if reviewed != content || has_sidecars(&p.directory, file)? {
            return Err(INVALID.into());
        }
        // A failed vault removal leaves the protected file intact. A residual
        // file after key removal blocks reuse; never infer permission to erase it.
        vault.forget(p).map_err(|_| UNAVAILABLE)?;
        fs::remove_file(path)
            .map_err(|_| "Key removed. The encrypted file could not be removed.")?;
        sync_directory(&p.directory)?;
        return Ok(Reply::Deleted);
    }
    Ok(Reply::Visible(binding, content))
}

fn finish(p: &Profile, slot: Slot) -> Result<(), String> {
    let (file, temp, _) = slot.storage();
    if has_sidecars(&p.directory, temp)? || file_len(&p.directory.join(file))?.is_some() {
        return Err(UNCERTAIN.into());
    }
    publish(&p.directory.join(temp), &p.directory.join(file)).map_err(|_| UNCERTAIN)?;
    sync_directory(&p.directory).map_err(|_| UNCERTAIN.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::identity::tests::FakeVault;
    use transcript::Source;

    const SESSION: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };
    const TEXT: &str = "private test draft · after restart";

    fn draft(text: &str) -> Content {
        Content::Draft(Zeroizing::new(text.into()))
    }

    fn save() -> Request {
        Request::Save(SESSION, draft(TEXT))
    }

    fn chat(source: Source, text: &str) -> Content {
        Content::Chat(vec![Line {
            source,
            text: Zeroizing::new(text.into()),
        }])
    }

    #[test]
    fn chat_and_draft_are_independent_even_across_interrupted_publication() {
        let dir = super::super::tests::TestDirectory::new();
        let device = dir.profile();
        let vault = FakeVault::default();
        let p = Slot::Chat.profile(&device.directory).unwrap();
        let d = Slot::Draft.profile(&device.directory).unwrap();
        let run = |request| operate(&vault, &p, SESSION.local_pin, request);
        let line = chat(Source::LocalUnconfirmed, "pending at disconnect");
        let save_chat = || Request::Save(SESSION, line.clone());
        assert!(run(Request::Save(SESSION, Content::Chat(vec![]))).is_err());
        assert!(vault.load(&p).is_err());
        operate(&vault, &d, SESSION.local_pin, save()).unwrap();
        run(save_chat()).unwrap();
        let key = vault.load(&p).unwrap();
        assert!(key[..32] != vault.load(&d).unwrap()[..32]);
        let (file, temp, _) = Slot::Chat.storage();
        let path = p.directory.join(file);
        fs::rename(&path, p.directory.join(temp)).unwrap();
        assert!(run(save_chat()).is_err());
        assert!(operate(&vault, &p, SESSION.peer_pin, Request::Inspect(Slot::Chat)).is_err());
        assert!(!path.exists());
        assert!(matches!(
            run(Request::Inspect(Slot::Chat)),
            Ok(Reply::Review(Slot::Chat, SESSION))
        ));
        assert!(path.exists());
        assert!(
            run(Request::Reveal(
                Slot::Chat,
                Binding {
                    peer_pin: [8; 32],
                    ..SESSION
                }
            ))
            .is_err()
        );
        let stale = chat(Source::LocalDelivered, "pending at disconnect");
        assert!(run(Request::Delete(SESSION, stale)).is_err());
        let Reply::Visible(b, reviewed) = run(Request::Reveal(Slot::Chat, SESSION)).unwrap() else {
            panic!()
        };
        assert!(reviewed == line);
        vault.set_unavailable(true);
        assert!(run(Request::Delete(b, reviewed.clone())).is_err());
        assert!(path.exists());
        vault.set_unavailable(false);
        assert!(matches!(
            run(Request::Delete(b, reviewed)),
            Ok(Reply::Deleted)
        ));
        assert!(!path.exists() && vault.load(&p).is_err());
        run(save_chat()).unwrap();
        assert!(key[..32] != vault.load(&p).unwrap()[..32]);
        assert!(
            matches!(operate(&vault, &d, SESSION.local_pin, Request::Reveal(Slot::Draft, SESSION)),
            Ok(Reply::Visible(_, content)) if content == draft(TEXT))
        );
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
        let p = Slot::Draft.profile(&device.directory).unwrap();
        let history = Slot::Chat.profile(&device.directory).unwrap();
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
            Request::Save(session, draft(TEXT)),
        )
        .unwrap();
        let id = guest.send("received before restart").unwrap();
        let Event::Text(message) = next(&mut host).await else {
            panic!()
        };
        assert!(matches!(next(&mut guest).await, Event::Submitted(n) if n == id));
        assert!(matches!(next(&mut guest).await, Event::Acknowledged(n) if n == id));
        operate(
            &vault,
            &history,
            session.local_pin,
            Request::Save(session, chat(Source::Peer, &message)),
        )
        .unwrap();
        host.leave();
        assert!(matches!(next(&mut guest).await, Event::Ended(_)));
        drop((host, guest));

        let mut fresh = Service::new(&runtime);
        assert!(
            operate(
                &vault,
                &p,
                fresh.device_pin().unwrap(),
                Request::Inspect(Slot::Draft)
            )
            .is_err()
        );
        let (_, bytes) = open_store(&vault, &device, false)
            .unwrap()
            .read()
            .unwrap()
            .unwrap();
        fresh.restore_device(&Zeroizing::new(bytes)).unwrap();
        let pin = fresh.device_pin().unwrap();
        let Reply::Review(Slot::Draft, review) =
            operate(&vault, &p, pin, Request::Inspect(Slot::Draft)).unwrap()
        else {
            panic!()
        };
        assert!(review == session);
        assert!(
            matches!(operate(&vault, &p, pin, Request::Reveal(Slot::Draft, review)), Ok(Reply::Visible(_, content)) if content == draft(TEXT))
        );
        let Reply::Review(Slot::Chat, original) =
            operate(&vault, &history, pin, Request::Inspect(Slot::Chat)).unwrap()
        else {
            panic!()
        };
        assert!(original == session);
        assert!(
            matches!(operate(&vault, &history, pin, Request::Reveal(Slot::Chat, original)),
            Ok(Reply::Visible(_, content)) if content == chat(Source::Peer, "received before restart"))
        );
        assert!(fresh.poll().is_none() && fresh.session_binding().is_none());
        assert!(fresh.send("offline").is_err());
    }

    #[test]
    fn draft_restart_requires_matching_device_and_review_and_rotates_after_deletion() {
        let dir = super::super::tests::TestDirectory::new();
        let device = dir.profile();
        let p = Slot::Draft.profile(&device.directory).unwrap();
        let vault = FakeVault::default();
        drop(open_store(&vault, &device, true).unwrap());
        let device_key = vault.load(&device).unwrap();
        let run = |request| operate(&vault, &p, SESSION.local_pin, request);
        assert!(run(Request::Inspect(Slot::Draft)).is_err());
        assert!(vault.load(&p).is_err());
        assert!(matches!(run(save()), Ok(Reply::Saved(Slot::Draft))));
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
        let reopened = Slot::Draft.profile(&device.directory).unwrap();
        assert!(
            operate(
                &vault,
                &reopened,
                SESSION.peer_pin,
                Request::Inspect(Slot::Draft)
            )
            .is_err()
        );
        let Reply::Review(Slot::Draft, binding) = operate(
            &vault,
            &reopened,
            SESSION.local_pin,
            Request::Inspect(Slot::Draft),
        )
        .unwrap() else {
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
            assert!(run(Request::Reveal(Slot::Draft, other)).is_err());
            assert!(run(Request::Delete(other, draft(TEXT))).is_err());
        }
        assert!(run(Request::Delete(binding, draft("stale"))).is_err());
        let Reply::Visible(_, text) = run(Request::Reveal(Slot::Draft, binding)).unwrap() else {
            panic!()
        };
        assert!(text == draft(TEXT));
        assert!(matches!(
            run(Request::Delete(binding, text)),
            Ok(Reply::Deleted)
        ));
        assert!(vault.load(&p).is_err());
        assert!(!p.directory.join(Slot::Draft.storage().0).exists());
        run(save()).unwrap();
        assert!(vault.load(&p).unwrap()[..32] != key[..32]);
        assert!(*vault.load(&device).unwrap() == *device_key);
    }

    #[test]
    fn interrupted_provisioning_and_publication_preserve_committed_text() {
        for step in 0..4 {
            let dir = super::super::tests::TestDirectory::new();
            let p = Slot::Draft.profile(&dir.profile().directory).unwrap();
            let vault = FakeVault::default();
            let (_, staging, tag) = Slot::Draft.storage();
            let temp = p.directory.join(staging);
            File::create_new(&temp).unwrap();
            let entry = tagged_entry(tag).unwrap();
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
                assert!(run(Request::Inspect(Slot::Draft)).is_err());
                run(save()).unwrap();
            } else {
                assert!(run(Request::Save(SESSION, draft("other"))).is_err());
                assert!(matches!(
                    run(Request::Inspect(Slot::Draft)),
                    Ok(Reply::Review(..))
                ));
            }
            assert!(!temp.exists());
            assert!(
                matches!(run(Request::Reveal(Slot::Draft, SESSION)), Ok(Reply::Visible(_, content)) if content == draft(TEXT))
            );
        }
    }

    #[test]
    fn invalid_text_or_failed_vault_and_orphaned_files_never_trigger_replacement() {
        let dir = super::super::tests::TestDirectory::new();
        let p = Slot::Draft.profile(&dir.profile().directory).unwrap();
        let (file, _, tag) = Slot::Draft.storage();
        let vault = FakeVault::default();
        let run = |request| operate(&vault, &p, SESSION.local_pin, request);
        for text in ["".into(), "x".repeat(4097), "spoof\u{202e}".into()] {
            assert!(run(Request::Save(SESSION, draft(&text))).is_err());
        }
        vault.set_unavailable(true);
        assert!(run(save()).is_err());
        assert!(fs::read_dir(&p.directory).unwrap().next().is_none());
        vault.set_unavailable(false);
        let journal = p.directory.join(format!("{file}-journal"));
        fs::write(&journal, b"orphan").unwrap();
        assert!(run(save()).is_err());
        fs::remove_file(journal).unwrap();
        run(save()).unwrap();
        let path = p.directory.join(file);
        let bytes = fs::read(&path).unwrap();
        vault.forget(&p).unwrap();
        for missing in [true, false] {
            if !missing {
                vault.save_new(&p, &tagged_entry(tag).unwrap()).unwrap();
            }
            assert!(run(Request::Inspect(Slot::Draft)).is_err());
            assert!(run(save()).is_err());
            assert!(fs::read(&path).unwrap() == bytes);
        }
    }
}
