//! Offline decisions with a scripted host and two scoped writers.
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Decisions([Option<Proposal>; MAX_PROPOSALS]);

impl SharedApp for Decisions {
    const PACKAGE: &'static str = "iarsee.decisions/1";
    type Operation = Edit;

    fn validate_operation(edit: &Edit) -> Result<(), Error> {
        if usize::from(edit.slot) >= MAX_PROPOSALS {
            return Err(Error::InvalidOperation);
        }
        if let Action::Propose(title) = &edit.action {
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
        let votes = &mut proposal.votes;
        if let Action::Vote(choice) = &edit.action {
            if votes.len() == MAX_VOTERS && !votes.contains_key(&author) {
                return Err(Error::Capacity);
            }
            votes.insert(author, *choice);
        } else {
            if author != proposal.proposer {
                return Err(Error::Unauthorized);
            }
            if votes.len() < 2 {
                return Err(Error::InvalidOperation);
            }
            let yes = votes.values().filter(|&&v| v == Choice::Yes).count();
            proposal.outcome = if yes > votes.len() / 2 {
                Outcome::Approved
            } else {
                Outcome::Rejected
            };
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
    let (a, b) = (alice.participant, bob.participant);
    let mut head = Replica::<Decisions>::open(VERSION, alice, 0)?;
    let mut peer = Replica::<Decisions>::open(VERSION, bob, 0)?;

    let question = head.propose(edit(Propose("Publish the meeting notes?".into())))?;
    let first = commit(&mut head, a, alice, &question)?;
    peer.receive(first, &question, a, alice)?;
    let ballot = peer.propose(edit(Vote(Yes)))?;
    let second = commit(&mut head, b, bob, &ballot)?;
    peer.receive(second, &ballot, b, bob)?;
    peer.disconnect();

    // Retain exactly the three missing entries. Alice's grant stays current.
    let mut suffix = Vec::new();
    for action in [Vote(No), Vote(Yes), Close] {
        let effect = head.propose(edit(action))?;
        suffix.push((commit(&mut head, a, alice, &effect)?, effect));
    }
    peer.reconnect(bob, head.revision())?;
    assert_eq!(peer.propose(edit(Vote(No))), Err(Error::CatchingUp));
    for (revision, effect) in suffix {
        assert_eq!(
            peer.receive(revision, &effect, a, alice)?,
            Delivery::Applied
        );
        assert_eq!(
            peer.receive(revision, &effect, a, alice)?,
            Delivery::Duplicate
        );
    }
    assert_eq!(peer.status(), Status::Live);
    assert_eq!(head.state()?, peer.state()?);
    let result = peer.state()?.0[0].as_ref().ok_or(Error::InvalidOperation)?;
    assert_eq!(result.votes.len(), 2);
    assert_eq!(result.outcome, Outcome::Approved);
    println!(
        "Revision {}: {} {:?}",
        peer.revision(),
        result.title,
        result.outcome
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Choice::*, *};

    #[test]
    fn duplicate_replay_preserves_the_decision() {
        main().unwrap();
    }

    #[test]
    fn regrant_cannot_revive_a_pending_proposal() {
        let mut bob = writer(4);
        let mut peer = Replica::<Decisions>::open(VERSION, bob, 0).unwrap();
        let mut head = Replica::<Decisions>::open(VERSION, writer(3), 0).unwrap();
        let pending = peer
            .propose(edit(Propose("Release today?".into())))
            .unwrap();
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
            head.receive(1, &pending, bob.participant, bob),
            Err(Error::StaleGrant)
        );
        assert_eq!(head.revision(), 0);
        assert_eq!(head.state().unwrap(), &Decisions::default());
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
        assert_eq!(two.transition(b, &edit(Close)), Err(Error::Unauthorized));
        let closed = two.transition(a, &edit(Close)).unwrap();
        assert_eq!(closed.0[0].as_ref().unwrap().outcome, Outcome::Rejected);
        assert_eq!(closed.transition(b, &edit(Vote(Yes))), invalid);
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
