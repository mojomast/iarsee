//! Offline decisions with two scoped writers and a read-only observer.
//! Writers can replace or withdraw only their own vote while voting is open.
//! Only the proposer can close, after at least two distinct participants vote.
//! A strict majority of recorded choices approves; ties reject. Closing is final.

use std::collections::BTreeMap;

use iarsee_sdk::shared::{
    Delivery, Effect, Error, Grant, Participant, Permission, Replica, Scope, SharedApp, Status,
    VERSION,
};

const MAX_PROPOSALS: usize = 8;
const MAX_VOTERS: usize = 16;
const TITLE_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Yes,
    No,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Propose(Box<str>),
    Vote(Choice),
    Withdraw,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit {
    slot: u8,
    action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Open,
    Approved,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Proposal {
    title: Box<str>,
    proposer: Participant,
    votes: BTreeMap<Participant, Choice>,
    outcome: Outcome,
}

impl Proposal {
    fn tally(&self) -> (usize, usize) {
        let yes = self.votes.values().filter(|&&v| v == Choice::Yes).count();
        (yes, self.votes.len() - yes)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Decisions([Option<Proposal>; MAX_PROPOSALS]);

impl SharedApp for Decisions {
    const PACKAGE: &'static str = "iarsee.decisions/1";
    type Operation = Edit;

    fn validate_operation(edit: &Edit) -> Result<(), Error> {
        if usize::from(edit.slot) >= MAX_PROPOSALS {
            return Err(Error::InvalidOperation);
        }
        let Action::Propose(title) = &edit.action else {
            return Ok(());
        };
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
        Ok(())
    }

    fn transition(&self, author: Participant, edit: &Edit) -> Result<Self, Error> {
        Self::validate_operation(edit)?;
        let mut next = self.clone();
        let slot = &mut next.0[usize::from(edit.slot)];
        // Slots are never reused, so a delayed vote cannot target a new question.
        if let Action::Propose(title) = &edit.action {
            if slot.is_some() {
                return Err(Error::InvalidOperation);
            }
            *slot = Some(Proposal {
                title: title.clone(),
                proposer: author,
                votes: BTreeMap::new(),
                outcome: Outcome::Open,
            });
            return Ok(next);
        }
        let proposal = slot
            .as_mut()
            .filter(|p| p.outcome == Outcome::Open)
            .ok_or(Error::InvalidOperation)?;
        match &edit.action {
            Action::Vote(choice) => {
                let votes = &mut proposal.votes;
                if votes.len() == MAX_VOTERS && !votes.contains_key(&author) {
                    return Err(Error::Capacity);
                }
                votes.insert(author, *choice);
            }
            Action::Withdraw => {
                proposal.votes.remove(&author);
            }
            Action::Close => {
                if author != proposal.proposer {
                    return Err(Error::Unauthorized);
                }
                let (yes, no) = proposal.tally();
                if yes + no < 2 {
                    return Err(Error::InvalidOperation);
                }
                proposal.outcome = if yes > no {
                    Outcome::Approved
                } else {
                    Outcome::Rejected
                };
            }
            Action::Propose(_) => return Err(Error::InvalidOperation),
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
                package: Decisions::PACKAGE,
            },
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    }
}

fn edit(action: Action) -> Edit {
    Edit { slot: 0, action }
}

// The host authenticates the sender independently, serializes grant changes
// with commits and validates each proposal against Alice's up-to-date prefix.
fn commit(
    head: &mut Replica<Decisions>,
    sender: Participant,
    current: Grant,
    effect: &Effect<Edit>,
) -> Result<u64, Error> {
    effect.authorize(head.participant().scope, sender, current)?;
    head.state()?.transition(sender, &effect.operation)?;
    let revision = head.revision().checked_add(1).ok_or(Error::Capacity)?;
    assert_eq!(
        head.receive(revision, effect, sender, current)?,
        Delivery::Applied
    );
    Ok(revision)
}

fn main() -> Result<(), Error> {
    use Action::*;
    use Choice::*;
    let alice = writer(3);
    let bob = writer(4);
    let observer = Grant {
        permission: Permission::Read,
        ..writer(5)
    };
    let (a, b) = (alice.participant, bob.participant);
    let mut head = Replica::<Decisions>::open(VERSION, alice, 0)?;
    let mut peer = Replica::<Decisions>::open(VERSION, bob, 0)?;
    let mut viewer = Replica::<Decisions>::open(VERSION, observer, 0)?;
    viewer.disconnect();

    let question = head.propose(edit(Propose("Publish the meeting notes?".into())))?;
    let first = commit(&mut head, a, alice, &question)?;
    peer.receive(first, &question, a, alice)?;
    let ballot = peer.propose(edit(Vote(Yes)))?;
    let second = commit(&mut head, b, bob, &ballot)?;
    peer.receive(second, &ballot, b, bob)?;
    peer.disconnect();

    // The host keeps this fixed script's suffix. Grants stay current throughout.
    let mut suffix = Vec::new();
    for action in [Vote(No), Vote(Yes), Withdraw, Vote(Yes), Close] {
        let effect = head.propose(edit(action))?;
        suffix.push((commit(&mut head, a, alice, &effect)?, effect));
    }
    viewer.reconnect(observer, head.revision())?;
    viewer.receive(first, &question, a, alice)?;
    viewer.receive(second, &ballot, b, bob)?;
    peer.reconnect(bob, head.revision())?;
    assert_eq!(peer.propose(edit(Vote(No))), Err(Error::CatchingUp));
    let expected = [(1, 1), (2, 0), (1, 0), (2, 0), (2, 0)];
    assert_eq!(suffix.len(), expected.len());
    for ((revision, effect), totals) in suffix.iter().zip(expected) {
        for replica in [&mut peer, &mut viewer] {
            assert_eq!(
                replica.receive(*revision, effect, a, alice)?,
                Delivery::Applied
            );
            assert_eq!(
                replica.receive(*revision, effect, a, alice)?,
                Delivery::Duplicate
            );
            let proposal = replica.state()?.0[0]
                .as_ref()
                .ok_or(Error::InvalidOperation)?;
            assert_eq!(proposal.tally(), totals);
            assert_eq!(proposal.votes.get(&b), Some(&Yes));
        }
    }
    // A late retry keeps its original revision; it cannot erase the new vote.
    let (revision, withdrawal) = &suffix[2];
    assert_eq!(withdrawal.operation.action, Withdraw);
    let closed = head.state()?.clone();
    let last = head.revision();
    for replica in [&mut head, &mut peer, &mut viewer] {
        assert_eq!(
            replica.receive(*revision, withdrawal, a, alice)?,
            Delivery::Duplicate
        );
        assert_eq!(replica.status(), Status::Live);
        assert_eq!(replica.revision(), last);
        assert_eq!(replica.state()?, &closed);
    }
    assert_eq!(viewer.propose(edit(Withdraw)), Err(Error::Unauthorized));
    assert_eq!(peer.propose(edit(Withdraw)), Err(Error::InvalidOperation));
    assert_eq!(
        commit(&mut head, a, alice, withdrawal),
        Err(Error::InvalidOperation)
    );
    assert_eq!(head.revision(), last);
    assert_eq!(head.state()?, &closed);
    let result = closed.0[0].as_ref().ok_or(Error::InvalidOperation)?;
    assert_eq!(result.outcome, Outcome::Approved);
    let (yes, no) = result.tally();
    println!(
        "Three replicas at revision {last}: {} {:?} ({yes} yes, {no} no)",
        result.title, result.outcome
    );
    for (name, actor) in [("Alice", a), ("Bob", b)] {
        println!("{name}: {:?}", result.votes[&actor]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Choice::*, *};

    #[test]
    fn three_replicas_agree_after_withdrawal_retries_and_revote() {
        main().unwrap();
    }

    #[test]
    fn regrant_cannot_revive_a_pending_withdrawal() {
        let mut bob = writer(4);
        let mut peer = Replica::<Decisions>::open(VERSION, bob, 0).unwrap();
        let alice = writer(3);
        let mut head = Replica::<Decisions>::open(VERSION, alice, 0).unwrap();
        let question = head
            .propose(edit(Propose("Release today?".into())))
            .unwrap();
        let first = commit(&mut head, alice.participant, alice, &question).unwrap();
        peer.receive(first, &question, alice.participant, alice)
            .unwrap();
        let ballot = peer.propose(edit(Vote(Yes))).unwrap();
        let second = commit(&mut head, bob.participant, bob, &ballot).unwrap();
        peer.receive(second, &ballot, bob.participant, bob).unwrap();
        let before = head.state().unwrap().clone();
        let pending = peer.propose(edit(Withdraw)).unwrap();
        peer.revoke();
        bob.generation += 1;
        bob.permission = Permission::Revoked;
        assert_eq!(
            commit(&mut head, bob.participant, bob, &pending),
            Err(Error::Unauthorized)
        );
        bob.generation += 1;
        bob.permission = Permission::Write;
        assert_eq!(
            commit(&mut head, bob.participant, bob, &pending),
            Err(Error::StaleGrant)
        );
        assert_eq!(
            head.receive(second + 1, &pending, bob.participant, bob),
            Err(Error::StaleGrant)
        );
        assert_eq!(head.revision(), second);
        assert_eq!(head.state().unwrap(), &before);
    }

    #[test]
    fn only_the_proposer_can_close_with_quorum_and_ties_reject() {
        let a = writer(3).participant;
        let b = writer(4).participant;
        let empty = Decisions::default();
        let invalid = Err(Error::InvalidOperation);
        assert_eq!(empty.transition(a, &edit(Vote(Yes))), invalid);
        let question = edit(Propose("Move the deadline?".into()));
        let open = empty.transition(a, &question).unwrap();
        assert_eq!(open.transition(b, &question), invalid);
        let one = open
            .transition(a, &edit(Vote(No)))
            .unwrap()
            .transition(a, &edit(Vote(Yes)))
            .unwrap();
        assert_eq!(one.transition(a, &edit(Close)), invalid);
        let two = one.transition(b, &edit(Vote(No))).unwrap();
        let withdrawn = two.transition(b, &edit(Withdraw)).unwrap();
        assert_eq!(withdrawn, one);
        assert_eq!(withdrawn.transition(b, &edit(Withdraw)).unwrap(), one);
        assert_eq!(withdrawn.transition(a, &edit(Close)), invalid);
        assert_eq!(two.transition(b, &edit(Close)), Err(Error::Unauthorized));
        let closed = two.transition(a, &edit(Close)).unwrap();
        assert_eq!(closed.0[0].as_ref().unwrap().outcome, Outcome::Rejected);
        assert_eq!(closed.transition(b, &edit(Vote(Yes))), invalid);
        assert_eq!(closed.transition(b, &edit(Withdraw)), invalid);
        assert_eq!(closed.transition(a, &edit(Close)), invalid);
    }

    #[test]
    fn bounded_questions_and_replaceable_choices() {
        for title in [" ", "a\nb", "a\u{202e}b", &"é".repeat(TITLE_BYTES / 2 + 1)] {
            assert_eq!(
                Decisions::validate_operation(&edit(Propose(title.into()))),
                Err(Error::InvalidOperation)
            );
        }
        let mut state = Decisions::default();
        let a = writer(3).participant;
        for slot in 0..MAX_PROPOSALS as u8 {
            state = state
                .transition(
                    a,
                    &Edit {
                        slot,
                        action: Propose("x".repeat(TITLE_BYTES).into()),
                    },
                )
                .unwrap();
        }
        assert_eq!(
            state.transition(
                a,
                &Edit {
                    slot: MAX_PROPOSALS as u8,
                    action: Vote(No)
                }
            ),
            Err(Error::InvalidOperation)
        );
        for id in 1..=MAX_VOTERS as u8 {
            state = state
                .transition(writer(id).participant, &edit(Vote(Yes)))
                .unwrap();
        }
        assert_eq!(
            state.transition(writer(99).participant, &edit(Vote(No))),
            Err(Error::Capacity)
        );
        let changed = state.transition(a, &edit(Vote(No))).unwrap();
        let votes = &changed.0[0].as_ref().unwrap().votes;
        assert_eq!(votes.len(), MAX_VOTERS);
        assert_eq!(votes[&a], No);
    }
}
