use iarsee_sdk::shared::{
    DeferredSnapshot, Delivery, Effect, Error, Gap, Grant, Participant, Permission, Replica, Scope,
    SharedApp, Status, VERSION,
    poll::{Choice, Choice::*, MAX_VOTERS, Poll},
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

// The host keeps the authenticated sender separately from each proposed effect.
// Replays keep the original revision but look up the sender's grant again.
struct Simulation {
    grants: [Grant; 3],
    peers: [Replica<Poll>; 3],
    log: Vec<(usize, Effect<Option<Choice>>)>,
    state: Poll,
}

impl Simulation {
    fn new(instance: u8, ids: [u8; 3]) -> Self {
        let grants = ids.map(|id| {
            let mut grant = writer(id);
            grant.participant.scope.instance = [instance; 32];
            grant
        });
        Self {
            grants,
            peers: grants.map(open),
            log: Vec::new(),
            state: Poll::default(),
        }
    }

    fn commit(&mut self, sender: usize, choice: Choice, recipients: &[usize]) {
        let effect = self.peers[sender].propose(Some(choice)).unwrap();
        let grant = self.grants[sender];
        let scope = self.grants[0].participant.scope;
        effect.authorize(scope, grant.participant, grant).unwrap();
        self.state = self
            .state
            .transition(grant.participant, &effect.operation)
            .unwrap();
        self.log.push((sender, effect));
        for &peer in recipients {
            assert_eq!(self.deliver(self.log.len(), peer), Ok(Delivery::Applied));
        }
    }

    fn deliver(&mut self, revision: usize, peer: usize) -> Result<Delivery, Error> {
        let (sender, effect) = &self.log[revision - 1];
        let grant = self.grants[*sender];
        self.peers[peer].receive(revision as u64, effect, grant.participant, grant)
    }

    fn schedule(&self, sender: usize, peer: usize) -> DeferredSnapshot<Poll> {
        self.peers[sender]
            .defer_snapshot(self.grants[peer])
            .unwrap()
    }

    fn recover(
        &mut self,
        sender: usize,
        peer: usize,
        transfer: DeferredSnapshot<Poll>,
    ) -> Result<(), Error> {
        let current = self.grants[sender];
        self.peers[peer].recover_checked(transfer, current.participant, current, self.grants[peer])
    }

    fn revoke(&mut self, peer: usize) {
        self.peers[peer].revoke();
        self.grants[peer].generation += 1;
        self.grants[peer].permission = Permission::Revoked;
    }

    fn reapprove(&mut self, peer: usize) {
        self.grants[peer].generation += 1;
        self.grants[peer].permission = Permission::Write;
        self.peers[peer] =
            Replica::open(VERSION, self.grants[peer], self.log.len() as u64).unwrap();
    }

    fn assert_converged(&self) {
        for peer in &self.peers {
            assert_eq!(peer.status(), Status::Live);
            assert_eq!(peer.revision(), self.log.len() as u64);
            assert_eq!(peer.state(), Ok(&self.state));
        }
    }
}

#[test]
fn expired_writer_history_requires_a_fresh_checkpoint_then_tail_replay() {
    let [alice, bob, charlie] = [0, 1, 2];
    let mut sim = Simulation::new(2, [1, 2, 3]);
    sim.commit(bob, Morning, &[alice, bob, charlie]);
    let prefix = sim.state.clone();
    sim.commit(alice, Afternoon, &[alice, bob]);
    let old_producer = sim.schedule(alice, charlie);
    sim.commit(bob, Afternoon, &[alice, bob]);
    let gap = Gap {
        first: 2,
        through: 3,
    };
    assert_eq!(sim.deliver(3, charlie), Ok(Delivery::Gap(gap)));

    sim.revoke(alice);
    assert_eq!(sim.deliver(2, charlie), Err(Error::Unauthorized));
    let old_recipient = sim.schedule(bob, charlie);
    sim.reapprove(alice);
    assert_eq!(sim.deliver(2, charlie), Err(Error::StaleGrant));
    assert_eq!(
        sim.recover(alice, charlie, old_producer),
        Err(Error::StaleGrant)
    );
    assert_eq!(sim.peers[charlie].status(), Status::CatchingUp(gap));
    assert_eq!(sim.peers[charlie].state(), Ok(&prefix));

    // Bob still has the committed vote that even Alice cannot replay now.
    assert_eq!(sim.deliver(1, alice), Ok(Delivery::Applied));
    assert_eq!(sim.deliver(2, alice), Err(Error::StaleGrant));
    sim.recover(bob, alice, sim.schedule(bob, alice)).unwrap();
    assert_eq!(sim.peers[alice].state(), Ok(&sim.state));

    sim.revoke(charlie);
    sim.reapprove(charlie);
    assert_eq!(sim.deliver(1, charlie), Ok(Delivery::Applied));
    assert_eq!(
        sim.recover(bob, charlie, old_recipient),
        Err(Error::StaleGrant)
    );
    assert_eq!(sim.peers[charlie].status(), Status::CatchingUp(gap));
    assert_eq!(sim.peers[charlie].state(), Ok(&prefix));

    // The head advances while the newly approved writer's transfer is in flight.
    let fresh = sim.schedule(alice, charlie);
    sim.commit(alice, Morning, &[alice, bob]);
    let ahead = sim.schedule(alice, charlie);
    assert_eq!(
        sim.recover(alice, charlie, ahead),
        Err(Error::InvalidRevision)
    );
    assert_eq!(sim.peers[charlie].status(), Status::CatchingUp(gap));
    assert_eq!(sim.peers[charlie].state(), Ok(&prefix));
    assert_eq!(
        sim.deliver(4, charlie),
        Ok(Delivery::Gap(Gap { through: 4, ..gap }))
    );
    sim.recover(alice, charlie, fresh).unwrap();
    assert_eq!(sim.peers[charlie].state().unwrap().tally(), (0, 2));
    assert_eq!(
        sim.peers[charlie].status(),
        Status::CatchingUp(Gap {
            first: 4,
            through: 4
        })
    );
    assert_eq!(sim.peers[charlie].propose(None), Err(Error::CatchingUp));
    assert_eq!(sim.deliver(4, charlie), Ok(Delivery::Applied));
    sim.commit(charlie, Morning, &[alice, bob, charlie]);
    assert_eq!(sim.state.tally(), (2, 1));
    sim.assert_converged();
}

#[test]
fn late_traffic_from_replaced_instance_cannot_fill_or_extend_the_new_gap() {
    let [alice, bob, charlie] = [0, 1, 2];
    let mut old = Simulation::new(2, [1, 2, 3]);
    old.commit(alice, Afternoon, &[alice, bob]);
    old.commit(bob, Afternoon, &[alice, bob]);
    let late = old.schedule(bob, charlie);
    old.commit(alice, Morning, &[alice, bob]);
    old.commit(bob, Morning, &[alice, bob]);
    old.revoke(charlie);

    let mut new = Simulation::new(3, [4, 5, 6]);
    new.commit(alice, Morning, &[alice, bob, charlie]);
    let prefix = new.state.clone();
    new.commit(bob, Morning, &[alice, bob]);
    let valid = new.schedule(bob, charlie);
    new.commit(alice, Afternoon, &[alice, bob]);
    let gap = Gap {
        first: 2,
        through: 3,
    };
    assert_eq!(new.deliver(3, charlie), Ok(Delivery::Gap(gap)));

    // Both checkpoints are at revision 2. Only the replacement's is eligible.
    let producer = old.grants[bob];
    let target = &mut new.peers[charlie];
    assert_eq!(
        target.recover_checked(late, producer.participant, producer, new.grants[charlie]),
        Err(Error::WrongScope)
    );
    for revision in [2, 4] {
        let (sender, effect) = &old.log[revision - 1];
        let grant = old.grants[*sender];
        assert_eq!(
            target.receive(revision as u64, effect, grant.participant, grant),
            Err(Error::WrongScope)
        );
    }
    assert_eq!(target.state(), Ok(&prefix));
    assert_eq!(target.status(), Status::CatchingUp(gap));
    new.recover(bob, charlie, valid).unwrap();
    assert_eq!(new.deliver(3, charlie), Ok(Delivery::Applied));
    new.assert_converged();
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
