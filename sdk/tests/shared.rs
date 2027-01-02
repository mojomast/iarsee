use iarsee_sdk::shared::{
    Delivery, Effect, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp,
    Status, VERSION,
    poll::{Choice::*, MAX_VOTERS, Poll},
};

fn writer(id: u8) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [2; 32],
                package: Poll::PACKAGE,
            },
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    }
}

fn open(local: Grant) -> Replica<Poll> {
    Replica::open(VERSION, local, 0).unwrap()
}

#[test]
fn version_scope_and_author_are_checked_before_advancing_or_recording_gaps() {
    let alice = writer(1);
    let bob = writer(2);
    let mut peer = open(bob);
    let vote = open(alice).propose(Some(Morning)).unwrap();
    assert!(matches!(
        Replica::<Poll>::open(2, alice, 0),
        Err(Error::UnsupportedVersion)
    ));
    let future = Effect { version: 2, ..vote };
    assert_eq!(
        peer.receive(4, &future, alice.participant, alice),
        Err(Error::UnsupportedVersion)
    );
    assert_eq!(
        peer.receive(0, &vote, alice.participant, alice),
        Err(Error::InvalidRevision)
    );
    assert_eq!(
        peer.receive(4, &vote, bob.participant, alice),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        peer.receive(4, &vote, alice.participant, bob),
        Err(Error::Unauthorized)
    );

    let scope = alice.participant.scope;
    for other in [
        Scope {
            room: [3; 32],
            ..scope
        },
        Scope {
            instance: [4; 32],
            ..scope
        },
        Scope {
            package: "different-v1",
            ..scope
        },
    ] {
        let mut foreign = alice;
        foreign.participant.scope = other;
        assert_ne!(foreign.participant, alice.participant);
        let wrong = Effect {
            author: foreign.participant,
            ..vote
        };
        assert_eq!(
            peer.receive(4, &wrong, foreign.participant, foreign),
            Err(Error::WrongScope)
        );
        if other.package != Poll::PACKAGE {
            assert!(matches!(
                Replica::<Poll>::open(VERSION, foreign, 0),
                Err(Error::WrongScope)
            ));
        }
    }
    assert_eq!(peer.status(), Status::Live);
    assert_eq!(peer.revision(), 0);
    assert_eq!(peer.state().unwrap().tally(), (0, 0));
}

#[test]
fn three_peers_converge_after_disconnect_reorder_duplicate_and_replacement() {
    let [alice, bob, charlie] = [1, 2, 3].map(writer);
    let [mut a, mut b, mut c] = [alice, bob, charlie].map(open);
    let first = a.propose(Some(Afternoon)).unwrap();
    let second = b.propose(Some(Morning)).unwrap();
    let third = c.propose(Some(Afternoon)).unwrap();
    assert_eq!(a.state().unwrap().tally(), (0, 0));
    c.disconnect();
    assert_eq!(c.propose(None), Err(Error::Disconnected));
    assert_eq!(
        c.receive(1, &first, alice.participant, alice),
        Err(Error::Disconnected)
    );
    for peer in [&mut a, &mut b] {
        peer.receive(1, &first, alice.participant, alice).unwrap();
        peer.receive(2, &second, bob.participant, bob).unwrap();
    }
    c.reconnect(charlie, 2).unwrap();
    let gap = Gap {
        first: 1,
        through: 3,
    };
    assert_eq!(
        c.receive(3, &third, charlie.participant, charlie),
        Ok(Delivery::Gap(gap))
    );
    assert_eq!(
        c.receive(2, &second, bob.participant, bob),
        Ok(Delivery::Gap(gap))
    );
    assert_eq!(c.propose(None), Err(Error::CatchingUp));
    assert_eq!(c.state().unwrap().tally(), (0, 0));
    c.disconnect();
    assert_eq!(c.reconnect(charlie, 2), Err(Error::InvalidRevision));
    c.reconnect(charlie, 3).unwrap();
    c.receive(1, &first, alice.participant, alice).unwrap();
    assert_eq!(
        c.status(),
        Status::CatchingUp(Gap {
            first: 2,
            through: 3
        })
    );
    c.receive(2, &second, bob.participant, bob).unwrap();
    for peer in [&mut a, &mut b, &mut c] {
        assert_eq!(
            peer.receive(3, &third, charlie.participant, charlie),
            Ok(Delivery::Applied)
        );
        assert_eq!(peer.status(), Status::Live);
    }
    let change = a.propose(Some(Morning)).unwrap();
    let withdraw = b.propose(None).unwrap();
    for peer in [&mut a, &mut b, &mut c] {
        peer.receive(4, &change, alice.participant, alice).unwrap();
        peer.receive(5, &withdraw, bob.participant, bob).unwrap();
        assert_eq!(
            peer.receive(1, &first, alice.participant, alice),
            Ok(Delivery::Duplicate)
        );
        assert_eq!(peer.revision(), 5);
        assert_eq!(peer.state().unwrap().tally(), (1, 1));
    }
    assert_eq!(a.state(), b.state());
    assert_eq!(b.state(), c.state());
}

