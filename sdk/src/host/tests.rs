use super::*;
use crate::{
    shared::{
        Participant, Scope, checklist::Item, pixel_board::Pixel, poll::Choice, sequencer::SetCell,
    },
    transfer::{DASHBOARD, GAME, LEADERBOARD, PATTERN_VIEWER, TASK_WIDGET},
};

fn grant(package: &'static str, instance: u8) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                package,
                room: [1; 32],
                instance: [instance; 32],
            },
            pseudonym: [instance + 10; 32],
        },
        permission: Permission::Write,
        generation: 1,
    }
}

struct Registry {
    export: Consent,
    import: Consent,
    access: Access,
}

impl std::ops::Deref for Registry {
    type Target = Access;
    fn deref(&self) -> &Access {
        &self.access
    }
}

fn authorized(mapped: Request) -> Registry {
    let export = Consent::issue(Direction::Export, mapped);
    let import = Consent::issue(Direction::Import, mapped);
    Registry {
        access: Access::lookup(mapped, Some(&export), Some(&import)),
        export,
        import,
    }
}

fn setup<A: Producer>(
    destination: &'static str,
    op: A::Operation,
    budget: Budget,
) -> (Host<A>, Registry) {
    let producer = grant(A::PACKAGE, 2);
    let mut mapped = Request {
        producer,
        consumer: grant(destination, 3),
        resource: [4; 32],
        revision: 0,
    };
    let mut host = Host::new(
        Replica::<A>::open(VERSION, producer, 0).unwrap(),
        mapped,
        budget,
    )
    .unwrap();
    mapped.revision = host.commit(mapped, op).unwrap();
    (host, authorized(mapped))
}

fn route<A: Producer>(destination: &'static str, op: A::Operation, expected: Payload) {
    let (mut host, access) = setup::<A>(destination, op, Budget::new(2, expected.bytes() * 2));
    for side in [Direction::Export, Direction::Import] {
        let denied = Access::lookup(
            access.mapped,
            (side != Direction::Export).then_some(&access.export),
            (side != Direction::Import).then_some(&access.import),
        );
        assert!(matches!(host.review(&denied), Err(Error::Unauthorized)));
        let (ticket, _, preview) = host.review(&access).unwrap();
        assert_eq!(*preview, expected);
        assert_eq!(host.confirm(ticket, &denied), Err(Error::Unauthorized));
        assert!(host.view(&access).is_err());
    }
    let ticket = host.review(&access).unwrap().0;
    host.confirm(ticket, &access).unwrap();
    assert_eq!(host.view(&access), Ok(&expected));
    let queued = host.review(&access).unwrap().0;
    host.suspend().unwrap();
    host.revoke();
    assert!(host.confirm(queued, &access).is_err());
    assert_eq!(host.resume(access.mapped), Err(Error::Revoked));
    assert_eq!(host.restart(access.mapped), Err(Error::Revoked));
    assert!(host.review(&access).is_err());
    assert_eq!(host.view(&access), Err(Error::Revoked));
}

#[test]
fn all_routes_recheck_both_policies_and_stop_on_revoke() {
    route::<Poll>(
        DASHBOARD,
        Some(Choice::Afternoon),
        Payload::Tally {
            morning: 0,
            afternoon: 1,
        },
    );
    route::<Checklist>(
        TASK_WIDGET,
        Item {
            slot: 31,
            label: "hidden".into(),
            done: true,
        },
        Payload::TaskCounts { open: 0, done: 1 },
    );
    route::<GameScore>(LEADERBOARD, (), Payload::Score(1));
    let mut board = [[0; 16]; 16];
    board[1][3] = 4;
    route::<PixelBoard>(
        GAME,
        Pixel {
            x: 3,
            y: 1,
            color: 4,
        },
        Payload::Sprite(Box::new(board)),
    );
    let mut pattern = [[false; 16]; 8];
    pattern[1][3] = true;
    route::<Sequencer>(
        PATTERN_VIEWER,
        SetCell {
            row: 1,
            step: 3,
            active: true,
        },
        Payload::Pattern(Box::new(pattern)),
    );
}

#[test]
fn withdrawal_and_renewal_invalidate_cached_and_pending_effects() {
    for side in [Direction::Export, Direction::Import] {
        let (mut host, mut registry) = setup::<Poll>(DASHBOARD, None, Budget::new(2, 4));
        let target = registry.mapped;
        let first = host.review(&registry).unwrap().0;
        host.confirm(first, &registry).unwrap();
        let queued = host.review(&registry).unwrap().0;
        let record = match side {
            Direction::Export => &mut registry.export,
            Direction::Import => &mut registry.import,
        };
        record.withdraw();
        *record = Consent::issue(side, target);
        let renewed = Access::lookup(target, Some(&registry.export), Some(&registry.import));
        assert!(host.view(&registry).is_err());
        assert!(host.view(&renewed).is_err());
        assert_eq!(host.confirm(queued, &renewed), Err(Error::Unauthorized));
        assert!(host.review(&registry).is_err());
        let fresh = host.review(&renewed).unwrap().0;
        host.confirm(fresh, &renewed).unwrap();
        assert!(host.view(&renewed).is_ok());
    }
}

