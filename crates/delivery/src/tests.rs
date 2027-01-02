use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const KEY: [u8; 32] = [11; 32];
const BINDING: Binding = Binding {
    room: [23; 32],
    local_pin: [25; 32],
    peer_pin: [29; 32],
};
const ATTEMPT: Attempt = [31; 16];
const MESSAGE: &[u8] = b"the only pending message";

fn database() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = directory.path().join("conversation.sqlite");
    (directory, path)
}

fn open(path: &Path, create: bool) -> Delivery {
    Delivery::open(Store::open(path, KEY).unwrap(), BINDING, create).unwrap()
}

#[test]
fn initial_draft_is_atomic_and_cannot_replace_an_existing_checkpoint() {
    let (_directory, path) = database();
    let store = Store::open(&path, KEY).unwrap();
    let competing = Store::open_existing(&path, KEY).unwrap();
    let delivery = Delivery::create_with_draft(store, BINDING, MESSAGE).unwrap();
    let checkpoint = delivery.checkpoint().unwrap();
    assert_eq!(checkpoint.revision, 1);
    assert!(checkpoint.binding == BINDING);
    assert!(checkpoint.draft.unwrap().as_bytes() == MESSAGE);
    assert!(checkpoint.pending.is_empty());
    assert_eq!(checkpoint.next_sequence, 1);
    drop(delivery);

    let other = Binding {
        room: [99; 32],
        ..BINDING
    };
    for (store, binding) in [
        (competing, BINDING),
        (Store::open_existing(&path, KEY).unwrap(), other),
    ] {
        assert!(matches!(
            Delivery::create_with_draft(store, binding, b"replacement"),
            Err(Error::Store(iarsee_private_store::Error::Conflict {
                expected: 0,
                actual: 1
            }))
        ));
    }
    let checkpoint = open(&path, false).checkpoint().unwrap();
    assert_eq!(checkpoint.revision, 1);
    assert!(checkpoint.draft.unwrap().as_bytes() == MESSAGE);
}

#[test]
fn oversized_initial_draft_leaves_revision_zero_available() {
    let (_directory, path) = database();
    let store = Store::open(&path, KEY).unwrap();
    let oversized = vec![1; MAX_BODY_BYTES + 1];
    assert!(matches!(
        Delivery::create_with_draft(store, BINDING, &oversized),
        Err(Error::BodyTooLarge)
    ));
    let store = Store::open_existing(&path, KEY).unwrap();
    assert!(store.read().unwrap().is_none());
    let largest = &oversized[..MAX_BODY_BYTES];
    let delivery = Delivery::create_with_draft(store, BINDING, largest).unwrap();
    assert!(delivery.checkpoint().unwrap().draft.unwrap().as_bytes() == largest);
}

#[test]
fn inspection_requires_a_checkpoint_and_leaves_the_store_unchanged() {
    let (_directory, path) = database();
    let store = Store::open(&path, KEY).unwrap();
    assert!(matches!(
        Delivery::inspect_binding(&store),
        Err(Error::NotInitialized)
    ));
    assert!(store.read().unwrap().is_none());
    let mut delivery = Delivery::open(store, BINDING, true).unwrap();
    delivery.set_draft(1, Some(MESSAGE)).unwrap();
    drop(delivery);

    let store = Store::open_existing(&path, KEY).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(Delivery::inspect_binding(&store).unwrap() == BINDING);
    assert!(fs::read(&path).unwrap() == before);
    let delivery = Delivery::open(store, BINDING, false).unwrap();
    let checkpoint = delivery.checkpoint().unwrap();
    assert_eq!(checkpoint.revision, 2);
    assert!(checkpoint.draft.unwrap().as_bytes() == MESSAGE);
}

#[test]
fn inspection_authenticates_again_after_open() {
    let (_directory, path) = database();
    drop(open(&path, true));
    let store = Store::open_existing(&path, KEY).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE snapshot SET revision = revision + 1", [])
        .unwrap();
    assert!(matches!(
        Delivery::inspect_binding(&store),
        Err(Error::Store(
            iarsee_private_store::Error::AuthenticationFailed
        ))
    ));
}

