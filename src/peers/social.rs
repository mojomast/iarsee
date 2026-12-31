//! The local friend and device books. No IRC traffic, session state or private keys.
use super::{format_key, parse_key};
use rusqlite::{Connection, OpenFlags, params};
use std::{path::PathBuf, time::Duration};

const MAX_FRIENDS: i64 = 128;
const MAX_DEVICES: i64 = 64;

#[derive(Debug, PartialEq, Eq)]
pub struct Friend {
    pub id: i64,
    pub endpoint: String,
    pub tls: bool,
    pub nick: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Device {
    pub id: i64,
    pub label: String,
    pub key: String,
}

#[derive(Default)]
pub struct Book {
    pub friends: Vec<Friend>,
    pub devices: Vec<Device>,
}

impl Book {
    pub fn device(&self, key: &str) -> Option<&Device> {
        self.devices.iter().find(|device| device.key == key)
    }
}

pub struct LocalBook(PathBuf);

const STORAGE_ERROR: &str = "The local friends and devices database is unavailable.";

impl LocalBook {
    pub fn new() -> Self {
        Self(
            crate::platform::data_dir()
                .join("social")
                .join("ritz.sqlite3"),
        )
    }

    pub fn load(&self) -> Result<Book, &'static str> {
        if !self.0.try_exists().map_err(|_| STORAGE_ERROR)? {
            return Ok(Book::default());
        }
        let db = self.open(false)?;
        let mut friends = db
            .prepare(
                "SELECT id, endpoint, tls, nick FROM friends ORDER BY endpoint, nick, id LIMIT 128",
            )
            .map_err(|_| STORAGE_ERROR)?;
        let mut devices = db
            .prepare("SELECT id, label, key FROM devices ORDER BY label, id LIMIT 64")
            .map_err(|_| STORAGE_ERROR)?;
        let friends = friends
            .query_map([], |r| {
                Ok(Friend {
                    id: r.get(0)?,
                    endpoint: r.get(1)?,
                    tls: r.get(2)?,
                    nick: r.get(3)?,
                })
            })
            .and_then(Iterator::collect)
            .map_err(|_| STORAGE_ERROR)?;
        let devices = devices
            .query_map([], |r| {
                Ok(Device {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    key: r.get(2)?,
                })
            })
            .and_then(Iterator::collect)
            .map_err(|_| STORAGE_ERROR)?;
        Ok(Book { friends, devices })
    }

