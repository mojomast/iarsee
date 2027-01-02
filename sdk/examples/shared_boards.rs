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
    reader.recover_checked(host.defer_snapshot(bob)?, a, alice, bob)?;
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
    Ok(())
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