#[test]
fn binds_once_and_never_replaces_an_existing_checkpoint() {
    let (_directory, path) = database();
    assert!(matches!(
        Delivery::open(Store::open(&path, KEY).unwrap(), BINDING, false),
        Err(Error::NotInitialized)
    ));
    let delivery = open(&path, true);
    let initial = delivery.checkpoint().unwrap();
    assert_eq!(initial.binding, BINDING);
    assert_eq!(initial.revision, 1);
    assert_eq!(initial.next_sequence, 1);

    for binding in [
        Binding {
            room: [99; 32],
            ..BINDING
        },
        Binding {
            local_pin: [99; 32],
            ..BINDING
        },
        Binding {
            peer_pin: [99; 32],
            ..BINDING
        },
        Binding {
            local_pin: BINDING.peer_pin,
            peer_pin: BINDING.local_pin,
            ..BINDING
        },
    ] {
        assert!(matches!(
            Delivery::open(Store::open(&path, KEY).unwrap(), binding, true),
            Err(Error::BindingMismatch)
        ));
    }
    assert!(matches!(
        Store::open(&path, [99; 32]),
        Err(iarsee_private_store::Error::AuthenticationFailed)
    ));
    assert_eq!(
        open(&path, false).checkpoint().unwrap().revision,
        initial.revision
    );
}

#[test]
fn outbound_retries_keep_sequence_and_do_not_clear_a_later_draft() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    let revision = delivery.checkpoint().unwrap().revision;
    delivery.set_draft(revision, Some(MESSAGE)).unwrap();
    assert!(matches!(
        delivery.set_draft(revision, None),
        Err(Error::Store(iarsee_private_store::Error::Conflict { .. }))
    ));
    assert!(matches!(
        delivery.enqueue(1, ATTEMPT, b"other", true),
        Err(Error::DraftChanged)
    ));
    assert_eq!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
        OutboundStatus::Queued
    );
    let state = delivery.checkpoint().unwrap();
    assert!(state.draft.is_none());
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.next_sequence, 2);
    assert_eq!(state.pending[0].body.as_bytes(), MESSAGE);
    drop(delivery);

    let mut delivery = open(&path, false);
    assert_eq!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
        OutboundStatus::Queued
    );
    assert_eq!(delivery.checkpoint().unwrap().revision, state.revision);
    assert!(matches!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, false),
        Err(Error::SequenceConflict)
    ));
    assert!(matches!(
        delivery.enqueue(1, [0; 16], MESSAGE, true),
        Err(Error::SequenceConflict)
    ));
    assert!(matches!(delivery.acknowledge(1), Err(Error::NotSubmitted)));
    assert_eq!(
        delivery.mark_submitted(1).unwrap(),
        OutboundStatus::Submitted
    );
    drop(delivery);

    let mut delivery = open(&path, false);
    assert_eq!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
        OutboundStatus::Submitted
    );
    let revision = delivery.checkpoint().unwrap().revision;
    delivery.set_draft(revision, Some(b"later draft")).unwrap();
    assert_eq!(
        delivery.acknowledge(1).unwrap(),
        OutboundStatus::Acknowledged
    );
    let state = delivery.checkpoint().unwrap();
    assert_eq!(
        delivery.acknowledge(1).unwrap(),
        OutboundStatus::Acknowledged
    );
    assert_eq!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
        OutboundStatus::Acknowledged
    );
    assert!(matches!(
        delivery.enqueue(1, ATTEMPT, b"other", true),
        Err(Error::SequenceConflict)
    ));
    let after_retry = delivery.checkpoint().unwrap();
    assert_eq!(after_retry.revision, state.revision);
    assert!(after_retry.pending.is_empty());
    assert_eq!(after_retry.acknowledged_through, 1);
    assert_eq!(after_retry.draft.unwrap().as_bytes(), b"later draft");
}

