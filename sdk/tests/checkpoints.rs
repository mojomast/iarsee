use iarsee_sdk::shared::{
    Delivery, Effect, Error, Grant, Participant, Permission, Replica, Scope, SharedApp, Status,
    VERSION,
    checklist::{Checklist, Item},
    pixel_board::{Pixel, PixelBoard},
    sequencer::{Sequencer, SetCell},
};

fn grant<A: SharedApp>(id: u8, permission: Permission) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [2; 32],
                package: A::PACKAGE,
            },
            pseudonym: [id; 32],
        },
        generation: 7,
        permission,
    }
}

fn published() -> (Grant, Replica<PixelBoard>) {
    let alice = grant::<PixelBoard>(3, Permission::Write);
    let mut board = Replica::<PixelBoard>::open(VERSION, alice, 0).unwrap();
    let effect = board
        .propose(Pixel {
            x: 1,
            y: 2,
            color: 3,
        })
        .unwrap();
    board.receive(1, &effect, alice.participant, alice).unwrap();
    (alice, board)
}

#[test]
fn delayed_checkpoint_checks_producer_identity_permission_and_generation() {
    let (alice, source) = published();
    let snapshot = source.snapshot().unwrap();
    assert_eq!(snapshot.producer(), alice.participant);
    assert_eq!(snapshot.generation(), 7);
    assert_eq!(snapshot.revision(), 1);
    let bob = grant::<PixelBoard>(4, Permission::Read);
    let charlie = grant::<PixelBoard>(5, Permission::Write);
    let mut reader = Replica::<PixelBoard>::open(VERSION, bob, 1).unwrap();
    for (authenticated, current, error) in [
        (charlie.participant, alice, Error::Unauthorized),
        (alice.participant, charlie, Error::Unauthorized),
        (charlie.participant, charlie, Error::Unauthorized),
        (
            alice.participant,
            Grant {
                permission: Permission::Revoked,
                ..alice
            },
            Error::Unauthorized,
        ),
        (
            alice.participant,
            Grant {
                permission: Permission::Read,
                ..alice
            },
            Error::Unauthorized,
        ),
        (
            alice.participant,
            Grant {
                generation: 9,
                ..alice
            },
            Error::StaleGrant,
        ),
    ] {
        let transfer = source.defer_snapshot(bob).unwrap();
        assert_eq!(
            reader.recover_checked(transfer, authenticated, current, bob),
            Err(error)
        );
        assert_eq!(reader.revision(), 0);
        assert_eq!(reader.state().unwrap().pixel(1, 2), Some(0));
    }
    let transfer = source.defer_snapshot(bob).unwrap();
    reader
        .recover_checked(transfer, alice.participant, alice, bob)
        .unwrap();
    assert_eq!(reader.state(), source.state());
    assert!(matches!(reader.snapshot(), Err(Error::Unauthorized)));
    assert_eq!(reader.recover(&snapshot), Err(Error::InvalidRevision));
}

#[test]
fn revocation_invalidates_pending_snapshots_and_changed_recipient_closes() {
    let (alice, mut source) = published();
    let snapshot = source.snapshot().unwrap();
    let bob = grant::<PixelBoard>(4, Permission::Read);
    let mut reader = Replica::<PixelBoard>::open(VERSION, bob, 1).unwrap();
    let changed = Grant {
        generation: 8,
        ..bob
    };
    let pending = source.defer_snapshot(bob).unwrap();
    assert_eq!(
        reader.recover_checked(pending, alice.participant, alice, changed),
        Err(Error::StaleGrant)
    );
    assert_eq!(reader.status(), Status::Revoked);
    assert_eq!(reader.recover(&snapshot), Err(Error::Revoked));

    let renewed = Grant {
        generation: 9,
        ..alice
    };
    let mut reopened = Replica::<PixelBoard>::open(VERSION, renewed, 1).unwrap();
    assert_eq!(reopened.recover(&snapshot), Err(Error::StaleGrant));
    let mut peer = Replica::<PixelBoard>::open(VERSION, changed, 1).unwrap();
    let pending = source.defer_snapshot(changed).unwrap();
    source.revoke();
    assert_eq!(peer.recover(&snapshot), Err(Error::Revoked));
    assert_eq!(
        peer.recover_checked(pending, alice.participant, alice, changed),
        Err(Error::Revoked)
    );
    assert_eq!(peer.revision(), 0);
}

