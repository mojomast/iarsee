//! In-process host simulation. Run with `cargo run --example shared_poll`.

use iarsee_sdk::shared::{
    Delivery, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp, Status,
    VERSION,
    poll::{Choice::*, Poll},
};

fn main() -> Result<(), Error> {
    let scope = Scope {
        room: [1; 32],
        instance: [2; 32],
        package: Poll::PACKAGE,
    };
    // Synthetic host lookup. Real hosts authenticate senders independently.
    let [alice, bob, charlie] = [3, 4, 5].map(|id| Grant {
        participant: Participant {
            scope,
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    });
    let mut a = Replica::<Poll>::open(VERSION, alice, 0)?;
    let mut b = Replica::<Poll>::open(VERSION, bob, 0)?;
    let mut c = Replica::<Poll>::open(VERSION, charlie, 0)?;

    // The simulated host assigns one order, including for concurrent proposals.
    let first = c.propose(Some(Morning))?;
    for peer in [&mut a, &mut b, &mut c] {
        peer.receive(1, &first, charlie.participant, charlie)?;
    }
    c.disconnect();
    println!("Charlie disconnected at revision {}", c.revision());
    let second = a.propose(Some(Morning))?;
    let third = b.propose(Some(Afternoon))?;
    for peer in [&mut a, &mut b] {
        peer.receive(2, &second, alice.participant, alice)?;
        peer.receive(3, &third, bob.participant, bob)?;
    }

    c.reconnect(charlie, 3)?;
    let gap = c.receive(3, &third, bob.participant, bob)?;
    assert_eq!(
        gap,
        Delivery::Gap(Gap {
            first: 2,
            through: 3
        })
    );
    println!("Charlie requested replay: {gap:?}");
    c.receive(2, &second, alice.participant, alice)?;
    assert_eq!(
        c.receive(2, &second, alice.participant, alice)?,
        Delivery::Duplicate
    );
    c.receive(3, &third, bob.participant, bob)?;
    assert_eq!(c.status(), Status::Live);

    let change = c.propose(Some(Afternoon))?;
    for peer in [&mut a, &mut b, &mut c] {
        peer.receive(4, &change, charlie.participant, charlie)?;
        assert_eq!(peer.revision(), 4);
    }
    assert_eq!(a.state()?, b.state()?);
    assert_eq!(b.state()?, c.state()?);
    let (morning, afternoon) = a.state()?.tally();
    assert_eq!((morning, afternoon), (1, 2));
    println!("Alice, Bob and Charlie converged: morning {morning}, afternoon {afternoon}");

    let pending = c.propose(None)?;
    c.revoke();
    let revoked = Grant {
        generation: 2,
        permission: Permission::Revoked,
        ..charlie
    };
    assert_eq!(
        pending.authorize(scope, charlie.participant, revoked),
        Err(Error::Unauthorized)
    );
    println!("Charlie's pending withdrawal rejected after revocation");
    Ok(())
}
