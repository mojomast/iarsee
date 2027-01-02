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
    for peer in [&mut a, &mut b] {
        peer.receive(1, &first, alice.participant, alice)?;
        peer.receive(2, &second, bob.participant, bob)?;
    }

    // Bind Charlie's grant before queuing, then refresh both grants at delivery.
    let transfer = a.defer_snapshot(charlie)?;
    c.reconnect(charlie, 2)?;
    c.recover_checked(transfer, alice.participant, alice, charlie)?;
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
