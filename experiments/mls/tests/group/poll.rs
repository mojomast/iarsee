//! The fixture host sequences verified votes. The order is external to MLS.
//! No wire-provided voter, approval or revision is used by the replica.
use super::{CredentialWithKey, Participant, group, ship};
use iarsee_sdk::shared::{
    Delivery, Effect, Error, Gap, Grant, Participant as Actor, Permission, Replica, Scope,
    SharedApp, Status, VERSION,
    poll::{Choice, Poll},
};

type Vote = Effect<Option<Choice>>;

fn members(clients: &[Participant; 3]) -> [Grant; 3] {
    use ring::rand::{SecureRandom, SystemRandom};
    let random = || {
        let mut opaque = [0; 32];
        SystemRandom::new().fill(&mut opaque).unwrap();
        opaque
    };
    let scope = Scope {
        room: clients[0].board.scope().room,
        instance: random(),
        package: Poll::PACKAGE,
    };
    std::array::from_fn(|_| Grant {
        participant: Actor {
            scope,
            pseudonym: random(),
        },
        permission: Permission::Write,
        generation: 1,
    })
}

fn cast(client: &mut Participant, vote: &Vote, current: Grant) -> Result<Vec<u8>, &'static str> {
    client.require_ready()?;
    let scope = current.participant.scope;
    vote.authorize(scope, current.participant, current)
        .map_err(|_| "invalid vote")?;
    let mut body = Poll::PACKAGE.as_bytes().to_vec();
    body.extend_from_slice(&scope.room);
    body.extend_from_slice(&scope.instance);
    body.extend_from_slice(&vote.generation.to_be_bytes());
    body.push(match vote.operation {
        None => 0,
        Some(Choice::Morning) => 1,
        Some(Choice::Afternoon) => 2,
    });
    Ok(client.device.send(&mut client.group, &body))
}

async fn collect(
    voter: &Participant,
    reader: &mut Participant,
    pins: &[CredentialWithKey; 3],
    grants: &[Grant; 3],
    wire: &[u8],
) -> Result<(usize, Vote), &'static str> {
    let raw = ship(voter, reader, wire).await?;
    reader.receive(pins, &raw, |_, sender, bytes| {
        validate_vote(sender, &bytes, grants).map_err(|_| "invalid vote")
    })
}

fn validate_vote(sender: usize, bytes: &[u8], grants: &[Grant; 3]) -> Result<(usize, Vote), Error> {
    let grant = grants[sender];
    let author = grant.participant;
    let body = bytes
        .strip_prefix(Poll::PACKAGE.as_bytes())
        .and_then(|b| b.strip_prefix(&author.scope.room))
        .and_then(|b| b.strip_prefix(&author.scope.instance))
        .ok_or(Error::WrongScope)?;
    let [generation @ .., choice] = body else {
        return Err(Error::InvalidOperation);
    };
    let vote = Effect {
        version: VERSION,
        author,
        generation: u64::from_be_bytes(generation.try_into().map_err(|_| Error::InvalidOperation)?),
        operation: match choice {
            0 => None,
            1 => Some(Choice::Morning),
            2 => Some(Choice::Afternoon),
            _ => return Err(Error::InvalidOperation),
        },
    };
    vote.authorize(author.scope, author, grant)?;
    Ok((sender, vote))
}

#[tokio::test]
async fn invalid_vote_blocks_sending_and_forwarding_across_the_journey() {
    let (devices, pins) = group();
    let grants = members(&devices);
    let [mut alice, mut bob, carol] = devices;
    let vote = Replica::<Poll>::open(VERSION, grants[1], 0)
        .unwrap()
        .propose(Some(Choice::Morning))
        .unwrap();
    // Authentic application content, delivered to the wrong application.
    let wire = alice.say("not a vote");
    assert_eq!(
        collect(&alice, &mut bob, &pins, &grants, &wire).await.err(),
        Some("invalid vote")
    );
    let stopped = "new trusted session required";
    assert_eq!(cast(&mut bob, &vote, grants[1]), Err(stopped));
    assert_eq!(ship(&bob, &carol, &wire).await, Err(stopped));
    assert_eq!(ship(&alice, &bob, &wire).await, Err(stopped));
    assert_eq!(bob.suspend().err(), Some(stopped));
}

#[tokio::test]
async fn authenticated_poll_recovers_a_gap_and_rechecks_deferred_votes() {
    let (mut devices, pins) = group();
    let mut grants = members(&devices);
    let mut replicas = grants.map(|g| Replica::<Poll>::open(VERSION, g, 0).unwrap());
    let mut held = None;
    for (voter, choice) in [Choice::Morning, Choice::Afternoon, Choice::Afternoon]
        .into_iter()
        .enumerate()
    {
        let vote = replicas[voter].propose(Some(choice)).unwrap();
        let wire = cast(&mut devices[voter], &vote, grants[voter]).unwrap();
        let revision = voter as u64 + 1;
        for (i, replica) in replicas.iter_mut().enumerate() {
            let (sender, effect) = if i == voter {
                (i, vote.clone())
            } else {
                let [from, to] = devices.get_disjoint_mut([voter, i]).unwrap();
                collect(from, to, &pins, &grants, &wire).await.unwrap()
            };
            assert_eq!(sender, voter);
            if i == 0 && voter == 1 {
                held = Some((sender, effect));
                continue;
            }
            let apply = |r: &mut Replica<Poll>| {
                r.receive(
                    revision,
                    &effect,
                    grants[sender].participant,
                    grants[sender],
                )
            };
            if i == 0 && voter == 2 {
                assert_eq!(
                    apply(replica),
                    Ok(Delivery::Gap(Gap {
                        first: 2,
                        through: 3
                    }))
                );
                assert_eq!(replica.propose(None), Err(Error::CatchingUp));
                let (index, prior) = held.take().unwrap();
                let grant = grants[index];
                replica
                    .receive(2, &prior, grant.participant, grant)
                    .unwrap();
            }
            assert_eq!(apply(replica), Ok(Delivery::Applied));
        }
    }
    for replica in &replicas {
        assert_eq!(replica.status(), Status::Live);
        assert_eq!(replica.state().unwrap().tally(), (1, 2));
    }
    let pending = replicas[2].propose(None).unwrap();
    let wire = cast(&mut devices[2], &pending, grants[2]).unwrap();
    let [from, to] = devices.get_disjoint_mut([2, 0]).unwrap();
    let (index, verified) = collect(from, to, &pins, &grants, &wire).await.unwrap();
    replicas[index].revoke();
    grants[index].permission = Permission::Revoked;
    grants[index].generation += 1;
    assert_eq!(
        replicas[0].receive(4, &verified, grants[index].participant, grants[index]),
        Err(Error::Unauthorized)
    );
    assert_eq!(replicas[0].revision(), 3);
    assert_eq!(replicas[0].state().unwrap().tally(), (1, 2));
}