#[test]
fn reviewed_submission_rejects_divergent_front_or_tail_at_the_same_revision() {
    let queue = |front: &[u8], tail: &[u8]| {
        let (directory, path) = database();
        let mut delivery = open(&path, true);
        delivery.enqueue(1, ATTEMPT, front, false).unwrap();
        delivery.enqueue(2, [42; 16], tail, false).unwrap();
        (directory, delivery)
    };
    let (_original, mut delivery) = queue(MESSAGE, b"next");
    let state = delivery.checkpoint().unwrap();
    let digest = state.content_digest().unwrap();
    for (_dir, mut other) in [queue(b"different", b"next"), queue(MESSAGE, b"different")] {
        assert_eq!(other.checkpoint().unwrap().revision, state.revision);
        assert!(matches!(
            other.prepare_reviewed_front(state.revision, 1, ATTEMPT, digest),
            Err(Error::SequenceConflict)
        ));
        let after = other.checkpoint().unwrap();
        assert_eq!(after.revision, state.revision);
        assert_eq!(after.submitted_through, 0);
    }
    for _ in 0..2 {
        let current = delivery.checkpoint().unwrap();
        let item = delivery
            .prepare_reviewed_front(
                current.revision,
                1,
                ATTEMPT,
                current.content_digest().unwrap(),
            )
            .unwrap();
        assert_eq!(item.body.as_bytes(), MESSAGE);
    }
    assert_eq!(delivery.checkpoint().unwrap().revision, state.revision + 1);
}

#[test]
fn prepare_front_commits_once_and_reopens_with_the_original_item() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    delivery.set_draft(1, Some(MESSAGE)).unwrap();
    delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap();
    delivery.enqueue(2, [42; 16], b"next", false).unwrap();
    let reviewed = delivery.checkpoint().unwrap();
    let front = &reviewed.pending[0];
    let item = delivery
        .prepare_front(reviewed.revision, front.sequence, front.attempt)
        .unwrap();
    assert_eq!(item.sequence, 1);
    assert_eq!(item.attempt, ATTEMPT);
    assert_eq!(item.body.as_bytes(), MESSAGE);
    assert!(item.cleared_draft);
    drop(delivery);

    let mut reopened = open(&path, false);
    let sent = reopened.checkpoint().unwrap();
    assert_eq!(sent.revision, reviewed.revision + 1);
    assert_eq!((sent.submitted_through, sent.acknowledged_through), (1, 0));
    assert_eq!(sent.pending.len(), 2);
    assert!(matches!(
        reopened.prepare_front(reviewed.revision, 1, ATTEMPT),
        Err(Error::Store(iarsee_private_store::Error::Conflict { .. }))
    ));
    assert!(matches!(
        reopened.prepare_front(sent.revision, 1, [42; 16]),
        Err(Error::SequenceConflict)
    ));
    let retry = reopened.prepare_front(sent.revision, 1, ATTEMPT).unwrap();
    assert_eq!(retry.sequence, item.sequence);
    assert_eq!(retry.attempt, item.attempt);
    assert!(retry.body == item.body && retry.cleared_draft);
    assert_eq!(reopened.checkpoint().unwrap().revision, sent.revision);
}

