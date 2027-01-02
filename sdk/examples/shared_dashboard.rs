//! From sdk: cargo run --offline --locked -j1 --example shared_dashboard

use std::collections::BTreeMap;

use iarsee_sdk::shared::{
    Delivery, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp, Status,
    VERSION,
};

const MAX_ROWS: usize = 32;
const NOTE_BYTES: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Row {
    count: u8,
    note: Box<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Dashboard {
    rows: BTreeMap<Participant, Row>,
}

// Only the authenticated author selects the row. Each edit changes one field.
#[derive(Debug, PartialEq, Eq)]
enum Edit {
    Increment,
    SetNote(Box<str>),
}

impl SharedApp for Dashboard {
    const PACKAGE: &'static str = "example.dashboard/1";
    type Operation = Edit;

    fn validate_operation(edit: &Edit) -> Result<(), Error> {
        let Edit::SetNote(note) = edit else {
            return Ok(());
        };
        if note.len() > NOTE_BYTES
            || note.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
            })
        {
            return Err(Error::InvalidOperation);
        }
        Ok(())
    }

    fn transition(&self, author: Participant, edit: &Edit) -> Result<Self, Error> {
        Self::validate_operation(edit)?;
        if self.rows.len() >= MAX_ROWS && !self.rows.contains_key(&author) {
            return Err(Error::Capacity);
        }
        let mut next = self.clone();
        let row = next.rows.entry(author).or_default();
        match edit {
            Edit::Increment => row.count = row.count.checked_add(1).ok_or(Error::Capacity)?,
            Edit::SetNote(note) => row.note = note.clone(),
        }
        Ok(next)
    }
}

const SCOPE: Scope = Scope {
    room: [1; 32],
    instance: [2; 32],
    package: Dashboard::PACKAGE,
};

fn grant(id: u8, permission: Permission) -> Grant {
    Grant {
        participant: Participant {
            scope: SCOPE,
            pseudonym: [id; 32],
        },
        generation: 1,
        permission,
    }
}

fn main() -> Result<(), Error> {
    // The simulation supplies authenticated identities and fixed grants separately
    // from the proposals. In a real host, refresh grants on every delivery.
    let alice = grant(3, Permission::Write);
    let bob = grant(4, Permission::Write);
    let reader = grant(5, Permission::Read);
    let mut a = Replica::<Dashboard>::open(VERSION, alice, 0)?;
    let mut b = Replica::<Dashboard>::open(VERSION, bob, 0)?;
    let mut viewer = Replica::<Dashboard>::open(VERSION, reader, 0)?;
    assert_eq!(viewer.propose(Edit::Increment), Err(Error::Unauthorized));

    // Propose against the same prefix. The array fixes the host's commit order.
    let log = [
        (alice, a.propose(Edit::Increment)?),
        (bob, b.propose(Edit::SetNote("Testing".into()))?),
        (alice, a.propose(Edit::SetNote("Ready".into()))?),
        (bob, b.propose(Edit::Increment)?),
        (alice, a.propose(Edit::Increment)?),
    ];
    let first = &log[0].1;
    assert_eq!(
        first.authorize(SCOPE, bob.participant, bob),
        Err(Error::Unauthorized)
    );
    let other = Scope {
        instance: [6; 32],
        ..SCOPE
    };
    assert_eq!(
        first.authorize(other, alice.participant, alice),
        Err(Error::WrongScope)
    );

    let mut committed = Dashboard::default();
    for (i, (writer, effect)) in log.iter().enumerate() {
        effect.authorize(SCOPE, writer.participant, *writer)?;
        committed = committed.transition(writer.participant, &effect.operation)?;
        let revision = i as u64 + 1;
        for peer in [&mut a, &mut b] {
            assert_eq!(
                peer.receive(revision, effect, writer.participant, *writer)?,
                Delivery::Applied
            );
        }
        if revision == 1 {
            viewer.receive(revision, effect, writer.participant, *writer)?;
            viewer.disconnect();
        }
    }

    let head = log.len() as u64;
    viewer.reconnect(reader, head)?;
    let (writer, last) = log.last().unwrap();
    let Delivery::Gap(gap) = viewer.receive(head, last, writer.participant, *writer)? else {
        panic!("expected a replay request after the viewer missed revisions");
    };
    assert_eq!(
        gap,
        Gap {
            first: 2,
            through: head
        }
    );
    assert_eq!(viewer.revision(), 1);
    assert_eq!(viewer.status(), Status::CatchingUp(gap));
    // Replay the entire missing range, including the discarded last entry.
    for revision in gap.first..=gap.through {
        let (writer, effect) = &log[revision as usize - 1];
        assert_eq!(
            viewer.receive(revision, effect, writer.participant, *writer)?,
            Delivery::Applied
        );
    }
    assert_eq!(
        viewer.receive(head, last, writer.participant, *writer)?,
        Delivery::Duplicate
    );
    for peer in [&a, &b, &viewer] {
        assert_eq!(peer.status(), Status::Live);
        assert_eq!(peer.revision(), head);
        assert_eq!(peer.state()?, &committed);
    }
    println!("Three replicas agree after replay of revisions 2 through {head}:");
    for (name, writer, count, note) in [("Alice", alice, 2, "Ready"), ("Bob", bob, 1, "Testing")] {
        let row = &viewer.state()?.rows[&writer.participant];
        assert_eq!((row.count, row.note.as_ref()), (count, note));
        println!("{name}: {} — {}", row.count, row.note);
    }
    Ok(())
}

