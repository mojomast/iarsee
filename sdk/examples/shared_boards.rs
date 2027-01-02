//! Offline Kanban pair. Run with `cargo run --example shared_boards` in sdk.
//! Alice's replica tracks the host head. The numbered calls below are the
//! entire in-memory log; the host supplies sender identities and current grants.

use iarsee_sdk::shared::{
    Delivery, Effect, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp,
    Status, VERSION,
};

const SLOTS: usize = 32;
const TITLE_BYTES: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Todo,
    Doing,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Card {
    title: Box<str>,
    lane: Lane,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Board([Option<Card>; SLOTS]);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Edit {
    Add { slot: u8, title: Box<str> },
    Move { slot: u8, from: Lane, to: Lane },
}

impl SharedApp for Board {
    const PACKAGE: &'static str = "iarsee.boards/1";
    type Operation = Edit;

    fn validate_operation(edit: &Edit) -> Result<(), Error> {
        let slot = match edit {
            Edit::Add { slot, title } => {
                if title.len() > TITLE_BYTES
                    || title.trim().is_empty()
                    || title.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
                                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
                    })
                {
                    return Err(Error::InvalidOperation);
                }
                slot
            }
            Edit::Move { slot, from, to } if from != to => slot,
            _ => return Err(Error::InvalidOperation),
        };
        if usize::from(*slot) >= SLOTS {
            return Err(Error::InvalidOperation);
        }
        Ok(())
    }

    // Either writer can move any card. Never overwrite an occupied slot or
    // apply a drag if the card has since left the expected column.
    fn transition(&self, _: Participant, edit: &Edit) -> Result<Self, Error> {
        Self::validate_operation(edit)?;
        let mut next = self.clone();
        match edit {
            Edit::Add { slot, title } => {
                let place = &mut next.0[usize::from(*slot)];
                if place.is_some() {
                    return Err(Error::InvalidOperation);
                }
                *place = Some(Card {
                    title: title.clone(),
                    lane: Lane::Todo,
                });
            }
            Edit::Move { slot, from, to } => {
                let card = next.0[usize::from(*slot)]
                    .as_mut()
                    .filter(|card| card.lane == *from)
                    .ok_or(Error::InvalidOperation)?;
                card.lane = *to;
            }
        }
        Ok(next)
    }
}

fn writer(id: u8) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [2; 32],
                package: Board::PACKAGE,
            },
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    }
}

// Serialized with grant changes. Only accepted edits get a revision.
fn commit(
    head: &mut Replica<Board>,
    sender: Participant,
    current: Grant,
    edit: &Effect<Edit>,
) -> Result<u64, Error> {
    edit.authorize(head.participant().scope, sender, current)?;
    head.state()?.transition(sender, &edit.operation)?;
    let revision = head.revision().checked_add(1).ok_or(Error::Capacity)?;
    assert_eq!(
        head.receive(revision, edit, sender, current)?,
        Delivery::Applied
    );
    Ok(revision)
}

