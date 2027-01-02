//! One epoch, with the fixture supplying the pin-to-endpoint mapping, access
//! decisions, trusted prefix/target and retained ciphertext. Scheduler commits
//! here mean in-memory acceptance only. Clean checkpoints separately exercise
//! restore with the operator's keys and witness; there is no crash transaction.
use super::{
    AppReview, CredentialWithKey, LIMIT, Participant, Session, Source, group, ship, transcript,
};
use iarsee_direct::{Host, inspect, join};
use iarsee_room_core::{
    DeviceId, RoomId,
    catch_up::{CatchUp, Commit, Error, Response, Review, Scope, Status},
};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
    time::timeout,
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

// Split journey's one-frame transfer at the authenticated connection. The
// worker owns only channels and ciphertext; the controller keeps the request,
// authorization decision and MLS state. No request metadata goes on the wire.
async fn dispatch(
    from: &Participant,
    to: &Participant,
    [source, reader]: [DeviceId; 2],
    wire: Vec<u8>,
) -> JoinHandle<(DeviceId, Vec<u8>)> {
    const WAIT: Duration = Duration::from_secs(10);
    from.require_ready().unwrap();
    to.require_ready().unwrap();
    let (from, to) = (&from.endpoint, &to.endpoint);
    assert!((1..=LIMIT).contains(&wire.len()));
    let (peer, mut tx, mut rx) = timeout(WAIT, async {
        let host = Host::bind(from, Ipv4Addr::LOCALHOST, &to.card())
            .await
            .unwrap();
        let invitation = host.invitation();
        let (addr, peer, guest) = inspect(&invitation).unwrap();
        assert!(addr.ip().is_loopback());
        assert!(DeviceId(peer) == source && DeviceId(guest) == reader);
        let (tx, rx) = tokio::try_join!(host.accept(), join(to, &invitation)).unwrap();
        (DeviceId(peer), tx, rx)
    })
    .await
    .unwrap();
    tokio::spawn(async move {
        timeout(WAIT, async {
            let send = async {
                tx.write_u32(wire.len() as u32).await.unwrap();
                tx.write_all(&wire).await.unwrap();
                tx.flush().await.unwrap();
            };
            let receive = async {
                let len = rx.read_u32().await.unwrap() as usize;
                assert!((1..=LIMIT).contains(&len));
                let mut bytes = vec![0; len];
                rx.read_exact(&mut bytes).await.unwrap();
                (peer, bytes)
            };
            tokio::join!(send, receive).1
        })
        .await
        .unwrap()
    })
}

#[tokio::test]
async fn revoking_a_pinned_relay_discards_buffered_and_outstanding_history() {
    let (members, pins) = group();
    let devices = members.each_ref().map(endpoint_id);
    let [reader, author, relay] = devices;
    let [mut alice, mut bob, mut charlie] = members;
    let lines = [bob.say("First stop."), bob.say("Second stop.")];
    let one = ship(&bob, &charlie, &lines[0]).await.unwrap();
    let two = ship(&bob, &charlie, &lines[1]).await.unwrap();
    for wire in [&one, &two] {
        assert_eq!(charlie.apply(&pins, wire), Ok(1));
    }

    let old = scope(&alice, author, 1);
    let mut run = CatchUp::new(old, &[relay], 0, 2).unwrap();
    let first = run.poll(Some(old), 0).unwrap().unwrap();
    let second = run.poll(Some(old), 0).unwrap().unwrap();
    let delivery = dispatch(&charlie, &alice, [first.source, reader], one).await;
    let (peer, bytes) = delivery.await.unwrap();
    assert!(peer == relay && bytes == lines[0]);
    let event = Response::Event {
        scope: old,
        sequence: 1,
        bytes: &bytes,
    };
    run.respond(Some(old), &first, peer, event, 1).unwrap();
    assert_eq!(run.progress().status, Status::ReadyToCommit);
    let pending = dispatch(&charlie, &alice, [second.source, reader], two).await;
    assert_eq!(run.progress().in_flight, 1);

    // Charlie remains a pinned member but loses permission to serve history before
    // the controller commits the first line or collects the second reply.
    let fresh = scope(&alice, author, 2);
    let current = Some(fresh);
    assert_eq!(
        commit_line(&mut run, current, &mut alice, &pins, &devices),
        Err(Error::Unauthorized)
    );
    assert_eq!(run.progress().status, Status::Revoked);
    assert_eq!(run.progress().committed, 0);
    assert_eq!(run.progress().buffered_bytes, 0);
    assert_eq!(run.progress().in_flight, 0);
    assert_eq!(run.reset(old, &[relay], 0, 2), Err(Error::Unauthorized));
    run.reset(fresh, &[author], 0, 2).unwrap();
    let replacement = run.poll(current, 2).unwrap().unwrap();
    let next = run.poll(current, 2).unwrap().unwrap();
    let before = run.progress();
    let (peer, late) = pending.await.unwrap();
    assert!(peer == relay && late == lines[1]);
    let reply = |scope| Response::Event {
        scope,
        sequence: 2,
        bytes: &late,
    };
    assert_eq!(
        run.respond(current, &second, peer, reply(old), 3),
        Err(Error::StaleRequest)
    );
    assert_eq!(
        run.respond(current, &next, peer, reply(fresh), 3),
        Err(Error::Unauthorized)
    );
    assert_eq!(run.progress(), before);
    assert_eq!(alice.session, Session::Ready);
    assert!(alice.history.is_empty());
    assert_eq!(alice.chat.progress(), ([0; 3], [0; 3], 0));

    // The original ciphertext still authenticates once, without rewinding MLS.
    for (request, wire) in [replacement, next].into_iter().zip(lines) {
        let delivery = dispatch(&bob, &alice, [request.source, reader], wire).await;
        let (peer, bytes) = delivery.await.unwrap();
        let event = Response::Event {
            scope: fresh,
            sequence: request.sequence,
            bytes: &bytes,
        };
        run.respond(current, &request, peer, event, 4).unwrap();
        assert_eq!(
            commit_line(&mut run, current, &mut alice, &pins, &devices),
            Ok(Commit::AuthenticatedAndCommitted)
        );
    }
    assert_eq!(run.progress().status, Status::Complete);
    assert_eq!(run.progress().committed, 2);
    assert_eq!(alice.chat, bob.chat);
    assert_eq!(alice.chat, charlie.chat);
    assert_eq!(alice.apply(&pins, &late), Err("MLS"));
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