#[test]
fn replay_and_authorization() {
    main().unwrap();
}

#[test]
fn note_bounds_before_gap() -> Result<(), Error> {
    let writer = grant(3, Permission::Write);
    let mut peer = Replica::<Dashboard>::open(VERSION, writer, 0)?;
    let mut effect = peer.propose(Edit::SetNote("é".repeat(NOTE_BYTES / 2).into()))?;
    for invalid in [
        "é".repeat(NOTE_BYTES / 2 + 1),
        "\n".into(),
        "\u{202e}".into(),
    ] {
        effect.operation = Edit::SetNote(invalid.into());
        assert_eq!(
            peer.receive(2, &effect, writer.participant, writer),
            Err(Error::InvalidOperation)
        );
        assert_eq!(peer.status(), Status::Live);
        assert_eq!(peer.revision(), 0);
    }
    Ok(())
}

#[test]
fn full_dashboard_still_allows_independent_edits() -> Result<(), Error> {
    let actor = |id| grant(id, Permission::Write).participant;
    let mut state = Dashboard::default();
    for id in 0..MAX_ROWS as u8 {
        state = state.transition(actor(id), &Edit::Increment)?;
    }
    assert_eq!(
        state.transition(actor(MAX_ROWS as u8), &Edit::Increment),
        Err(Error::Capacity)
    );
    for _ in 1..u8::MAX {
        state = state.transition(actor(0), &Edit::Increment)?;
    }
    assert_eq!(
        state.transition(actor(0), &Edit::Increment),
        Err(Error::Capacity)
    );
    state = state.transition(actor(0), &Edit::SetNote("Done".into()))?;
    assert_eq!(state.rows[&actor(0)].note.as_ref(), "Done");
    state = state.transition(actor(0), &Edit::SetNote("".into()))?;
    assert!(state.rows[&actor(0)].note.is_empty());
    state = state.transition(actor(1), &Edit::Increment)?;
    assert_eq!(state.rows[&actor(0)].count, u8::MAX);
    assert_eq!(state.rows[&actor(1)].count, 2);
    Ok(())
}