#[test]
fn reopened_recipient_requires_a_transfer_scheduled_after_regrant() {
    let (alice, source) = published();
    let bob = grant::<PixelBoard>(4, Permission::Read);
    let mut original = Replica::<PixelBoard>::open(VERSION, bob, 1).unwrap();
    let old = source.defer_snapshot(bob).unwrap();
    assert_eq!(old.producer(), alice.participant);
    assert_eq!(old.recipient(), bob.participant);
    original.revoke();

    let renewed = Grant {
        generation: 9,
        ..bob
    };
    let mut reopened = Replica::<PixelBoard>::open(VERSION, renewed, 1).unwrap();
    let before = reopened.status();
    assert_eq!(
        reopened.recover_checked(old, alice.participant, alice, renewed),
        Err(Error::StaleGrant)
    );
    assert_eq!(reopened.status(), before);
    assert_eq!(reopened.revision(), 0);
    assert_eq!(reopened.state().unwrap().pixel(1, 2), Some(0));

    let fresh = source.defer_snapshot(renewed).unwrap();
    reopened
        .recover_checked(fresh, alice.participant, alice, renewed)
        .unwrap();
    assert_eq!(reopened.status(), Status::Live);
    assert_eq!(reopened.state(), source.state());
}

#[test]
fn transfers_require_active_grants_and_cannot_be_redirected() {
    let (alice, source) = published();
    let bob = grant::<PixelBoard>(4, Permission::Read);
    for invalid in [
        Grant {
            generation: 0,
            ..bob
        },
        Grant {
            permission: Permission::Revoked,
            ..bob
        },
    ] {
        assert!(matches!(
            source.defer_snapshot(invalid),
            Err(Error::Unauthorized)
        ));
    }
    let charlie = grant::<PixelBoard>(5, Permission::Read);
    let mut reader = Replica::<PixelBoard>::open(VERSION, charlie, 1).unwrap();
    let misdirected = source.defer_snapshot(bob).unwrap();
    assert_eq!(
        reader.recover_checked(misdirected, alice.participant, alice, charlie),
        Err(Error::Unauthorized)
    );
    let different_permission = Grant {
        permission: Permission::Write,
        ..charlie
    };
    let pending = source.defer_snapshot(different_permission).unwrap();
    assert_eq!(
        reader.recover_checked(pending, alice.participant, alice, charlie),
        Err(Error::StaleGrant)
    );
    assert_eq!(reader.revision(), 0);
    assert_eq!(reader.state().unwrap().pixel(1, 2), Some(0));
}

#[test]
fn only_an_authenticated_self_delivery_can_signal_a_changed_local_grant() {
    let (alice, mut source) = published();
    let bob = grant::<PixelBoard>(4, Permission::Write);
    let pending = source
        .propose(Pixel {
            x: 0,
            y: 1,
            color: 2,
        })
        .unwrap();
    let revoked = Grant {
        permission: Permission::Revoked,
        generation: 8,
        ..alice
    };
    assert_eq!(
        source.receive(2, &pending, bob.participant, revoked),
        Err(Error::Unauthorized)
    );
    assert_eq!(source.status(), Status::Live);
    assert_eq!(
        source.receive(2, &pending, alice.participant, revoked),
        Err(Error::StaleGrant)
    );
    assert_eq!(source.status(), Status::Revoked);
    assert_eq!(source.state(), Err(Error::Revoked));
}

