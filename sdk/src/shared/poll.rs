//! Starter shared app: one replaceable vote per scoped participant.

use std::collections::BTreeMap;

use super::{Error, Participant, SharedApp};

pub const MAX_VOTERS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Morning,
    Afternoon,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Poll {
    votes: BTreeMap<Participant, Choice>,
}

impl SharedApp for Poll {
    const PACKAGE: &'static str = "meeting-poll-v1";
    /// `Some(choice)` casts or replaces a ballot; `None` withdraws it.
    type Operation = Option<Choice>;

    fn transition(&self, author: Participant, op: &Self::Operation) -> Result<Self, Error> {
        let mut next = self.clone();
        if let Some(choice) = op {
            if self.votes.len() == MAX_VOTERS && !self.votes.contains_key(&author) {
                return Err(Error::Capacity);
            }
            next.votes.insert(author, *choice);
        } else {
            next.votes.remove(&author);
        }
        Ok(next)
    }
}

impl Poll {
    /// Returns (morning, afternoon).
    pub fn tally(&self) -> (usize, usize) {
        let morning = self
            .votes
            .values()
            .filter(|&&c| c == Choice::Morning)
            .count();
        (morning, self.votes.len() - morning)
    }
}