// C25.07 companion to the C24.18 aggregate task-count fixture. Each writer
// reports one local batch of completions. Only increments enter the shared log.
#[test]
fn public_completion_counts_survive_replay_without_private_tasks() -> Result<(), Error> {
    fn run(private_completions: usize) -> Result<Dashboard, Error> {
        let alice = grant(3, Permission::Write);
        let bob = grant(4, Permission::Write);
        let reader = grant(5, Permission::Read);
        let mut a = Replica::<Dashboard>::open(VERSION, alice, 0)?;
        let mut b = Replica::<Dashboard>::open(VERSION, bob, 0)?;
        let mut viewer = Replica::<Dashboard>::open(VERSION, reader, 0)?;

        // Local synthetic (shareable, completed) flags. No task text, IDs or
        // private batch sizes are needed by the dashboard or replaying reader.
        let public_count = |tasks: &[(bool, bool)]| {
            tasks
                .iter()
                .filter(|&&(shared, done)| shared && done)
                .count()
        };
        let mut local = vec![(true, true), (true, false), (true, true)];
        local.extend(vec![(false, true); private_completions]);
        let counts = [
            public_count(&local),
            public_count(&[(false, true), (true, true)]),
        ];
        assert_eq!(counts, [2, 1]);

        let mut log = Vec::new();
        for (writer, source, count) in [(alice, &a, counts[0]), (bob, &b, counts[1])] {
            for _ in 0..count {
                log.push((writer, source.propose(Edit::Increment)?));
            }
        }
        let mut committed = Dashboard::default();
        for (index, (writer, effect)) in log.iter().enumerate() {
            effect.authorize(SCOPE, writer.participant, *writer)?;
            committed = committed.transition(writer.participant, &effect.operation)?;
            let revision = index as u64 + 1;
            for peer in [&mut a, &mut b] {
                assert_eq!(
                    peer.receive(revision, effect, writer.participant, *writer)?,
                    Delivery::Applied
                );
            }
            if revision == 1 {
                viewer.receive(revision, effect, writer.participant, *writer)?;
                viewer.disconnect();
            }
        }

        let head = a.revision();
        assert_eq!(head, 3);
        viewer.reconnect(reader, head)?;
        for (revision, expected) in [
            (2, Delivery::Applied),
            (3, Delivery::Applied),
            (2, Delivery::Duplicate),
        ] {
            let (writer, effect) = &log[revision as usize - 1];
            assert_eq!(
                viewer.receive(revision, effect, writer.participant, *writer)?,
                expected
            );
        }
        assert_eq!(viewer.propose(Edit::Increment), Err(Error::Unauthorized));
        for peer in [&a, &b, &viewer] {
            assert_eq!(peer.state()?, &committed);
            assert_eq!(peer.revision(), head);
        }

        let pending = b.propose(Edit::Increment)?;
        b.revoke();
        let revoked = Grant {
            generation: 2,
            permission: Permission::Revoked,
            ..bob
        };
        assert_eq!(
            pending.authorize(SCOPE, bob.participant, revoked),
            Err(Error::Unauthorized)
        );
        assert_eq!(b.state(), Err(Error::Revoked));

        // Regrant requires a fresh replica. Neither an old committed entry
        // nor a queued increment can be replayed under the new generation.
        let renewed = Grant {
            generation: 3,
            ..bob
        };
        let mut replacement = Replica::<Dashboard>::open(VERSION, renewed, head)?;
        assert_eq!(
            replacement.receive(head, &log[2].1, bob.participant, renewed),
            Err(Error::StaleGrant)
        );
        assert_eq!(replacement.revision(), 0);
        assert_eq!(replacement.state()?, &Dashboard::default());
        replacement.recover_checked(
            a.defer_snapshot(renewed)?,
            alice.participant,
            alice,
            renewed,
        )?;
        for peer in [&mut a, &mut replacement, &mut viewer] {
            assert_eq!(
                peer.receive(head + 1, &pending, bob.participant, renewed),
                Err(Error::StaleGrant)
            );
            assert_eq!(peer.status(), Status::Live);
            assert_eq!(peer.revision(), head);
            assert_eq!(peer.state()?, &committed);
        }
        assert_eq!(committed.rows.len(), 2);
        assert_eq!(committed.rows[&alice.participant].count, 2);
        assert_eq!(committed.rows[&bob.participant].count, 1);
        assert!(committed.rows.values().all(|row| row.note.is_empty()));
        Ok(committed)
    }

    assert_eq!(run(0)?, run(7)?);
    Ok(())
}
