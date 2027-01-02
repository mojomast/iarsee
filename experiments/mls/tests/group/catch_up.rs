//! One epoch, with the fixture supplying the pin-to-endpoint mapping, access
//! decisions, trusted prefix/target and retained ciphertext. Scheduler commits
//! here mean in-memory acceptance only. Clean checkpoints separately exercise
//! restore with the operator's keys and witness; there is no crash transaction.
use super::{AppReview, CredentialWithKey, Participant, Session, Source, group, ship, transcript};
use iarsee_room_core::{
    DeviceId, RoomId,
    catch_up::{CatchUp, Commit, Error, Response, Review, Scope, Status},
};

fn endpoint_id(member: &Participant) -> DeviceId {
    DeviceId(member.endpoint.fingerprint())
}

fn scope(reader: &Participant, sender: DeviceId, generation: u64) -> Scope {
    Scope {
        group: RoomId(reader.group.group_id().as_slice().try_into().unwrap()),
        sender,
        epoch: reader.group.epoch().as_u64(),
        generation,
    }
}

fn commit_line(
    run: &mut CatchUp,
    current: Option<Scope>,
    reader: &mut Participant,
    pins: &[CredentialWithKey; 3],
    devices: &[DeviceId; 3],
) -> Result<Commit, Error> {
    run.commit_next(current, |request, wire| {
        // commit_next checks the current grant, including generation. Bind
        // that grant to the receiver's live MLS state before consuming bytes.
        let expected = request.scope;
        if reader.group.group_id().as_slice() != expected.group.0
            || reader.group.epoch().as_u64() != expected.epoch
        {
            return Commit::Rejected;
        }
        // receive authenticates the MLS group, epoch and pinned author. Check
        // the author's own chat stamp before either transcript or log changes.
        let result = reader.receive(pins, wire, |client, sender, bytes| {
            let sequence = bytes
                .strip_prefix(transcript::PREFIX)
                .and_then(|body| body.get(sender))
                .copied()
                .map(u64::from);
            if devices[sender] != expected.sender || sequence != Some(request.sequence) {
                return Err("wrong chat position");
            }
            client.accept(sender, &bytes, Source::Live)?;
            client.history.push((sender, bytes));
            Ok(())
        });
        match result {
            Ok(()) => Commit::AuthenticatedAndCommitted,
            Err(_) => Commit::Rejected,
        }
    })
}