#[test]
fn local_revoke_is_terminal_and_regrant_does_not_authorize_pending_effects() {
    let alice = writer(1);
    let mut a = open(alice);
    let mut b = open(writer(2));
    let pending = a.propose(Some(Morning)).unwrap();
    let snapshot = b.snapshot().unwrap();
    a.revoke();
    assert_eq!(a.status(), Status::Revoked);
    assert_eq!(a.state(), Err(Error::Revoked));
    assert_eq!(a.reconnect(alice, 0), Err(Error::Revoked));
    assert_eq!(a.propose(None), Err(Error::Revoked));
    assert_eq!(a.recover(&snapshot), Err(Error::Revoked));
    assert!(matches!(a.snapshot(), Err(Error::Revoked)));
    assert_eq!(
        a.receive(1, &pending, alice.participant, alice),
        Err(Error::Revoked)
    );
    let revoked = Grant {
        permission: Permission::Revoked,
        generation: 2,
        ..alice
    };
    let renewed = Grant {
        generation: 3,
        ..alice
    };
    assert_eq!(
        b.receive(1, &pending, alice.participant, revoked),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        b.receive(1, &pending, alice.participant, renewed),
        Err(Error::StaleGrant)
    );
    let mut stale = open(alice);
    stale.disconnect();
    assert_eq!(stale.reconnect(renewed, 0), Err(Error::StaleGrant));
    assert_eq!(stale.status(), Status::Revoked);
    let fresh = open(renewed).propose(Some(Afternoon)).unwrap();
    b.receive(1, &fresh, alice.participant, renewed).unwrap();
    assert_eq!(
        b.receive(1, &pending, alice.participant, renewed),
        Err(Error::StaleGrant)
    );
    assert_eq!(b.state().unwrap().tally(), (0, 1));
}

#[test]
fn checkpoint_recovery_preserves_read_only_grant_and_rejects_rollback_or_wrong_scope() {
    let alice = writer(1);
    let mut a = open(alice);
    let old = a.snapshot().unwrap();
    let vote = a.propose(Some(Morning)).unwrap();
    a.receive(1, &vote, alice.participant, alice).unwrap();
    let snapshot = a.snapshot().unwrap();
    let reader = Grant {
        permission: Permission::Read,
        ..writer(2)
    };
    let mut b = open(reader);
    assert_eq!(b.recover(&snapshot), Err(Error::InvalidRevision));
    b.disconnect();
    b.reconnect(reader, 2).unwrap();
    let mut other = reader;
    other.participant.scope.instance = [9; 32];
    let mut foreign = Replica::<Poll>::open(VERSION, other, 2).unwrap();
    assert_eq!(foreign.recover(&snapshot), Err(Error::WrongScope));
    b.recover(&snapshot).unwrap();
    assert_eq!(
        b.status(),
        Status::CatchingUp(Gap {
            first: 2,
            through: 2
        })
    );
    assert_eq!(b.recover(&old), Err(Error::InvalidRevision));
    assert_eq!(b.state(), a.state());
    let change = a.propose(Some(Afternoon)).unwrap();
    b.receive(2, &change, alice.participant, alice).unwrap();
    assert_eq!(b.status(), Status::Live);
    assert_eq!(b.propose(None), Err(Error::Unauthorized));
}

#[test]
fn at_capacity_only_new_voters_are_denied_and_rejections_do_not_consume_revisions() {
    let mut peer = open(writer(0));
    for id in 0..MAX_VOTERS as u8 {
        let sender = writer(id);
        let vote = open(sender).propose(Some(Morning)).unwrap();
        peer.receive(u64::from(id) + 1, &vote, sender.participant, sender)
            .unwrap();
    }
    let next = peer.revision() + 1;
    let extra = writer(255);
    let vote = open(extra).propose(Some(Afternoon)).unwrap();
    assert_eq!(
        peer.receive(next, &vote, extra.participant, extra),
        Err(Error::Capacity)
    );
    assert_eq!(peer.state().unwrap().tally(), (MAX_VOTERS, 0));
    let replace = peer.propose(Some(Afternoon)).unwrap();
    assert_eq!(
        peer.receive(next, &replace, writer(0).participant, writer(0)),
        Ok(Delivery::Applied)
    );
    assert_eq!(peer.state().unwrap().tally(), (MAX_VOTERS - 1, 1));
}
