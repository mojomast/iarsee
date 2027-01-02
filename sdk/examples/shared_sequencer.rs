//! Two synthetic writers and a reader editing a silent boolean grid.

use iarsee_sdk::shared::{
    Error, Grant, Participant, Permission, Replica, Scope, SharedApp, Status, VERSION,
    sequencer::{Sequencer, SetCell},
};

fn main() -> Result<(), Error> {
    let scope = Scope {
        room: [1; 32],
        instance: [2; 32],
        package: Sequencer::PACKAGE,
    };
    let grant = |id, permission| Grant {
        participant: Participant {
            scope,
            pseudonym: [id; 32],
        },
        generation: 1,
        permission,
    };
    let alice = grant(3, Permission::Write);
    let bob = grant(4, Permission::Write);
    let charlie = grant(5, Permission::Read);
    // A host-owned permission table. This run keeps all three grants active.
    let grants = [alice, bob, charlie];
    let lookup = |participant: Participant| {
        grants
            .iter()
            .copied()
            .find(|g| g.participant == participant)
            .ok_or(Error::Unauthorized)
    };
    let mut a = Replica::<Sequencer>::open(VERSION, alice, 0)?;
    let mut b = Replica::<Sequencer>::open(VERSION, bob, 0)?;
    let mut c = Replica::<Sequencer>::open(VERSION, charlie, 0)?;
    c.disconnect();

    let first = a.propose(SetCell {
        row: 0,
        step: 0,
        active: true,
    })?;
    let second = b.propose(SetCell {
        row: 7,
        step: 15,
        active: true,
    })?;
    // These independent cell assignments were bounds-checked by `propose`.
    first.authorize(scope, alice.participant, lookup(alice.participant)?)?;
    second.authorize(scope, bob.participant, lookup(bob.participant)?)?;
    for peer in [&mut a, &mut b] {
        peer.receive(1, &first, alice.participant, lookup(alice.participant)?)?;
        peer.receive(2, &second, bob.participant, lookup(bob.participant)?)?;
    }

    // Bind Charlie's grant before queuing, then refresh both grants at delivery.
    let transfer = a.defer_snapshot(lookup(charlie.participant)?)?;
    c.reconnect(lookup(charlie.participant)?, 2)?;
    c.recover_checked(
        transfer,
        alice.participant,
        lookup(alice.participant)?,
        lookup(charlie.participant)?,
    )?;
    assert_eq!(c.status(), Status::Live);
    assert_eq!(a.state()?, b.state()?);
    assert_eq!(b.state()?, c.state()?);
    assert_eq!(c.state()?.cell(7, 15), Some(true));
    assert_eq!(c.propose(first.operation), Err(Error::Unauthorized));
    println!(
        "Three replicas agree on the silent grid at revision {}",
        c.revision()
    );
    Ok(())
}

#[test]
fn read_only_catch_up() {
    main().unwrap();
}