#[test]
fn pending_reviews_neither_keep_entries_alive_nor_authorize_a_new_revision() {
    for side in [Direction::Export, Direction::Import] {
        let (mut host, mut registry) = setup::<Poll>(DASHBOARD, None, Budget::new(1, 2));
        let mut mapped = registry.mapped();
        let ticket = host.review(&registry).unwrap().0;
        let cached = registry.access.clone();
        match side {
            Direction::Export => registry.export = Consent::issue(side, mapped),
            Direction::Import => registry.import = Consent::issue(side, mapped),
        }
        assert_eq!(host.confirm(ticket, &cached), Err(Error::Unauthorized));
        assert!(matches!(host.review(&cached), Err(Error::Unauthorized)));

        mapped.revision = host.commit(mapped, Some(Choice::Morning)).unwrap();
        let stale = Access::lookup(mapped, Some(&registry.export), Some(&registry.import));
        assert!(matches!(host.review(&stale), Err(Error::Unauthorized)));
        let fresh = authorized(mapped);
        let ticket = host.review(&fresh).unwrap().0;
        host.confirm(ticket, &fresh).unwrap();
        assert!(host.view(&fresh).is_ok());
    }
}

#[test]
fn exact_mapping_and_latest_ticket_required() {
    let (mut host, access) = setup::<Poll>(DASHBOARD, None, Budget::new(1, 2));
    for change in [
        (|r: &mut Request| r.resource[0] += 1) as fn(&mut Request),
        |r| r.revision += 1,
        |r| r.producer.generation += 1,
        |r| r.consumer.generation += 1,
        |r| r.consumer.participant.scope.room[0] += 1,
        |r| r.consumer.participant.pseudonym[0] += 1,
        |r| r.producer.permission = Permission::Revoked,
    ] {
        let mut different = access.mapped;
        change(&mut different);
        let ticket = host.review(&access).unwrap().0;
        assert!(host.confirm(ticket, &authorized(different)).is_err());
        assert!(host.review(&authorized(different)).is_err());
    }
    let old = host.review(&access).unwrap().0;
    assert!(matches!(host.review(&access), Err(Error::Capacity)));
    host.cancel();
    let pending = host.review(&access).unwrap().0;
    assert!(host.confirm(old, &access).is_err());
    host.suspend().unwrap();
    host.resume(access.mapped).unwrap();
    assert!(host.confirm(pending, &access).is_err());
    let stale = host.review(&access).unwrap().0;
    host.commit(access.mapped, Some(Choice::Morning)).unwrap();
    assert!(host.confirm(stale, &access).is_err());
    assert!(matches!(host.review(&access), Err(Error::InvalidRevision)));
}

#[test]
fn shared_window_enforced_at_effect_and_across_restart() {
    for budget in [Budget::new(1, 4), Budget::new(2, 3)] {
        let (mut a, first) = setup::<Poll>(DASHBOARD, Some(Choice::Morning), budget.clone());
        let (mut b, second) = setup::<Poll>(DASHBOARD, None, budget);
        let queued = b.review(&second).unwrap().0;
        let old = a.review(&first).unwrap().0;
        a.restart(first.mapped).unwrap();
        assert!(a.confirm(old, &first).is_err());
        let (ticket, _, preview) = a.review(&first).unwrap();
        assert_eq!(
            *preview,
            Payload::Tally {
                morning: 1,
                afternoon: 0
            }
        );
        a.confirm(ticket, &first).unwrap();
        assert_eq!(b.confirm(queued, &second), Err(Error::Capacity));
        a.restart(first.mapped).unwrap();
        assert!(matches!(a.review(&first), Err(Error::Capacity)));
        assert!(a.view(&first).is_err());
    }
}

#[test]
fn rotation_requires_current_witness_and_new_review() {
    let (mut host, access) = setup::<Poll>(DASHBOARD, Some(Choice::Morning), Budget::new(1, 2));
    let mut current = access.mapped;
    let mut peer = current.producer;
    peer.participant.pseudonym = [55; 32];
    let witness = restore(&host.source, current.producer, peer, 1).unwrap();
    assert!(restore(&witness, peer, current.producer, 2).is_err());
    let old = host.review(&access).unwrap().0;
    current.producer.generation += 1;
    assert!(host.rotate(current.producer, None).is_err());
    assert!(matches!(host.review(&access), Err(Error::StaleGrant)));
    assert_eq!(host.restart(access.mapped), Err(Error::StaleGrant));
    let stale = Grant {
        generation: 2,
        ..peer
    };
    assert_eq!(
        host.rotate(current.producer, Some((&witness, stale))),
        Err(Error::StaleGrant)
    );
    host.rotate(current.producer, Some((&witness, peer)))
        .unwrap();
    assert!(host.confirm(old, &access).is_err());
    assert!(host.review(&access).is_err());
    let queued = host.review(&authorized(current)).unwrap().0;
    current.consumer.generation += 1;
    host.rotate(current.consumer, None).unwrap();
    let now = authorized(current);
    assert!(host.confirm(queued, &now).is_err());
    let ticket = host.review(&now).unwrap().0;
    host.confirm(ticket, &now).unwrap();
    assert_eq!(
        host.view(&now),
        Ok(&Payload::Tally {
            morning: 1,
            afternoon: 0
        })
    );
}
