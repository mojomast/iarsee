//! Disposable offline operator exercise. Only setup has MLS devices.
use crate::{
    mls::{Device, Envelope, Pin},
    queue::{MAX_BYTES, MAX_ITEM_BYTES, MAX_ITEMS, Mailbox, Status, TTL_SECONDS},
};
use iarsee_private_store::Store;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use zeroize::Zeroizing;

// checkpoint::Writer is private. Use its v1 shape and exercise the real
// checkpoint reader/writer in a fresh process before handing off to operations.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T = Mailbox> {
    version: u8,
    mailbox: T,
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<Snapshot<T>, &'static str> {
    let snapshot: Snapshot<T> = serde_json::from_slice(bytes).map_err(|_| "invalid checkpoint")?;
    if snapshot.version != 1 {
        return Err("unsupported checkpoint");
    }
    Ok(snapshot)
}

impl Snapshot {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let bytes = Zeroizing::new(serde_json::to_vec(self).unwrap());
        assert!(bytes.len() <= MAX_BYTES * 4 + 4096);
        bytes
    }
}

// Read-only projection of Mailbox's private fields for aggregate reporting.
#[derive(Deserialize)]
struct Occupancy {
    now: u64,
    pending: Vec<Pending>,
}

#[derive(Deserialize)]
struct Pending {
    envelope: Envelope,
    expires: u64,
}

impl Occupancy {
    fn report(&self, action: &'static str, expired: usize) -> String {
        let count = self.pending.len();
        let bytes: usize = self.pending.iter().map(|p| p.envelope.size()).sum();
        let next = self
            .pending
            .first()
            .map_or_else(|| "none".to_owned(), |p| (p.expires - self.now).to_string());
        format!(
            "action={action} health=ok pending={count}/{MAX_ITEMS} wire_bytes={bytes}/{MAX_BYTES} \
             max_item_bytes={MAX_ITEM_BYTES} ttl_s={TTL_SECONDS} now_s={} \
             next_expiry_in_s={next} expired={expired}",
            self.now
        )
    }
}

fn checkpoint_restart(path: &Path, key: &[u8; 32], sender: &Pin, recipient: &Pin) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "queue::checkpoint::queue_process_restart"])
        .env("IARSEE_MAILBOX_TEST_REOPEN", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(key).unwrap();
    serde_json::to_writer(pipe, &(sender, recipient, 10_u64, 1_u64)).unwrap();
    assert!(child.wait().unwrap().success(), "checkpoint restart failed");
}

// The harness keeps an exact reference for this one run. Never accept an
// arbitrary path, key or snapshot, even one that passes store authentication.
struct Service {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    revision: u64,
    expected: Zeroizing<Vec<u8>>,
    store: Option<Store>,
}

impl Service {
    fn start(path: PathBuf) -> Self {
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(&mut *key).unwrap();
        let sender = Device::new("fixture sender");
        let recipient = Device::new("fixture recipient");
        let mut snapshot = Snapshot {
            version: 1,
            mailbox: Mailbox::new(sender.pin(), recipient.pin()),
        };
        let enqueue = |queue: &mut Mailbox, id| {
            let package = recipient.publish().unwrap();
            let item = sender
                .seal(&recipient.pin(), &package, id, b"operator fixture")
                .unwrap();
            assert_eq!(queue.put(sender.caller(), &item), Ok(Status::Stored));
        };
        enqueue(&mut snapshot.mailbox, 1);
        let mut store = Store::open(&path, *key).unwrap();
        assert_eq!(store.commit(0, &snapshot.encode()).unwrap(), 1);
        drop(store);
        checkpoint_restart(&path, &key, &sender.pin(), &recipient.pin());
        snapshot.mailbox.advance(10).unwrap();
        let mut service = Self {
            store: None,
            path,
            key,
            revision: 2,
            expected: snapshot.encode(),
        };
        service.restart().unwrap();
        let mut restored: Snapshot = decode(&service.read().unwrap()).unwrap();
        for id in 2..=MAX_ITEMS as u64 {
            if id > 2 {
                restored.mailbox.advance(10).unwrap();
            }
            enqueue(&mut restored.mailbox, id);
        }
        service.commit(&restored).unwrap();
        service
    }