#[test]
fn prepare_front_rejects_mismatches_and_unrelated_writes_without_submission() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    assert!(matches!(
        delivery.prepare_front(1, 1, ATTEMPT),
        Err(Error::NotQueued)
    ));
    assert_eq!(delivery.checkpoint().unwrap().revision, 1);
    delivery.enqueue(1, ATTEMPT, MESSAGE, false).unwrap();
    delivery.enqueue(2, [42; 16], b"next", false).unwrap();
    let revision = delivery.checkpoint().unwrap().revision;
    assert!(matches!(
        delivery.prepare_front(revision, 0, ATTEMPT),
        Err(Error::InvalidSequence)
    ));
    assert!(matches!(
        delivery.prepare_front(revision, 2, [42; 16]),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    assert!(matches!(
        delivery.prepare_front(revision, 1, [42; 16]),
        Err(Error::SequenceConflict)
    ));
    let mut other = open(&path, false);
    assert_eq!(other.checkpoint().unwrap().revision, revision);
    other.set_draft(revision, Some(b"unrelated")).unwrap();
    assert!(matches!(
        delivery.prepare_front(revision, 1, ATTEMPT),
        Err(Error::Store(iarsee_private_store::Error::Conflict { expected, actual }))
            if expected == revision && actual == revision + 1
    ));
    let current = other.checkpoint().unwrap();
    assert_eq!(current.revision, revision + 1);
    assert_eq!(current.submitted_through, 0);
    assert_eq!(current.draft.unwrap().as_bytes(), b"unrelated");
}

#[test]
fn prepare_front_never_redirects_a_pre_ack_review_to_the_next_message() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    delivery.enqueue(1, ATTEMPT, MESSAGE, false).unwrap();
    delivery.enqueue(2, [42; 16], b"next", false).unwrap();
    delivery.mark_submitted(1).unwrap();
    let reviewed = delivery.checkpoint().unwrap();
    let front = &reviewed.pending[0];
    let mut other = open(&path, false);
    other.acknowledge(1).unwrap();
    let revision = other.checkpoint().unwrap().revision;
    assert!(matches!(
        delivery.prepare_front(reviewed.revision, front.sequence, front.attempt),
        Err(Error::Store(iarsee_private_store::Error::Conflict { .. }))
    ));
    assert!(matches!(
        delivery.prepare_front(revision, front.sequence, front.attempt),
        Err(Error::SequenceGap {
            expected: 2,
            actual: 1
        })
    ));
    let current = other.checkpoint().unwrap();
    assert_eq!(current.revision, revision);
    assert_eq!(current.submitted_through, 1);
    assert_eq!(current.pending.len(), 1);
    let next = &current.pending[0];
    let item = delivery
        .prepare_front(current.revision, next.sequence, next.attempt)
        .unwrap();
    assert_eq!(item.sequence, 2);
    assert_eq!(item.body.as_bytes(), b"next");
}