#[test]
fn reused_pseudonyms_cannot_cross_room_instance_or_package() {
    let (alice, source) = published();
    let snapshot = source.snapshot().unwrap();
    let scope = alice.participant.scope;
    for other in [
        Scope {
            room: [9; 32],
            ..scope
        },
        Scope {
            instance: [8; 32],
            ..scope
        },
    ] {
        let mut foreign = alice;
        foreign.participant.scope = other;
        let mut replica = Replica::<PixelBoard>::open(VERSION, foreign, 1).unwrap();
        assert_eq!(replica.recover(&snapshot), Err(Error::WrongScope));
        assert!(matches!(
            source.defer_snapshot(foreign),
            Err(Error::WrongScope)
        ));
        let transfer = source.defer_snapshot(alice).unwrap();
        assert_eq!(
            replica.recover_checked(transfer, alice.participant, alice, foreign),
            Err(Error::WrongScope)
        );
        assert_eq!(replica.revision(), 0);
    }
    let wrong = grant::<Checklist>(3, Permission::Write);
    assert!(matches!(
        Replica::<PixelBoard>::open(VERSION, wrong, 0),
        Err(Error::WrongScope)
    ));
    let mut peer = Replica::<PixelBoard>::open(VERSION, alice, 1).unwrap();
    let transfer = source.defer_snapshot(alice).unwrap();
    assert_eq!(
        peer.recover_checked(transfer, wrong.participant, wrong, alice),
        Err(Error::WrongScope)
    );
}

fn reject_invalid<A: SharedApp>(operation: A::Operation) {
    let sender = grant::<A>(3, Permission::Write);
    let mut replica = Replica::<A>::open(VERSION, sender, 0).unwrap();
    let effect = Effect {
        version: VERSION,
        author: sender.participant,
        generation: sender.generation,
        operation,
    };
    for revision in [u64::MAX, 1] {
        assert_eq!(
            replica.receive(revision, &effect, sender.participant, sender),
            Err(Error::InvalidOperation)
        );
    }
    assert!(matches!(
        replica.propose(effect.operation),
        Err(Error::InvalidOperation)
    ));
    assert_eq!(replica.revision(), 0);
    assert_eq!(replica.status(), Status::Live);
}

#[test]
fn malformed_or_out_of_bounds_data_cannot_trigger_catch_up() {
    reject_invalid::<PixelBoard>(Pixel {
        x: 16,
        y: 0,
        color: 1,
    });
    reject_invalid::<Checklist>(Item {
        slot: 31,
        label: "abc\u{2068}".into(),
        done: false,
    });
    reject_invalid::<Sequencer>(SetCell {
        row: 8,
        step: 0,
        active: true,
    });
    reject_invalid::<Sequencer>(SetCell {
        row: 0,
        step: 16,
        active: false,
    });
}

#[test]
fn silent_grid_converges_after_snapshot_and_replay() {
    let alice = grant::<Sequencer>(3, Permission::Write);
    let bob = grant::<Sequencer>(4, Permission::Write);
    let mut a = Replica::<Sequencer>::open(VERSION, alice, 0).unwrap();
    let mut b = Replica::<Sequencer>::open(VERSION, bob, 0).unwrap();
    let cell = SetCell {
        row: 7,
        step: 15,
        active: true,
    };
    let on = a.propose(cell).unwrap();
    b.disconnect();
    a.receive(1, &on, alice.participant, alice).unwrap();
    let transfer = a.defer_snapshot(bob).unwrap();
    b.reconnect(bob, 1).unwrap();
    b.recover_checked(transfer, alice.participant, alice, bob)
        .unwrap();
    assert_eq!(b.state().unwrap().cell(7, 15), Some(true));
    let off = b
        .propose(SetCell {
            active: false,
            ..cell
        })
        .unwrap();
    for peer in [&mut a, &mut b] {
        peer.receive(2, &off, bob.participant, bob).unwrap();
        assert_eq!(
            peer.receive(1, &on, alice.participant, alice),
            Ok(Delivery::Duplicate)
        );
        assert_eq!(peer.state().unwrap().cell(7, 15), Some(false));
        assert_eq!(peer.state().unwrap().cell(7, 16), None);
    }
    assert_eq!(a.state(), b.state());
}