    pub fn add_friend(
        &self,
        endpoint: &str,
        tls: bool,
        nick: &str,
        mapping: &str,
    ) -> Result<(), &'static str> {
        let nick = nick.trim();
        if !safe_text(nick, 128)
            || nick.chars().any(char::is_whitespace)
            || nick.starts_with(['#', '&', '+', '!', '@', '%', '~', '/', ':', '$'])
            || nick.contains([',', '*', '?', '!', '@'])
            || !safe_text(endpoint, 512)
        {
            return Err("Enter a valid nickname on the selected live IRC connection.");
        }
        let endpoint = endpoint.to_ascii_lowercase();
        let mut db = self.open(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| STORAGE_ERROR)?;
        let mut existing = tx
            .prepare("SELECT nick FROM friends WHERE endpoint=?1 AND tls=?2")
            .map_err(|_| STORAGE_ERROR)?;
        for name in existing
            .query_map(params![endpoint, tls], |row| row.get::<_, String>(0))
            .map_err(|_| STORAGE_ERROR)?
        {
            if same_nick(&name.map_err(|_| STORAGE_ERROR)?, nick, mapping) {
                return Err("This nickname is already saved for this endpoint.");
            }
        }
        drop(existing);
        let changed = tx
            .execute(
                "INSERT INTO friends(endpoint, tls, nick) SELECT ?1, ?2, ?3
             WHERE (SELECT count(*) FROM friends) < ?4",
                params![endpoint, tls, nick, MAX_FRIENDS],
            )
            .map_err(|_| STORAGE_ERROR)?;
        if changed == 0 {
            return Err("The friend list is full.");
        }
        tx.commit().map_err(|_| STORAGE_ERROR)
    }

    pub fn forget_friend(&self, id: i64) -> Result<(), &'static str> {
        self.open(false)?
            .execute("DELETE FROM friends WHERE id = ?1", [id])
            .map(|_| ())
            .map_err(|_| STORAGE_ERROR)
    }

    pub fn trust_device(&self, label: &str, key: &str, own_key: &str) -> Result<(), &'static str> {
        let label = label.trim();
        if !safe_text(label, 64) {
            return Err("Enter a device label of up to 64 bytes.");
        }
        let key = format_key(parse_key(key).map_err(|_| "Enter a valid contact public key.")?);
        if key == own_key {
            return Err("This is your own current key.");
        }
        let changed = self
            .open(true)?
            .execute(
                "INSERT OR IGNORE INTO devices(label, key) SELECT ?1, ?2
             WHERE (SELECT count(*) FROM devices) < ?3",
                params![label, key, MAX_DEVICES],
            )
            .map_err(|_| STORAGE_ERROR)?;
        if changed == 0 {
            return Err("This device key is already saved, or the device list is full.");
        }
        Ok(())
    }

    pub fn forget_device(&self, id: i64) -> Result<(), &'static str> {
        self.open(false)?
            .execute("DELETE FROM devices WHERE id = ?1", [id])
            .map(|_| ())
            .map_err(|_| STORAGE_ERROR)
    }

    fn open(&self, create: bool) -> Result<Connection, &'static str> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            let dir = self.0.parent().ok_or(STORAGE_ERROR)?;
            crate::platform::ensure_private_dir(dir).map_err(|_| STORAGE_ERROR)?;
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(&self.0, flags).map_err(|_| STORAGE_ERROR)?;
        db.busy_timeout(Duration::from_millis(100))
            .map_err(|_| STORAGE_ERROR)?;
        if create {
            crate::platform::harden_private_file(&self.0).map_err(|_| STORAGE_ERROR)?;
            db.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS friends (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    endpoint TEXT NOT NULL, tls INTEGER NOT NULL, nick TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS devices (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    label TEXT NOT NULL, key TEXT NOT NULL UNIQUE
                 );
                 COMMIT;",
            )
            .map_err(|_| STORAGE_ERROR)?;
        }
        Ok(db)
    }
}

fn safe_text(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' |
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub fn same_nick(left: &str, right: &str, mapping: &str) -> bool {
    let fold = |c: char| match (mapping, c) {
        ("rfc1459" | "strict-rfc1459", '{') => '[',
        ("rfc1459" | "strict-rfc1459", '}') => ']',
        ("rfc1459" | "strict-rfc1459", '|') => '\\',
        ("rfc1459", '~') => '^',
        (_, c) => c.to_ascii_lowercase(),
    };
    left.chars().map(fold).eq(right.chars().map(fold))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_records_require_explicit_writes_and_stay_separate() {
        let directory = super::super::tests::TestDirectory::new();
        let path = directory.0.join("ritz.sqlite3");
        let store = LocalBook(path.clone());
        assert!(store.load().unwrap().friends.is_empty());
        assert!(!path.exists());

        let me = format_key(super::super::Identity::generate().public_key());
        let guest = format_key(super::super::Identity::generate().public_key());
        store
            .add_friend("irc.example:6697", true, "A[", "rfc1459")
            .unwrap();
        assert!(
            store
                .add_friend("IRC.EXAMPLE:6697", true, "a{", "rfc1459")
                .is_err()
        );
        store
            .add_friend("irc.example:6697", false, "a{", "rfc1459")
            .unwrap();
        assert!(store.trust_device("Me", &me, &me).is_err());
        store.trust_device("Guest", &guest, &me).unwrap();
        assert!(store.trust_device("Different label", &guest, &me).is_err());

        let reopened = LocalBook(path);
        let book = reopened.load().unwrap();
        assert_eq!(book.friends.len(), 2);
        let device = book.device(&guest).unwrap();
        assert_eq!(device.label, "Guest");
        reopened.forget_device(device.id).unwrap();
        reopened.forget_friend(book.friends[0].id).unwrap();
        let book = reopened.load().unwrap();
        assert_eq!(book.friends.len(), 1);
        assert!(book.devices.is_empty());
    }

    #[test]
    fn nick_comparison_follows_live_irc_case_mapping() {
        assert!(same_nick("Nick[", "nick{", "rfc1459"));
        assert!(same_nick("Nick\\", "nick|", "strict-rfc1459"));
        assert!(!same_nick("Nick~", "nick^", "strict-rfc1459"));
        assert!(!same_nick("Nick[", "nick{", "ascii"));
    }
}