#[test]
fn gaps_do_not_skip_required_prior_submission_or_acknowledgment() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    assert!(matches!(delivery.mark_submitted(1), Err(Error::NotQueued)));
    assert!(matches!(
        delivery.enqueue(2, ATTEMPT, MESSAGE, false),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    for sequence in [1, 2] {
        delivery
            .enqueue(sequence, [sequence as u8; 16], MESSAGE, false)
            .unwrap();
    }
    let revision = delivery.checkpoint().unwrap().revision;
    assert!(matches!(
        delivery.mark_submitted(2),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(open(&path, false).checkpoint().unwrap().revision, revision);
    delivery.mark_submitted(1).unwrap();
    delivery.mark_submitted(2).unwrap();
    assert!(matches!(
        delivery.acknowledge(2),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    delivery.acknowledge(1).unwrap();
    delivery.acknowledge(2).unwrap();
    assert!(delivery.checkpoint().unwrap().pending.is_empty());
}

#[test]
fn inbound_cursor_survives_restart_and_only_exact_recent_retries_are_duplicates() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    assert!(matches!(
        delivery.receive(0, MESSAGE),
        Err(Error::InvalidSequence)
    ));
    assert!(matches!(
        delivery.receive(2, MESSAGE),
        Err(Error::SequenceGap {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(
        delivery.receive(1, MESSAGE).unwrap(),
        InboundStatus::Accepted
    );
    drop(delivery);
    let mut delivery = open(&path, false);
    let first = delivery.checkpoint().unwrap();
    assert_eq!(first.inbound_replay[0].body.as_bytes(), MESSAGE);
    assert_eq!(
        delivery.receive(1, MESSAGE).unwrap(),
        InboundStatus::Duplicate
    );
    assert!(matches!(
        delivery.receive(1, b"changed"),
        Err(Error::SequenceConflict)
    ));
    assert_eq!(delivery.checkpoint().unwrap().revision, first.revision);
    for sequence in 2..=(REPLAY_WINDOW as u64 + 1) {
        delivery.receive(sequence, &sequence.to_be_bytes()).unwrap();
    }
    let checkpoint = open(&path, false).checkpoint().unwrap();
    assert_eq!(checkpoint.inbound_through, REPLAY_WINDOW as u64 + 1);
    assert_eq!(checkpoint.inbound_replay.len(), REPLAY_WINDOW);
    assert_eq!(checkpoint.inbound_replay[0].sequence, 2);
    assert!(matches!(
        delivery.receive(1, MESSAGE),
        Err(Error::ReplayExpired)
    ));
    assert_eq!(delivery.checkpoint().unwrap().revision, checkpoint.revision);
}

#[test]
fn bounded_outbox_and_receipts_never_turn_old_retries_into_new_messages() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    let too_large = vec![0; MAX_BODY_BYTES + 1];
    let revision = delivery.checkpoint().unwrap().revision;
    assert!(matches!(
        delivery.set_draft(revision, Some(&too_large)),
        Err(Error::BodyTooLarge)
    ));
    assert!(matches!(
        delivery.enqueue(1, ATTEMPT, &too_large, false),
        Err(Error::BodyTooLarge)
    ));
    assert!(matches!(
        delivery.receive(1, &too_large),
        Err(Error::BodyTooLarge)
    ));
    assert_eq!(delivery.checkpoint().unwrap().revision, revision);

    for sequence in 1..=MAX_PENDING as u64 {
        delivery.enqueue(sequence, ATTEMPT, MESSAGE, false).unwrap();
    }
    let last = MAX_PENDING as u64 + 1;
    assert!(matches!(
        delivery.enqueue(last, ATTEMPT, MESSAGE, false),
        Err(Error::OutboxFull)
    ));
    delivery.mark_submitted(1).unwrap();
    delivery.acknowledge(1).unwrap();
    delivery.enqueue(last, ATTEMPT, MESSAGE, false).unwrap();
    for sequence in 2..=last {
        delivery.mark_submitted(sequence).unwrap();
        delivery.acknowledge(sequence).unwrap();
    }
    assert_eq!(last, REPLAY_WINDOW as u64 + 1);
    let snapshot = delivery.checkpoint().unwrap();
    assert!(matches!(
        snapshot.enqueue_status(1, ATTEMPT, MESSAGE, false),
        Err(Error::ReplayExpired)
    ));
    assert!(matches!(
        snapshot.enqueue_status(last, ATTEMPT, b"other text", false),
        Err(Error::SequenceConflict)
    ));
    assert!(matches!(
        snapshot.enqueue_status(last, ATTEMPT, MESSAGE, true),
        Err(Error::SequenceConflict)
    ));
    assert!(matches!(
        snapshot.enqueue_status(last + 1, ATTEMPT, MESSAGE, false),
        Err(Error::NotQueued)
    ));
    assert_eq!(
        snapshot
            .enqueue_status(last, ATTEMPT, MESSAGE, false)
            .unwrap(),
        OutboundStatus::Acknowledged
    );
    assert_eq!(delivery.checkpoint().unwrap().revision, snapshot.revision);
    assert!(matches!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, false),
        Err(Error::ReplayExpired)
    ));
    assert_eq!(
        delivery.acknowledge(1).unwrap(),
        OutboundStatus::Acknowledged
    );
    assert_eq!(delivery.checkpoint().unwrap().next_sequence, last + 1);
}

#[test]
fn rejects_other_versions_and_invalid_checkpoint_contents_without_resetting() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    let mut raw = Store::open(&path, KEY).unwrap();
    let (revision, good) = raw.read().unwrap().unwrap();

    let mut future = good.clone();
    future[4] = 2;
    let revision = raw.commit(revision, &future).unwrap();
    assert!(matches!(
        Delivery::inspect_binding(&raw),
        Err(Error::UnsupportedVersion(2))
    ));
    assert!(matches!(
        delivery.receive(1, MESSAGE),
        Err(Error::UnsupportedVersion(2))
    ));
    assert!(matches!(
        Delivery::open(Store::open(&path, KEY).unwrap(), BINDING, true),
        Err(Error::UnsupportedVersion(2))
    ));
    assert_eq!(raw.read().unwrap().unwrap(), (revision, future));

    let mut trailing = good;
    trailing.push(0);
    let revision = raw.commit(revision, &trailing).unwrap();
    assert!(matches!(
        Delivery::inspect_binding(&raw),
        Err(Error::InvalidCheckpoint)
    ));
    assert!(matches!(
        delivery.checkpoint(),
        Err(Error::InvalidCheckpoint)
    ));
    let mut invalid = Checkpoint::empty(BINDING);
    invalid.next_sequence = 2; // A sequence was allocated with no outbox entry.
    let malformed = format::encode(&invalid).unwrap();
    let revision = raw.commit(revision, &malformed).unwrap();
    assert!(matches!(
        Delivery::inspect_binding(&raw),
        Err(Error::InvalidCheckpoint)
    ));
    assert!(matches!(
        delivery.checkpoint(),
        Err(Error::InvalidCheckpoint)
    ));
    assert_eq!(raw.read().unwrap().unwrap(), (revision, malformed.to_vec()));
}

#[test]
fn full_checkpoint_fits_and_decoding_enforces_collection_bounds() {
    let (_directory, path) = database();
    let mut checkpoint = Checkpoint::empty(BINDING);
    let full_body = vec![127; MAX_BODY_BYTES];
    checkpoint.draft = Some(Body::new(&full_body).unwrap());
    checkpoint.acknowledged_through = REPLAY_WINDOW as u64;
    checkpoint.submitted_through = checkpoint.acknowledged_through;
    for sequence in 1..=checkpoint.acknowledged_through {
        checkpoint.receipts.push(Receipt {
            sequence,
            attempt: ATTEMPT,
            body_digest: [0; 32],
            cleared_draft: false,
        });
    }
    checkpoint.next_sequence = checkpoint.acknowledged_through + MAX_PENDING as u64 + 1;
    for sequence in checkpoint.acknowledged_through + 1..checkpoint.next_sequence {
        checkpoint.pending.push(Outgoing {
            sequence,
            attempt: ATTEMPT,
            body: Body::new(&full_body).unwrap(),
            cleared_draft: false,
        });
    }
    checkpoint.inbound_through = REPLAY_WINDOW as u64;
    for sequence in 1..=checkpoint.inbound_through {
        checkpoint.inbound_replay.push(Incoming {
            sequence,
            body: Body::new(&full_body).unwrap(),
        });
    }
    let mut raw = Store::open(&path, KEY).unwrap();
    let revision = raw
        .commit(0, &format::encode(&checkpoint).unwrap())
        .unwrap();
    let full = open(&path, false).checkpoint().unwrap();
    assert_eq!(full.pending.len(), MAX_PENDING);
    assert_eq!(full.inbound_replay.len(), REPLAY_WINDOW);
    assert_eq!(full.draft.unwrap().as_bytes(), full_body);

    checkpoint.pending.push(Outgoing {
        sequence: checkpoint.next_sequence,
        attempt: ATTEMPT,
        body: Body::new(MESSAGE).unwrap(),
        cleared_draft: false,
    });
    checkpoint.next_sequence += 1;
    raw.commit(revision, &format::encode(&checkpoint).unwrap())
        .unwrap();
    assert!(matches!(
        Delivery::open(Store::open(&path, KEY).unwrap(), BINDING, true),
        Err(Error::InvalidCheckpoint)
    ));
}

#[test]
fn interrupted_enqueue_preserves_draft_and_sequence_then_retries_once() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    let revision = delivery.checkpoint().unwrap().revision;
    delivery.set_draft(revision, Some(MESSAGE)).unwrap();
    let revision = delivery.checkpoint().unwrap().revision;
    drop(delivery);

    interrupt_update(&path, "enqueue");
    let old = open(&path, false).checkpoint().unwrap();
    assert_eq!(old.revision, revision);
    assert_eq!(old.next_sequence, 1);
    assert!(old.pending.is_empty());
    assert_eq!(old.draft.unwrap().as_bytes(), MESSAGE);
    assert!(child_update(&path, "enqueue").status().unwrap().success());

    let mut delivery = open(&path, false);
    let committed = delivery.checkpoint().unwrap();
    assert_eq!(committed.revision, revision + 1);
    assert_eq!(committed.next_sequence, 2);
    assert_eq!(committed.pending.len(), 1);
    assert!(committed.draft.is_none());
    assert_eq!(
        delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
        OutboundStatus::Queued
    );
    assert_eq!(delivery.checkpoint().unwrap().revision, committed.revision);
}

#[test]
fn interrupted_preparation_leaves_the_review_valid_until_submission_commits() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    delivery.enqueue(1, ATTEMPT, MESSAGE, false).unwrap();
    let revision = delivery.checkpoint().unwrap().revision;
    drop(delivery);

    interrupt_update(&path, "prepare");
    let mut reopened = open(&path, false);
    let recovered = reopened.checkpoint().unwrap();
    assert_eq!(recovered.revision, revision);
    assert_eq!(recovered.submitted_through, 0);
    let item = reopened.prepare_front(revision, 1, ATTEMPT).unwrap();
    assert_eq!(item.body.as_bytes(), MESSAGE);
    let committed = open(&path, false).checkpoint().unwrap();
    assert_eq!(committed.revision, revision + 1);
    assert_eq!(committed.submitted_through, 1);
}

#[test]
fn interrupted_receive_keeps_the_full_replay_window_until_commit() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    delivery.enqueue(1, ATTEMPT, b"reply", false).unwrap();
    let next = REPLAY_WINDOW as u64 + 1;
    for sequence in 1..next {
        delivery.receive(sequence, b"prior").unwrap();
    }
    let before = delivery.checkpoint().unwrap();
    drop(delivery);

    interrupt_update(&path, "receive");
    let old = open(&path, false).checkpoint().unwrap();
    assert_eq!(old.revision, before.revision);
    assert_eq!(
        old.content_digest().unwrap(),
        before.content_digest().unwrap()
    );
    assert_eq!(old.inbound_replay[0].sequence, 1);
    assert_eq!(old.inbound_through, next - 1);

    assert!(child_update(&path, "receive").status().unwrap().success());
    let mut reopened = open(&path, false);
    assert_eq!(
        reopened.receive(next, MESSAGE).unwrap(),
        InboundStatus::Duplicate
    );
    let after = reopened.checkpoint().unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.inbound_replay.len(), REPLAY_WINDOW);
    assert_eq!(after.inbound_replay[0].sequence, 2);
    assert_eq!(
        after.inbound_replay.last().unwrap().body.as_bytes(),
        MESSAGE
    );
    assert_eq!(after.inbound_through, next);
    assert_eq!(after.pending[0].body.as_bytes(), b"reply");
    assert_eq!(after.submitted_through, 0);
}