#[tokio::test]
async fn returning_creator_recovers_reversed_history_from_a_retaining_peer() {
    let (members, pins) = group();
    let devices = members.each_ref().map(endpoint_id);
    let [mut alice, mut bob, mut charlie] = members;
    let first = bob.say("Planning a walk.");
    alice.deliver(&bob, &pins, &first).await;
    charlie.deliver(&bob, &pins, &first).await;
    let offline = alice.suspend().unwrap();

    // Charlie keeps Bob's original frames while Alice is away.
    let second = bob.say("Meet at the bridge.");
    let third = bob.say("At noon.");
    for wire in [&second, &third] {
        assert_eq!(charlie.deliver(&bob, &pins, wire).await, 1);
    }
    let reply = charlie.say("See you there.");
    bob.deliver(&charlie, &pins, &reply).await;
    let away = bob.suspend().unwrap();
    let mut alice = offline
        .resume(&pins, [None; 3], AppReview::Enabled)
        .unwrap();
    assert_eq!(alice.deliver(&charlie, &pins, &reply).await, 2);
    assert_eq!(alice.chat.missing(), 2);
    let before = alice.chat.progress();
    let prefix = u64::from(before.0[1]);
    let target = u64::from(charlie.chat.progress().0[1]);
    assert_eq!((prefix, target), (1, 3));
    let relay = endpoint_id(&charlie);
    let old = scope(&alice, devices[1], 1);
    let mut run = CatchUp::new(old, &[devices[2]], prefix, target).unwrap();
    let pending = run.poll(Some(old), 0).unwrap().unwrap();
    let incoming = ship(&charlie, &alice, &second).await.unwrap();
    let late = Response::Event {
        scope: old,
        sequence: 2,
        bytes: &incoming,
    };
    // Access lapses in transit. The same MLS ciphertext must still be usable
    // under a fresh decision, without restoring or rewinding Alice.
    assert_eq!(
        run.respond(None, &pending, relay, late, 1),
        Err(Error::Unauthorized)
    );
    assert_eq!(run.progress().status, Status::Revoked);
    assert_eq!(run.progress().buffered, 0);
    assert_eq!(run.progress().committed, prefix);
    assert_eq!(
        commit_line(&mut run, None, &mut alice, &pins, &devices),
        Err(Error::Unauthorized)
    );
    assert_eq!(alice.chat.progress(), before);
    assert_eq!(alice.history.len(), 2);
    assert_eq!(alice.session, Session::Ready);

    let fresh = scope(&alice, devices[1], 2);
    let current = Some(fresh);
    run.reset(fresh, &[devices[2], devices[1]], prefix, target)
        .unwrap();
    let gap = run.poll(current, 2).unwrap().unwrap();
    let last = run.poll(current, 2).unwrap().unwrap();
    assert!(gap.sequence == 2 && gap.source == devices[1]);
    assert!(last.sequence == 3 && last.source == relay);
    let later = ship(&charlie, &alice, &third).await.unwrap();
    let event = Response::Event {
        scope: fresh,
        sequence: 3,
        bytes: &later,
    };
    run.respond(current, &last, relay, event, 3).unwrap();
    assert_eq!(run.progress().buffered, 1);
    assert_eq!(
        commit_line(&mut run, current, &mut alice, &pins, &devices),
        Err(Error::NotReady)
    );
    assert_eq!(alice.chat.visible(), [(1, "Planning a walk.")]);

    // Advance the fixture clock past offline Bob's timeout and retry delay.
    assert!(run.poll(current, gap.deadline_ms).unwrap().is_none());
    let retry = run.progress().wake_at_ms.unwrap();
    let fallback = run.poll(current, retry).unwrap().unwrap();
    assert!(fallback.sequence == gap.sequence && fallback.source == relay);
    let earlier = ship(&charlie, &alice, &second).await.unwrap();
    let event = Response::Event {
        scope: fresh,
        sequence: 2,
        bytes: &earlier,
    };
    run.respond(current, &fallback, relay, event, retry)
        .unwrap();
    for position in 2..=3 {
        assert_eq!(
            commit_line(&mut run, current, &mut alice, &pins, &devices),
            Ok(Commit::AuthenticatedAndCommitted)
        );
        assert_eq!(run.progress().committed, position);
        assert_eq!(u64::from(alice.chat.progress().0[1]), position);
    }
    assert_eq!(run.progress().status, Status::Complete);
    assert_eq!(alice.chat, charlie.chat);
    assert_eq!(alice.chat.missing(), 0);

    let mut alice = alice
        .suspend()
        .unwrap()
        .resume(&pins, [None; 3], AppReview::Enabled)
        .unwrap();
    assert_eq!(alice.chat, charlie.chat);
    assert_eq!(
        alice.chat.visible(),
        [
            (1, "Planning a walk."),
            (1, "Meet at the bridge."),
            (1, "At noon."),
            (2, "See you there."),
        ]
    );
    assert_eq!(alice.apply(&pins, &second), Err("MLS"));
    let mut bob = away.resume(&pins, [None; 3], AppReview::Enabled).unwrap();
    let ack = alice.say("Count me in.");
    for peer in [&mut bob, &mut charlie] {
        assert_eq!(peer.deliver(&alice, &pins, &ack).await, 0);
        assert_eq!(peer.chat, alice.chat);
    }
}

#[test]
fn valid_mls_from_the_wrong_author_or_position_cannot_advance_the_prefix() {
    for wrong_author in [true, false] {
        let (members, pins) = group();
        let devices = members.each_ref().map(endpoint_id);
        let [mut alice, mut bob, mut charlie] = members;
        let wire = if wrong_author {
            charlie.say("Different sender.")
        } else {
            bob.say("Missing first line.");
            bob.say("Different position.")
        };
        let expected = scope(&alice, devices[1], 1);
        let current = Some(expected);
        let mut run = CatchUp::new(expected, &[devices[2]], 0, 1).unwrap();
        let request = run.poll(current, 0).unwrap().unwrap();
        let event = Response::Event {
            scope: expected,
            sequence: 1,
            bytes: &wire,
        };
        run.respond(current, &request, endpoint_id(&charlie), event, 1)
            .unwrap();
        assert_eq!(
            commit_line(&mut run, current, &mut alice, &pins, &devices),
            Ok(Commit::Rejected)
        );
        assert_eq!(
            run.progress().status,
            Status::ReviewNeeded(Review::RejectedEvent)
        );
        assert_eq!(run.progress().committed, 0);
        assert_eq!(alice.chat.progress(), ([0; 3], [0; 3], 0));
        assert!(alice.history.is_empty());
        assert_eq!(alice.session, Session::NeedsNewSession);
    }
}
