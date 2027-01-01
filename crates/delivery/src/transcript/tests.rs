use std::{fs, path::PathBuf};

use iarsee_private_store::Error as StoreError;

use super::*;
use crate::Delivery;

const KEY: [u8; 32] = [41; 32];
const BINDING: Binding = Binding {
    room: [42; 32],
    local_pin: [43; 32],
    peer_pin: [44; 32],
};

fn database() -> (tempfile::TempDir, PathBuf, Store) {
    let directory = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = directory.path().join("offline.sqlite");
    let store = Store::open(&path, KEY).unwrap();
    (directory, path, store)
}

fn line(source: Source, text: &str) -> Line {
    Line {
        source,
        text: Zeroizing::new(text.to_owned()),
    }
}

#[test]
fn save_once_and_reopen_in_display_order() {
    let (_dir, path, store) = database();
    let competing = Store::open_existing(&path, KEY).unwrap();
    assert!(matches!(inspect(&store), Err(Error::NotInitialized)));
    let lines = [
        line(Source::LocalDelivered, "  synthetic opening  "),
        line(Source::Peer, "synthetic reply 🐚"),
        line(Source::LocalUnconfirmed, "synthetic follow-up"),
        line(Source::LocalQueued, "synthetic last message"),
    ];
    create(store, BINDING, &lines).unwrap();
    assert!(matches!(
        create(competing, BINDING, &lines[..1]),
        Err(Error::Store(StoreError::Conflict {
            expected: 0,
            actual: 1
        }))
    ));
    let reopened = Store::open_existing(&path, KEY).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(inspect(&reopened).unwrap(), BINDING);
    assert!(matches!(
        Delivery::inspect_binding(&reopened),
        Err(Error::InvalidCheckpoint)
    ));
    assert!(read(reopened, BINDING).unwrap() == lines);
    assert!(fs::read(&path).unwrap() == before);
    for entry in lines {
        let needle = entry.text.as_bytes();
        assert!(!before.windows(needle.len()).any(|window| window == needle));
    }
    assert!(matches!(
        Store::open_existing(&path, [45; 32]),
        Err(StoreError::AuthenticationFailed)
    ));
}

#[test]
fn requires_the_exact_room_and_pin_roles() {
    let (_dir, path, store) = database();
    create(store, BINDING, &[line(Source::Peer, "test")]).unwrap();
    for binding in [
        Binding {
            room: [0; 32],
            ..BINDING
        },
        Binding {
            local_pin: [0; 32],
            ..BINDING
        },
        Binding {
            peer_pin: [0; 32],
            ..BINDING
        },
        Binding {
            local_pin: BINDING.peer_pin,
            peer_pin: BINDING.local_pin,
            ..BINDING
        },
    ] {
        let reopened = Store::open_existing(&path, KEY).unwrap();
        assert!(matches!(
            read(reopened, binding),
            Err(Error::BindingMismatch)
        ));
    }
}

#[test]
fn invalid_input_leaves_room_for_a_maximum_size_save() {
    let (_dir, path, store) = database();
    assert!(matches!(
        create(store, BINDING, &[]),
        Err(Error::InvalidCheckpoint)
    ));
    let open = || Store::open_existing(&path, KEY).unwrap();
    let too_many = vec![line(Source::Peer, "x"); 129];
    assert!(matches!(
        create(open(), BINDING, &too_many),
        Err(Error::InvalidCheckpoint)
    ));
    let full = "é".repeat(2048);
    for invalid in [
        "",
        " \u{2003}",
        "x\n",
        "x\0",
        "x\u{85}",
        "x\u{061c}",
        "x\u{200f}",
        "x\u{2028}",
        "x\u{202e}",
        "x\u{2066}",
        "x\u{2069}",
        &format!("{full}x"),
    ] {
        let lines = [
            line(Source::Peer, "valid"),
            line(Source::LocalDelivered, invalid),
        ];
        assert!(matches!(
            create(open(), BINDING, &lines),
            Err(Error::InvalidCheckpoint)
        ));
    }
    assert!(matches!(inspect(&open()), Err(Error::NotInitialized)));
    let lines = vec![line(Source::Peer, &full); 128];
    create(open(), BINDING, &lines).unwrap();
    assert!(read(open(), BINDING).unwrap() == lines);
}

fn payload(lines: &[(Source, &str)]) -> Vec<u8> {
    postcard::to_allocvec(&(MAGIC, VERSION, BINDING, lines)).unwrap()
}

fn reject_invalid(store: Store) {
    assert!(matches!(inspect(&store), Err(Error::InvalidCheckpoint)));
    assert!(matches!(
        read(store, BINDING),
        Err(Error::InvalidCheckpoint)
    ));
}

#[test]
fn validates_all_authenticated_contents_before_returning_a_binding_or_lines() {
    let good = payload(&[(Source::Peer, "ok")]);
    let mut trailing = good.clone();
    trailing.push(0);
    let mut invalid_utf8 = good.clone();
    *invalid_utf8.last_mut().unwrap() = 0xff;
    let unknown_source =
        postcard::to_allocvec(&(MAGIC, VERSION, BINDING, vec![(4u8, "ok")])).unwrap();
    for bytes in [
        vec![],
        MAGIC.to_vec(),
        good[..good.len() - 1].to_vec(),
        trailing,
        invalid_utf8,
        unknown_source,
        payload(&[]),
        payload(&[
            (Source::Peer, "ok"),
            (Source::LocalUnconfirmed, "bad\u{202e}"),
        ]),
        payload(&[(Source::Peer, "x"); 129]),
        payload(&[(Source::Peer, &"x".repeat(4097))]),
    ] {
        let (_dir, _, mut store) = database();
        store.commit(0, &bytes).unwrap();
        reject_invalid(store);
    }
}

#[test]
fn rejects_future_versions_and_delivery_checkpoints() {
    let (_dir, _, mut store) = database();
    let mut future = payload(&[(Source::Peer, "ok")]);
    future[MAGIC.len()] = 2;
    store.commit(0, &future).unwrap();
    assert!(matches!(inspect(&store), Err(Error::UnsupportedVersion(2))));
    assert!(matches!(
        read(store, BINDING),
        Err(Error::UnsupportedVersion(2))
    ));

    let (_dir, path, store) = database();
    Delivery::create_with_draft(store, BINDING, b"synthetic draft").unwrap();
    reject_invalid(Store::open_existing(&path, KEY).unwrap());
}

#[test]
fn even_a_valid_payload_is_rejected_after_a_second_commit() {
    let (_dir, _, mut store) = database();
    let bytes = payload(&[(Source::Peer, "ok")]);
    store.commit(0, &bytes).unwrap();
    assert_eq!(inspect(&store).unwrap(), BINDING);
    store.commit(1, &bytes).unwrap();
    reject_invalid(store);
}

#[test]
fn reauthenticates_after_open() {
    let (_dir, path, store) = database();
    create(store, BINDING, &[line(Source::Peer, "test")]).unwrap();
    let reopened = Store::open_existing(&path, KEY).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE snapshot SET sealed = zeroblob(length(sealed))", [])
        .unwrap();
    assert!(matches!(
        inspect(&reopened),
        Err(Error::Store(StoreError::AuthenticationFailed))
    ));
    assert!(matches!(
        read(reopened, BINDING),
        Err(Error::Store(StoreError::AuthenticationFailed))
    ));
}