#[test]
fn interrupted_ack_keeps_submitted_message_retryable_until_receipt_commits() {
    let (_directory, path) = database();
    let mut delivery = open(&path, true);
    delivery.enqueue(1, ATTEMPT, MESSAGE, false).unwrap();
    delivery.mark_submitted(1).unwrap();
    let revision = delivery.checkpoint().unwrap().revision;
    drop(delivery);

    interrupt_update(&path, "ack");
    let old = open(&path, false).checkpoint().unwrap();
    assert_eq!(old.revision, revision);
    assert_eq!(old.submitted_through, 1);
    assert_eq!(old.acknowledged_through, 0);
    assert_eq!(old.pending[0].body.as_bytes(), MESSAGE);
    assert!(old.receipts.is_empty());
    assert!(child_update(&path, "ack").status().unwrap().success());

    let mut reopened = open(&path, false);
    let checkpoint = reopened.checkpoint().unwrap();
    assert_eq!(checkpoint.revision, revision + 1);
    assert_eq!(checkpoint.acknowledged_through, 1);
    assert!(checkpoint.pending.is_empty());
    assert_eq!(
        reopened.enqueue(1, ATTEMPT, MESSAGE, false).unwrap(),
        OutboundStatus::Acknowledged
    );
}

fn interrupt_update(path: &Path, operation: &str) {
    let mut interrupted = child_update(path, operation)
        .env("IARSEE_DELIVERY_TEST_PAUSE", "1")
        .spawn()
        .unwrap();
    wait_for_file(&mut interrupted, &path.with_file_name("ready"));
    let mut reader = rusqlite::Connection::open(path).unwrap();
    let read_lock = reader.transaction().unwrap();
    read_lock
        .query_row("SELECT revision FROM snapshot", [], |row| {
            row.get::<_, u64>(0)
        })
        .unwrap();
    fs::write(path.with_file_name("go"), b"go").unwrap();
    // The read lock prevents commit. Wait until SQLite starts its journal so
    // the child is interrupted during an actual delivery write.
    wait_for_file(
        &mut interrupted,
        &path.with_file_name("conversation.sqlite-journal"),
    );
    interrupted.kill().unwrap();
    assert!(!interrupted.wait().unwrap().success());
    read_lock.commit().unwrap();
}