    fn restart(&mut self) -> Result<(), &'static str> {
        self.store = None;
        self.store =
            Some(Store::open_existing(&self.path, *self.key).map_err(|_| "restart failed")?);
        Ok(())
    }

    fn read(&self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let (revision, bytes) = self
            .store
            .as_ref()
            .ok_or("store closed")?
            .read()
            .map_err(|_| "store unavailable")?
            .ok_or("checkpoint absent")?;
        let bytes = Zeroizing::new(bytes);
        if revision != self.revision || bytes != self.expected {
            return Err("unexpected checkpoint");
        }
        Ok(bytes)
    }

    fn commit(&mut self, snapshot: &Snapshot) -> Result<(), &'static str> {
        let bytes = snapshot.encode();
        self.revision = self
            .store
            .as_mut()
            .ok_or("store closed")?
            .commit(self.revision, &bytes)
            .map_err(|_| "commit uncertain; stop")?;
        self.expected = bytes;
        Ok(())
    }

    fn expire(&mut self, now: u64) -> Result<String, &'static str> {
        let bytes = self.read()?;
        let before = decode::<Occupancy>(&bytes)?.mailbox;
        let mut snapshot: Snapshot = decode(&bytes)?;
        let elapsed = now.checked_sub(before.now).ok_or("clock moved backward")?;
        snapshot
            .mailbox
            .advance(elapsed)
            .map_err(|_| "clock error")?;
        let expired = before.pending.iter().filter(|p| p.expires <= now).count();
        if elapsed != 0 {
            self.commit(&snapshot)?;
        }
        let after = decode::<Occupancy>(&self.read()?)?.mailbox;
        if after.now != now || after.pending.len() + expired != before.pending.len() {
            return Err("unexpected retention");
        }
        Ok(after.report("expire", expired))
    }

    fn run(&mut self, command: &str) -> Result<String, &'static str> {
        let action = match command {
            "health" => "health",
            "restart" => {
                self.restart()?;
                "restart"
            }
            _ => {
                let now = command
                    .strip_prefix("expire=")
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or("expected health, restart or expire=SECONDS")?;
                return self.expire(now);
            }
        };
        let occupancy = decode::<Occupancy>(&self.read()?)?.mailbox;
        Ok(occupancy.report(action, 0))
    }
}

fn scratch() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

#[test]
fn local_service() {
    const DEFAULT: &str = "health restart expire=299 expire=300 restart expire=330 health";
    let commands = std::env::var("IARSEE_MAILBOX_OPS").unwrap_or_else(|_| DEFAULT.to_owned());
    assert!(!commands.trim().is_empty(), "empty command list");
    let dir = scratch();
    let mut service = Service::start(dir.path().join("mailbox.sqlite"));
    for command in commands.split_whitespace() {
        println!("{}", service.run(command).unwrap());
    }
}

#[test]
fn operator_retention_and_reopen() {
    let dir = scratch();
    let mut service = Service::start(dir.path().join("mailbox.sqlite"));
    let initial = service.run("health").unwrap();
    let bytes = decode::<Occupancy>(&service.expected)
        .unwrap()
        .mailbox
        .pending
        .iter()
        .map(|p| p.envelope.size())
        .sum::<usize>();
    assert!(bytes > 0);
    assert_eq!(
        initial,
        format!(
            "action=health health=ok pending=4/4 wire_bytes={bytes}/16384 max_item_bytes=8192 \
         ttl_s=300 now_s=30 next_expiry_in_s=270 expired=0"
        )
    );
    assert_eq!(
        service.run("restart").unwrap(),
        initial.replacen("health", "restart", 1)
    );
    for bad in [
        "ack",
        "expire",
        "expire=-1",
        "expire=+30",
        "expire=29",
        "expire=18446744073709551616",
    ] {
        assert!(service.run(bad).is_err());
    }
    assert_eq!(service.revision, 3);
    assert!(
        service
            .run("expire=299")
            .unwrap()
            .ends_with("next_expiry_in_s=1 expired=0")
    );
    assert!(
        service
            .run("expire=300")
            .unwrap()
            .ends_with("next_expiry_in_s=10 expired=1")
    );
    assert!(service.run("restart").unwrap().contains("pending=3/4"));
    let empty = service.run("expire=330").unwrap();
    assert_eq!(
        empty,
        "action=expire health=ok pending=0/4 wire_bytes=0/16384 max_item_bytes=8192 \
         ttl_s=300 now_s=330 next_expiry_in_s=none expired=3"
    );
    assert!(service.run("expire=330").unwrap().ends_with("expired=0"));
    assert!(service.run("restart").unwrap().contains("pending=0/4"));
    assert_eq!(service.revision, 6);
    service
        .store
        .as_mut()
        .unwrap()
        .commit(service.revision, b"{}")
        .unwrap();
    for command in ["health", "restart", "expire=331"] {
        assert_eq!(service.run(command), Err("unexpected checkpoint"));
    }
    service.store = None;
    std::fs::remove_file(&service.path).unwrap();
    assert_eq!(service.run("restart"), Err("restart failed"));
    assert_eq!(service.run("health"), Err("store closed"));
    assert!(!service.path.exists());
}
