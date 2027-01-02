//! Disposable offline operator exercise. Only setup has MLS devices.
use crate::{
    mls::{Device, Pin},
    queue::{MAX_BYTES, MAX_ITEM_BYTES, MAX_ITEMS, Mailbox, Status, TTL_SECONDS},
};
use iarsee_private_store::Store;
use ring::rand::{SecureRandom, SystemRandom};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

fn report(queue: &Mailbox, action: &'static str, expired: usize) -> String {
    let metrics = queue.metrics();
    let next = metrics
        .next_expiry_in
        .map_or_else(|| "none".to_owned(), |s| s.to_string());
    format!(
        "action={action} health=ok pending={}/{MAX_ITEMS} wire_bytes={}/{MAX_BYTES} \
         max_item_bytes={MAX_ITEM_BYTES} ttl_s={TTL_SECONDS} now_s={} \
         next_expiry_in_s={next} expired={expired}",
        metrics.pending, metrics.wire_bytes, metrics.now
    )
}

// The harness keeps an exact reference for this one run. Never accept an
// arbitrary path, key or snapshot, even one that passes store authentication.
struct Service {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    sender: Pin,
    recipient: Pin,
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
        let mut queue = Mailbox::new(sender.pin(), recipient.pin());
        let enqueue = |queue: &mut Mailbox, id| {
            let package = recipient.publish().unwrap();
            let item = sender
                .seal(&recipient.pin(), &package, id, b"operator fixture")
                .unwrap();
            assert_eq!(queue.put(sender.caller(), &item), Ok(Status::Stored));
        };
        enqueue(&mut queue, 1);
        let mut store = Store::open(&path, *key).unwrap();
        assert_eq!(queue.commit_checkpoint(&mut store, 0).unwrap().0, 1);
        drop(store);
        Mailbox::restart_checkpoint(&path, &key, &sender.pin(), &recipient.pin(), 10, 1);
        queue.advance(10).unwrap();
        let mut service = Self {
            store: None,
            path,
            key,
            sender: sender.pin(),
            recipient: recipient.pin(),
            revision: 2,
            expected: queue.encode_checkpoint().unwrap(),
        };
        service.restart().unwrap();
        let mut restored = service.read().unwrap();
        for id in 2..=MAX_ITEMS as u64 {
            if id > 2 {
                restored.advance(10).unwrap();
            }
            enqueue(&mut restored, id);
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

    fn read(&self) -> Result<Mailbox, &'static str> {
        let (_, queue) = Mailbox::read_checkpoint(
            self.store.as_ref().ok_or("store closed")?,
            &self.sender,
            &self.recipient,
            Some((self.revision, &self.expected)),
        )
        .map_err(|_| "unexpected checkpoint")?;
        Ok(queue)
    }

    fn commit(&mut self, queue: &Mailbox) -> Result<(), &'static str> {
        let store = self.store.as_mut().ok_or("store closed")?;
        (self.revision, self.expected) = queue
            .commit_checkpoint(store, self.revision)
            .map_err(|_| "commit uncertain; stop")?;
        Ok(())
    }

    fn expire(&mut self, now: u64) -> Result<String, &'static str> {
        let mut queue = self.read()?;
        let before = queue.metrics();
        let elapsed = now.checked_sub(before.now).ok_or("clock moved backward")?;
        if elapsed != 0 {
            queue.advance(elapsed).map_err(|_| "clock error")?;
            self.commit(&queue)?;
        }
        let restored = self.read()?;
        let after = restored.metrics();
        if after.now != now || after.pending > before.pending {
            return Err("unexpected retention");
        }
        Ok(report(&restored, "expire", before.pending - after.pending))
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
        Ok(report(&self.read()?, action, 0))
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
    let bytes = service.read().unwrap().metrics().wire_bytes;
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

#[test]
fn operator_checks_route_revision_and_exact_bytes_independently() {
    let dir = scratch();
    let mut service = Service::start(dir.path().join("mailbox.sqlite"));
    let rejected = Err("unexpected checkpoint");
    std::mem::swap(&mut service.sender, &mut service.recipient);
    assert_eq!(service.run("health"), rejected);
    std::mem::swap(&mut service.sender, &mut service.recipient);

    service.revision -= 1;
    assert_eq!(service.run("restart"), rejected);
    service.revision += 1;

    service.expected[0] ^= 1;
    assert_eq!(service.run("expire=330"), rejected);
    service.expected[0] ^= 1;
    assert!(service.run("health").unwrap().contains("pending=4/4"));

    // Even a matching reference cannot bypass the shared decoder.
    service.expected = Zeroizing::new(b"{}".to_vec());
    service.revision = service
        .store
        .as_mut()
        .unwrap()
        .commit(service.revision, &service.expected)
        .unwrap();
    assert_eq!(service.run("health"), rejected);
}