fn wait_for_file(writer: &mut Child, path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fs::metadata(path).is_ok_and(|metadata| metadata.len() > 0) {
        assert!(
            writer.try_wait().unwrap().is_none(),
            "writer exited before {path:?}"
        );
        assert!(Instant::now() < deadline, "writer never reached {path:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn child_update(path: &Path, operation: &str) -> Command {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "tests::update_worker"])
        .env("IARSEE_DELIVERY_TEST_DATABASE", path)
        .env("IARSEE_DELIVERY_TEST_OPERATION", operation);
    child
}

#[test]
fn update_worker() {
    let Some(path) = std::env::var_os("IARSEE_DELIVERY_TEST_DATABASE") else {
        return;
    };
    let path = Path::new(&path);
    let mut delivery = open(path, false);
    if std::env::var_os("IARSEE_DELIVERY_TEST_PAUSE").is_some() {
        fs::write(path.with_file_name("ready"), b"ready").unwrap();
        let go = path.with_file_name("go");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !go.exists() {
            assert!(Instant::now() < deadline, "parent never released writer");
            thread::sleep(Duration::from_millis(5));
        }
    }
    match std::env::var("IARSEE_DELIVERY_TEST_OPERATION")
        .unwrap()
        .as_str()
    {
        "enqueue" => assert_eq!(
            delivery.enqueue(1, ATTEMPT, MESSAGE, true).unwrap(),
            OutboundStatus::Queued
        ),
        "prepare" => {
            let reviewed = delivery.checkpoint().unwrap();
            delivery
                .prepare_reviewed_front(
                    reviewed.revision,
                    1,
                    ATTEMPT,
                    reviewed.content_digest().unwrap(),
                )
                .unwrap();
        }
        "receive" => assert_eq!(
            delivery.receive(REPLAY_WINDOW as u64 + 1, MESSAGE).unwrap(),
            InboundStatus::Accepted
        ),
        "ack" => assert_eq!(
            delivery.acknowledge(1).unwrap(),
            OutboundStatus::Acknowledged
        ),
        operation => panic!("unknown test operation {operation}"),
    }
    // Simulate completion without returning the result to the caller.
    std::process::exit(0);
}