fn main() -> Result<(), Error> {
    use Lane::*;
    let alice = writer(3);
    let mut bob = writer(4);
    let (a, b) = (alice.participant, bob.participant);
    let mut host = Replica::<Board>::open(VERSION, alice, 0)?;
    let mut peer = Replica::<Board>::open(VERSION, bob, 0)?;

    let draft = host.propose(Edit::Add {
        slot: 0,
        title: "Draft release notes".into(),
    })?;
    let first = commit(&mut host, a, alice, &draft)?;
    peer.receive(first, &draft, a, alice)?;
    let start = peer.propose(Edit::Move {
        slot: 0,
        from: Todo,
        to: Doing,
    })?;
    let second = commit(&mut host, b, bob, &start)?;
    peer.receive(second, &start, b, bob)?;

    peer.disconnect();
    let review = host.propose(Edit::Add {
        slot: 1,
        title: "Review screenshots".into(),
    })?;
    let third = commit(&mut host, a, alice, &review)?;
    let finish = host.propose(Edit::Move {
        slot: 0,
        from: Doing,
        to: Done,
    })?;
    let fourth = commit(&mut host, a, alice, &finish)?;
    assert_eq!(peer.revision(), second);
    assert_eq!(
        peer.propose(finish.operation.clone()),
        Err(Error::Disconnected)
    );

    peer.reconnect(bob, host.revision())?;
    assert_eq!(
        peer.receive(fourth, &finish, a, alice)?,
        Delivery::Gap(Gap {
            first: third,
            through: fourth
        })
    );
    assert_eq!(
        peer.propose(finish.operation.clone()),
        Err(Error::CatchingUp)
    );
    for (revision, edit, expected) in [
        (third, &review, Delivery::Applied),
        (third, &review, Delivery::Duplicate),
        (fourth, &finish, Delivery::Applied),
    ] {
        assert_eq!(peer.receive(revision, edit, a, alice)?, expected);
    }
    assert_eq!(peer.status(), Status::Live);
    assert_eq!(peer.state()?, host.state()?);

    let pending = peer.propose(Edit::Move {
        slot: 1,
        from: Todo,
        to: Doing,
    })?;
    let queued = host.defer_snapshot(bob)?;
    peer.revoke();
    bob.generation += 1;
    bob.permission = Permission::Revoked;
    assert_eq!(peer.state(), Err(Error::Revoked));
    assert_eq!(
        commit(&mut host, b, bob, &pending),
        Err(Error::Unauthorized)
    );
    assert_eq!(host.revision(), fourth);

    // Bob's historical write no longer has a current writer grant. Restore
    // the accepted prefix from Alice under a fresh read-only grant.
    bob.generation += 1;
    bob.permission = Permission::Read;
    let mut reader = Replica::<Board>::open(VERSION, bob, host.revision())?;
    assert_eq!(
        reader.recover_checked(queued, a, alice, bob),
        Err(Error::StaleGrant)
    );
    reader = iarsee_sdk::host::restore(&host, alice, bob, fourth)?;
    assert_eq!(reader.propose(pending.operation), Err(Error::Unauthorized));
    assert_eq!(reader.state()?, host.state()?);
    println!(
        "Shared board at revision {} (Bob: read only)",
        reader.revision()
    );
    for lane in [Todo, Doing, Done] {
        println!("{lane:?}:");
        for card in reader
            .state()?
            .0
            .iter()
            .flatten()
            .filter(|c| c.lane == lane)
        {
            println!("  {}", card.title);
        }
    }
    let restored = iarsee_sdk::host::restore(&host, alice, alice, fourth)?;
    assert_eq!(restored.state()?, reader.state()?);
    v2::migrate(&restored, alice, fourth)
}

#[test]
fn paired_replay_and_revocation() {
    main().unwrap();
}

#[test]
fn bounds_checked_before_recording_gaps() {
    let alice = writer(3);
    let mut peer = Replica::<Board>::open(VERSION, writer(4), 0).unwrap();
    let sender = Replica::<Board>::open(VERSION, alice, 0).unwrap();
    let mut effect = sender
        .propose(Edit::Add {
            slot: 31,
            title: "é".repeat(TITLE_BYTES / 2).into(),
        })
        .unwrap();
    for title in [
        "",
        "  ",
        "a\nb",
        "a\u{202e}b",
        &"é".repeat(TITLE_BYTES / 2 + 1),
    ] {
        effect.operation = Edit::Add {
            slot: 0,
            title: title.into(),
        };
        assert_eq!(
            peer.receive(2, &effect, alice.participant, alice),
            Err(Error::InvalidOperation)
        );
    }
    assert_eq!(peer.status(), Status::Live);
    assert_eq!(peer.revision(), 0);
    for edit in [
        Edit::Add {
            slot: 32,
            title: "Overflow".into(),
        },
        Edit::Move {
            slot: 32,
            from: Lane::Todo,
            to: Lane::Doing,
        },
        Edit::Move {
            slot: 0,
            from: Lane::Todo,
            to: Lane::Doing,
        },
    ] {
        assert_eq!(peer.propose(edit), Err(Error::InvalidOperation));
    }
}

#[test]
fn conflicting_writes_do_not_consume_revisions() {
    use Lane::*;
    let alice = writer(3);
    let bob = writer(4);
    let mut host = Replica::<Board>::open(VERSION, alice, 0).unwrap();
    let mut peer = Replica::<Board>::open(VERSION, bob, 0).unwrap();
    let add = host
        .propose(Edit::Add {
            slot: 0,
            title: "Ship".into(),
        })
        .unwrap();
    commit(&mut host, alice.participant, alice, &add).unwrap();
    peer.receive(1, &add, alice.participant, alice).unwrap();
    assert_eq!(host.propose(add.operation), Err(Error::InvalidOperation));
    let early = peer
        .propose(Edit::Move {
            slot: 0,
            from: Todo,
            to: Done,
        })
        .unwrap();
    let start = host
        .propose(Edit::Move {
            slot: 0,
            from: Todo,
            to: Doing,
        })
        .unwrap();
    commit(&mut host, alice.participant, alice, &start).unwrap();
    assert_eq!(
        commit(&mut host, bob.participant, bob, &early),
        Err(Error::InvalidOperation)
    );
    assert_eq!(host.revision(), 2);
    assert_eq!(host.state().unwrap().0[0].as_ref().unwrap().lane, Doing);
}

