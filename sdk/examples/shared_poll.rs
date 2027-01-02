//! In-process host simulation. Run from the SDK with
//! `cargo run --offline --locked --example shared_poll`.

use Choice::{Afternoon, Morning};
use iarsee_sdk::shared::poll::{Choice, Poll};
use iarsee_sdk::shared::{
    Delivery, Effect, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp,
    Status, VERSION,
};

// Single-threaded synthetic host. Only submit new proposals here. Retries of
// committed entries use their original revisions in `receive` below.
struct Host {
    scope: Scope,
    state: Poll,
    head: u64,
}

impl Host {
    fn commit(
        &mut self,
        effect: &Effect<Option<Choice>>,
        authenticated: Participant,
        current: Grant,
    ) -> Result<u64, Error> {
        effect.authorize(self.scope, authenticated, current)?;
        let next = self.state.transition(authenticated, &effect.operation)?;
        self.head = self.head.checked_add(1).ok_or(Error::InvalidRevision)?;
        self.state = next;
        Ok(self.head)
    }
}

fn main() -> Result<(), Error> {
    let scope = Scope {
        room: [1; 32],
        instance: [2; 32],
        package: Poll::PACKAGE,
    };
    let mut host = Host {
        scope,
        state: Poll::default(),
        head: 0,
    };
    // The fixture supplies identities and current grants independently of effects.
    let [alice, bob, charlie] = [3, 4, 5].map(|id| Grant {
        participant: Participant {
            scope,
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    });
    let mut a = Replica::<Poll>::open(VERSION, alice, host.head)?;
    let mut b = Replica::<Poll>::open(VERSION, bob, host.head)?;
    let mut c = Replica::<Poll>::open(VERSION, charlie, host.head)?;

    // The simulated host assigns one order, including for concurrent proposals.
    let first = c.propose(Some(Morning))?;
    let first_rev = host.commit(&first, charlie.participant, charlie)?;
    for peer in [&mut a, &mut b, &mut c] {
        peer.receive(first_rev, &first, charlie.participant, charlie)?;
    }
    c.disconnect();
    println!("Charlie disconnected at revision {}", c.revision());
    let second = a.propose(Some(Morning))?;
    let third = b.propose(Some(Afternoon))?;
    let second_rev = host.commit(&second, alice.participant, alice)?;
    let third_rev = host.commit(&third, bob.participant, bob)?;
    for peer in [&mut a, &mut b] {
        peer.receive(second_rev, &second, alice.participant, alice)?;
        peer.receive(third_rev, &third, bob.participant, bob)?;
    }

    c.reconnect(charlie, host.head)?;
    let gap = c.receive(third_rev, &third, bob.participant, bob)?;
    assert_eq!(
        gap,
        Delivery::Gap(Gap {
            first: 2,
            through: 3
        })
    );
    println!("Charlie requested replay of revisions {second_rev} through {third_rev}");
    c.receive(second_rev, &second, alice.participant, alice)?;
    assert_eq!(
        c.receive(second_rev, &second, alice.participant, alice)?,
        Delivery::Duplicate
    );
    c.receive(third_rev, &third, bob.participant, bob)?;
    assert_eq!(c.status(), Status::Live);

    let change = c.propose(Some(Afternoon))?;
    let change_rev = host.commit(&change, charlie.participant, charlie)?;
    for peer in [&mut a, &mut b, &mut c] {
        peer.receive(change_rev, &change, charlie.participant, charlie)?;
        assert_eq!(peer.revision(), 4);
    }
    assert_eq!(a.state()?, b.state()?);
    assert_eq!(b.state()?, c.state()?);
    let (morning, afternoon) = a.state()?.tally();
    assert_eq!((morning, afternoon), (1, 2));
    println!("Alice, Bob and Charlie converged: morning {morning}, afternoon {afternoon}");

    let pending = c.propose(None)?;
    c.revoke();
    assert_eq!(c.status(), Status::Revoked);
    let revoked = Grant {
        generation: 2,
        permission: Permission::Revoked,
        ..charlie
    };
    assert_eq!(
        host.commit(&pending, charlie.participant, revoked),
        Err(Error::Unauthorized)
    );
    // Explicit approval starts a new generation. The old request stays stale.
    let renewed = Grant {
        generation: 3,
        permission: Permission::Write,
        ..revoked
    };
    assert_eq!(
        host.commit(&pending, charlie.participant, renewed),
        Err(Error::StaleGrant)
    );
    assert_eq!(host.head, 4);
    assert_eq!(&host.state, a.state()?);
    println!("Charlie's old withdrawal was rejected during revocation and after regrant");

    let mut reopened = Replica::<Poll>::open(VERSION, renewed, host.head)?;
    let transfer = a.defer_snapshot(renewed)?;
    reopened.recover_checked(transfer, alice.participant, alice, renewed)?;
    let fresh = reopened.propose(None)?;
    let revision = host.commit(&fresh, charlie.participant, renewed)?;
    assert_eq!(revision, 5);
    for peer in [&mut a, &mut b, &mut reopened] {
        peer.receive(revision, &fresh, charlie.participant, renewed)?;
        assert_eq!(peer.state()?, &host.state);
    }
    assert_eq!(host.state.tally(), (1, 1));
    println!("Fresh withdrawal accepted at revision {revision}: morning 1, afternoon 1");
    Ok(())
}

#[test]
fn replay_and_regrant() {
    main().unwrap();
}
