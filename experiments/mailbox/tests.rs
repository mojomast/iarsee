use crate::mls::{Device, Envelope, Error as MlsError};
use crate::queue::{Error::*, MAX_ITEM_BYTES, MAX_ITEMS, Mailbox, Status::*, TTL_SECONDS};

fn pair() -> (Device, Device, Mailbox) {
    let a = Device::new("alice");
    let b = Device::new("bob");
    let queue = Mailbox::new(a.pin(), b.pin());
    (a, b, queue)
}

// Synthetic opaque entries for queue limits and ordering only.
pub(crate) fn opaque(id: u64, bytes: usize) -> Envelope {
    Envelope {
        id,
        welcome: Box::new([0]),
        message: vec![1; bytes - 1].into(),
    }
}

#[test]
fn offline_delivery_and_lost_ack() {
    super::main();
}

#[test]
fn same_name_does_not_grant_queue_access() {
    let (a, b, mut queue) = pair();
    let fake_a = Device::new("alice");
    let fake_b = Device::new("bob");
    let item = opaque(1, 3);
    assert_eq!(queue.put(fake_a.caller(), &item), Err(Unauthorized));
    assert_eq!(queue.put(a.caller(), &item), Ok(Stored));
    assert!(matches!(queue.peek(fake_b.caller()), Err(Unauthorized)));
    assert_eq!(queue.ack(fake_b.caller(), 1), Err(Unauthorized));
    assert_eq!(queue.ack(a.caller(), 1), Err(Unauthorized));
    assert_eq!(queue.peek(b.caller()).unwrap().unwrap().id, 1);
}

#[test]
fn substituted_key_package_or_sender_fails_independent_pin_check() {
    let (a, b, _) = pair();
    let fake_b = Device::new("bob");
    assert!(matches!(
        a.seal(&b.pin(), &fake_b.publish().unwrap(), 1, b"test"),
        Err(MlsError::WrongRecipient)
    ));
    let fake_a = Device::new("alice");
    let item = fake_a
        .seal(&b.pin(), &b.publish().unwrap(), 1, b"test")
        .unwrap();
    assert_eq!(b.open(&a.pin(), &item), Err(MlsError::WrongRoster));
}

#[test]
fn wrong_device_cannot_open_a_copied_envelope() {
    let (a, b, _) = pair();
    let item = a.seal(&b.pin(), &b.publish().unwrap(), 1, b"test").unwrap();
    let other = Device::new("bob");
    assert_eq!(other.open(&a.pin(), &item), Err(MlsError::InvalidWelcome));
    assert_eq!(b.open(&a.pin(), &item).unwrap(), b"test");
}

#[test]
fn authenticated_id_must_match_queue_id() {
    let (a, b, _) = pair();
    let mut item = a.seal(&b.pin(), &b.publish().unwrap(), 1, b"test").unwrap();
    item.id = 2;
    assert_eq!(b.open(&a.pin(), &item), Err(MlsError::WrongId));
}

#[test]
fn damaged_ciphertext_is_not_acked_and_expires() {
    let (a, b, mut queue) = pair();
    let mut item = a.seal(&b.pin(), &b.publish().unwrap(), 1, b"test").unwrap();
    *item.message.last_mut().unwrap() ^= 1;
    queue.put(a.caller(), &item).unwrap();
    let head = queue.peek(b.caller()).unwrap().unwrap();
    assert_eq!(b.open(&a.pin(), head), Err(MlsError::InvalidMessage));
    assert!(queue.peek(b.caller()).unwrap().is_some());
    queue.advance(TTL_SECONDS).unwrap();
    assert!(queue.peek(b.caller()).unwrap().is_none());
}

#[test]
fn retries_cannot_extend_expiry_or_overwrite_or_resurrect_entries() {
    let (a, b, mut queue) = pair();
    let first = opaque(1, 2);
    assert_eq!(queue.put(a.caller(), &first), Ok(Stored));
    queue.advance(TTL_SECONDS - 1).unwrap();
    assert_eq!(queue.put(a.caller(), &first), Ok(AlreadyPending));
    assert_eq!(queue.put(a.caller(), &opaque(1, 3)), Err(Conflict));
    let second = opaque(2, 2);
    queue.put(a.caller(), &second).unwrap();
    assert_eq!(queue.ack(b.caller(), 2), Err(WrongHead));
    queue.advance(1).unwrap();
    assert_eq!(queue.ack(b.caller(), 1), Err(WrongHead));
    assert_eq!(queue.put(a.caller(), &first), Err(Stale));
    assert_eq!(queue.peek(b.caller()).unwrap().unwrap().id, 2);
    queue.ack(b.caller(), 2).unwrap();
    assert_eq!(queue.ack(b.caller(), 2), Err(WrongHead));
    assert_eq!(queue.put(a.caller(), &second), Err(Stale));
}

#[test]
fn count_cap_does_not_evict_or_consume_rejected_id() {
    let (a, b, mut queue) = pair();
    for id in 1..=MAX_ITEMS as u64 {
        queue.put(a.caller(), &opaque(id, 2)).unwrap();
    }
    let next = opaque(MAX_ITEMS as u64 + 1, 2);
    assert_eq!(queue.put(a.caller(), &next), Err(Full));
    queue.ack(b.caller(), 1).unwrap();
    assert_eq!(queue.put(a.caller(), &next), Ok(Stored));
}

#[test]
fn individual_and_total_byte_limits_are_inclusive() {
    let (a, b, mut queue) = pair();
    assert_eq!(
        queue.put(a.caller(), &opaque(1, MAX_ITEM_BYTES + 1)),
        Err(InvalidSize)
    );
    for id in 1..=2 {
        queue.put(a.caller(), &opaque(id, MAX_ITEM_BYTES)).unwrap();
    }
    assert_eq!(queue.put(a.caller(), &opaque(3, 2)), Err(Full));
    queue.ack(b.caller(), 1).unwrap();
    assert_eq!(queue.put(a.caller(), &opaque(3, 2)), Ok(Stored));
}