mod v2 {
    //! Separate move-counter schema. Import only through validated operations
    //! in a new instance, preserving slot IDs. Never reinterpret a v1 snapshot.

    use iarsee_sdk::shared::{
        Delivery, Effect, Error, Grant, Participant, Permission, Replica, Scope, SharedApp, VERSION,
    };
    #[cfg(test)]
    use iarsee_sdk::shared::{Gap, Status};

    const SLOTS: usize = 32;
    const TITLE_BYTES: usize = 80;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Lane {
        Todo,
        Doing,
        Done,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Card {
        title: Box<str>,
        lane: Lane,
        moves: u64,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct Board([Option<Card>; SLOTS]);

    const LANES: [Lane; 3] = [Lane::Todo, Lane::Doing, Lane::Done];

    impl Board {
        // The slot is the stable ID, even for cards with identical titles.
        fn column(&self, lane: Lane) -> impl Iterator<Item = (usize, &Card)> {
            self.0.iter().enumerate().filter_map(move |(id, slot)| {
                slot.as_ref()
                    .filter(|card| card.lane == lane)
                    .map(|card| (id, card))
            })
        }

        fn counts(&self) -> [usize; 3] {
            LANES.map(|lane| self.column(lane).count())
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Edit {
        Add {
            slot: u8,
            title: Box<str>,
        },
        Move {
            slot: u8,
            from: Lane,
            to: Lane,
            expected_moves: u64,
        },
    }

    impl SharedApp for Board {
        // Version 2 moves carry the card's expected move count.
        const PACKAGE: &'static str = "iarsee.boards/2";
        type Operation = Edit;

        fn validate_operation(edit: &Edit) -> Result<(), Error> {
            let slot = match edit {
                Edit::Add { slot, title } => {
                    if title.len() > TITLE_BYTES
                        || title.trim().is_empty()
                        || title.chars().any(|c| {
                            c.is_control()
                                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
                                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
                        })
                    {
                        return Err(Error::InvalidOperation);
                    }
                    slot
                }
                Edit::Move { slot, from, to, .. } if from != to => slot,
                _ => return Err(Error::InvalidOperation),
            };
            if usize::from(*slot) >= SLOTS {
                return Err(Error::InvalidOperation);
            }
            Ok(())
        }

        // Either writer can move any card. Never overwrite an occupied slot or
        // apply an old drag even if the card has returned to its starting column.
        fn transition(&self, _: Participant, edit: &Edit) -> Result<Self, Error> {
            Self::validate_operation(edit)?;
            let mut next = self.clone();
            match edit {
                Edit::Add { slot, title } => {
                    let place = &mut next.0[usize::from(*slot)];
                    if place.is_some() {
                        return Err(Error::InvalidOperation);
                    }
                    *place = Some(Card {
                        title: title.clone(),
                        lane: Lane::Todo,
                        moves: 0,
                    });
                }
                Edit::Move {
                    slot,
                    from,
                    to,
                    expected_moves,
                } => {
                    let card = next.0[usize::from(*slot)]
                        .as_mut()
                        .filter(|card| card.lane == *from && card.moves == *expected_moves)
                        .ok_or(Error::InvalidOperation)?;
                    card.moves = card.moves.checked_add(1).ok_or(Error::Capacity)?;
                    card.lane = *to;
                }
            }
            Ok(next)
        }
    }

    fn writer(id: u8) -> Grant {
        Grant {
            participant: Participant {
                scope: Scope {
                    room: [1; 32],
                    instance: [2; 32],
                    package: Board::PACKAGE,
                },
                pseudonym: [id; 32],
            },
            generation: 1,
            permission: Permission::Write,
        }
    }

    // Serialized with grant changes. Only accepted edits get a revision.
    fn commit(
        head: &mut Replica<Board>,
        sender: Participant,
        current: Grant,
        edit: &Effect<Edit>,
    ) -> Result<u64, Error> {
        edit.authorize(head.participant().scope, sender, current)?;
        head.state()?.transition(sender, &edit.operation)?;
        let revision = head.revision().checked_add(1).ok_or(Error::Capacity)?;
        assert_eq!(
            head.receive(revision, edit, sender, current)?,
            Delivery::Applied
        );
        Ok(revision)
    }

    // Trusted one-time schema upgrade in the local fixture. The host issues
    // a separate writer grant; historical move counts are unavailable in v1.
    pub(super) fn migrate(
        old: &Replica<super::Board>,
        current: Grant,
        head: u64,
    ) -> Result<(), Error> {
        let snapshot = iarsee_sdk::host::restore(old, current, current, head)?;
        let mut owner = writer(7);
        owner.participant.scope.instance = [8; 32];
        let mut next = Replica::<Board>::open(VERSION, owner, 0)?;
        for (index, card) in snapshot.state()?.0.iter().enumerate() {
            let Some(card) = card else { continue };
            let slot = index as u8;
            let add = next.propose(Edit::Add {
                slot,
                title: card.title.clone(),
            })?;
            commit(&mut next, owner.participant, owner, &add)?;
            let to = match card.lane {
                super::Lane::Todo => continue,
                super::Lane::Doing => Lane::Doing,
                super::Lane::Done => Lane::Done,
            };
            let movement = next.propose(Edit::Move {
                slot,
                from: Lane::Todo,
                to,
                expected_moves: 0,
            })?;
            commit(&mut next, owner.participant, owner, &movement)?;
        }
        let restarted = iarsee_sdk::host::restore(&next, owner, owner, next.revision())?;
        assert_eq!(restarted.state()?, next.state()?);
        let board = restarted.state()?;
        assert_eq!(board.counts(), [1, 0, 1]);
        assert_eq!(board.column(Lane::Done).next().unwrap().0, 0);
        assert_eq!(board.column(Lane::Todo).next().unwrap().0, 1);
        println!(
            "Boards v2 after migration and restart: {:?} (Todo, Doing, Done)",
            board.counts()
        );
        Ok(())
    }

    #[test]
    fn disconnected_writer_and_late_reader_converge_across_retries_and_regrant() -> Result<(), Error>
    {
        use Lane::*;
        let alice = writer(3);
        let mut bob = writer(4);
        let (a, b) = (alice.participant, bob.participant);
        let mut host = Replica::<Board>::open(VERSION, alice, 0)?;
        let mut peer = Replica::<Board>::open(VERSION, bob, 0)?;

        let draft = host.propose(Edit::Add {
            slot: 0,
            title: "Draft release notes".into(),
        })?;
        let first = commit(&mut host, a, alice, &draft)?;
        peer.receive(first, &draft, a, alice)?;
        let start = peer.propose(Edit::Move {
            slot: 0,
            from: Todo,
            to: Doing,
            expected_moves: 0,
        })?;
        let second = commit(&mut host, b, bob, &start)?;
        peer.receive(second, &start, b, bob)?;

        peer.disconnect();
        let review = host.propose(Edit::Add {
            slot: 1,
            title: "Review screenshots".into(),
        })?;
        let third = commit(&mut host, a, alice, &review)?;
        let finish = host.propose(Edit::Move {
            slot: 0,
            from: Doing,
            to: Done,
            expected_moves: 1,
        })?;
        let fourth = commit(&mut host, a, alice, &finish)?;
        assert_eq!(peer.revision(), second);
        assert_eq!(
            peer.propose(finish.operation.clone()),
            Err(Error::Disconnected)
        );

        peer.reconnect(bob, host.revision())?;
        assert_eq!(
            peer.receive(fourth, &finish, a, alice)?,
            Delivery::Gap(Gap {
                first: third,
                through: fourth
            })
        );
        assert_eq!(
            peer.propose(finish.operation.clone()),
            Err(Error::CatchingUp)
        );
        // Charlie joins at the current head with an empty prefix. Replay Bob's
        // authenticated entry while his original writer grant is still active.
        let charlie = Grant {
            permission: Permission::Read,
            ..writer(5)
        };
        let mut late = Replica::<Board>::open(VERSION, charlie, host.revision())?;
        assert_eq!(late.receive(first, &draft, a, alice)?, Delivery::Applied);
        assert_eq!(late.receive(second, &start, b, bob)?, Delivery::Applied);
        assert_eq!(late.state()?, peer.state()?);
        assert_eq!(late.state()?.counts(), [0, 1, 0]);
        for (revision, edit, expected) in [
            (third, &review, Delivery::Applied),
            (third, &review, Delivery::Duplicate),
            (fourth, &finish, Delivery::Applied),
        ] {
            for replica in [&mut peer, &mut late] {
                assert_eq!(replica.receive(revision, edit, a, alice)?, expected);
            }
        }
        let committed = host.state()?.clone();
        for replica in [&mut host, &mut peer, &mut late] {
            // Both a repeated completion and a delayed earlier move are duplicates.
            assert_eq!(
                replica.receive(fourth, &finish, a, alice)?,
                Delivery::Duplicate
            );
            assert_eq!(
                replica.receive(second, &start, b, bob)?,
                Delivery::Duplicate
            );
            assert_eq!(replica.status(), Status::Live);
            assert_eq!(replica.revision(), fourth);
            let board = replica.state()?;
            assert_eq!(board, &committed);
            assert_eq!(board.counts(), [1, 0, 1]);
            let locations: Vec<_> = LANES
                .into_iter()
                .filter(|&lane| board.column(lane).any(|(id, _)| id == 0))
                .collect();
            assert_eq!(locations, [Done]);
        }

        let pending = peer.propose(Edit::Move {
            slot: 1,
            from: Todo,
            to: Doing,
            expected_moves: 0,
        })?;
        assert_eq!(
            late.propose(pending.operation.clone()),
            Err(Error::Unauthorized)
        );
        let queued = host.defer_snapshot(bob)?;
        peer.revoke();
        bob.generation += 1;
        bob.permission = Permission::Revoked;
        assert_eq!(peer.state(), Err(Error::Revoked));
        assert_eq!(
            commit(&mut host, b, bob, &pending),
            Err(Error::Unauthorized)
        );
        assert_eq!(host.revision(), fourth);

        // Bob's historical write no longer has a current writer grant. Restore
        // the accepted prefix from Alice under a fresh read-only grant.
        bob.generation += 1;
        bob.permission = Permission::Read;
        let mut reader = Replica::<Board>::open(VERSION, bob, host.revision())?;
        assert_eq!(
            reader.recover_checked(queued, a, alice, bob),
            Err(Error::StaleGrant)
        );
        reader.recover_checked(host.defer_snapshot(bob)?, a, alice, bob)?;
        assert_eq!(reader.propose(pending.operation), Err(Error::Unauthorized));
        assert_eq!(reader.state()?, host.state()?);
        assert_eq!(reader.state()?, late.state()?);
        let board = reader.state()?;
        println!(
            "Three participants at revision {}: {} cards (Bob and Charlie: read only)",
            reader.revision(),
            board.counts().iter().sum::<usize>()
        );
        for (lane, count) in LANES.into_iter().zip(board.counts()) {
            println!("{lane:?} ({count}):");
            for (id, card) in board.column(lane) {
                println!("  #{id} {}", card.title);
            }
        }
        Ok(())
    }

    #[test]
    fn bounds_checked_before_recording_gaps() {
        let alice = writer(3);
        let mut peer = Replica::<Board>::open(VERSION, writer(4), 0).unwrap();
        let sender = Replica::<Board>::open(VERSION, alice, 0).unwrap();
        let mut effect = sender
            .propose(Edit::Add {
                slot: 31,
                title: "é".repeat(TITLE_BYTES / 2).into(),
            })
            .unwrap();
        for title in [
            "",
            "  ",
            "a\nb",
            "a\u{202e}b",
            &"é".repeat(TITLE_BYTES / 2 + 1),
        ] {
            effect.operation = Edit::Add {
                slot: 0,
                title: title.into(),
            };
            assert_eq!(
                peer.receive(2, &effect, alice.participant, alice),
                Err(Error::InvalidOperation)
            );
        }
        assert_eq!(peer.status(), Status::Live);
        assert_eq!(peer.revision(), 0);
        for edit in [
            Edit::Add {
                slot: 32,
                title: "Overflow".into(),
            },
            Edit::Move {
                slot: 32,
                from: Lane::Todo,
                to: Lane::Doing,
                expected_moves: 0,
            },
            Edit::Move {
                slot: 0,
                from: Lane::Todo,
                to: Lane::Doing,
                expected_moves: 0,
            },
        ] {
            assert_eq!(peer.propose(edit), Err(Error::InvalidOperation));
        }
    }

    #[test]
    fn conflicting_writes_do_not_consume_revisions() {
        use Lane::*;
        let alice = writer(3);
        let bob = writer(4);
        let mut host = Replica::<Board>::open(VERSION, alice, 0).unwrap();
        let mut peer = Replica::<Board>::open(VERSION, bob, 0).unwrap();
        let add = host
            .propose(Edit::Add {
                slot: 0,
                title: "Ship".into(),
            })
            .unwrap();
        commit(&mut host, alice.participant, alice, &add).unwrap();
        peer.receive(1, &add, alice.participant, alice).unwrap();
        assert_eq!(host.propose(add.operation), Err(Error::InvalidOperation));
        let early = peer
            .propose(Edit::Move {
                slot: 0,
                from: Todo,
                to: Done,
                expected_moves: 0,
            })
            .unwrap();
        let start = host
            .propose(Edit::Move {
                slot: 0,
                from: Todo,
                to: Doing,
                expected_moves: 0,
            })
            .unwrap();
        commit(&mut host, alice.participant, alice, &start).unwrap();
        assert_eq!(
            commit(&mut host, bob.participant, bob, &early),
            Err(Error::InvalidOperation)
        );
        assert_eq!(host.revision(), 2);
        assert_eq!(host.state().unwrap().0[0].as_ref().unwrap().lane, Doing);

        // Returning to Todo must not make Bob's original drag valid again.
        let back = host
            .propose(Edit::Move {
                slot: 0,
                from: Doing,
                to: Todo,
                expected_moves: 1,
            })
            .unwrap();
        commit(&mut host, alice.participant, alice, &back).unwrap();
        let before = host.state().unwrap().clone();
        assert_eq!(
            commit(&mut host, bob.participant, bob, &early),
            Err(Error::InvalidOperation)
        );
        assert_eq!(host.revision(), 3);
        assert_eq!(host.state().unwrap(), &before);
    }

    #[test]
    fn previous_schema_grant_cannot_open_the_new_board() {
        let legacy = super::writer(6);
        assert!(Replica::<super::Board>::open(VERSION, legacy, 0).is_ok());
        assert!(matches!(
            Replica::<Board>::open(VERSION, legacy, 0),
            Err(Error::WrongScope)
        ));
    }

    #[test]
    fn stale_checkpoint_cannot_roll_back_a_migrated_reader() -> Result<(), Error> {
        let alice = writer(3);
        let reader = Grant {
            permission: Permission::Read,
            ..writer(5)
        };
        let mut host = Replica::<Board>::open(VERSION, alice, 0)?;
        let add = host.propose(Edit::Add {
            slot: 31,
            title: "Ship".into(),
        })?;
        commit(&mut host, alice.participant, alice, &add)?;
        let stale = host.defer_snapshot(reader)?;
        let finish = host.propose(Edit::Move {
            slot: 31,
            from: Lane::Todo,
            to: Lane::Done,
            expected_moves: 0,
        })?;
        commit(&mut host, alice.participant, alice, &finish)?;
        let mut migrated = Replica::<Board>::open(VERSION, reader, host.revision())?;
        migrated.recover_checked(
            host.defer_snapshot(reader)?,
            alice.participant,
            alice,
            reader,
        )?;
        assert_eq!(
            migrated.recover_checked(stale, alice.participant, alice, reader),
            Err(Error::InvalidRevision)
        );
        assert_eq!(migrated.revision(), host.revision());
        assert_eq!(migrated.state()?, host.state()?);
        assert_eq!(migrated.state()?.counts(), [0, 0, 1]);
        Ok(())
    }

    #[test]
    fn full_board_counts_distinct_ids_with_identical_titles() -> Result<(), Error> {
        let author = writer(3).participant;
        let mut board = Board::default();
        for slot in 0..SLOTS as u8 {
            board = board.transition(
                author,
                &Edit::Add {
                    slot,
                    title: "x".repeat(TITLE_BYTES).into(),
                },
            )?;
            if slot % 3 != 0 {
                board = board.transition(
                    author,
                    &Edit::Move {
                        slot,
                        from: Lane::Todo,
                        to: LANES[usize::from(slot % 3)],
                        expected_moves: 0,
                    },
                )?;
            }
        }
        assert_eq!(board.counts(), [11, 11, 10]);
        let mut ids: Vec<_> = LANES
            .into_iter()
            .flat_map(|lane| board.column(lane).map(|(id, _)| id))
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..SLOTS).collect::<Vec<_>>());
        Ok(())
    }
}
