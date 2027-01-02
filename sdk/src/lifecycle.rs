//! SDK 2.0 in-memory host lifecycle. No wire protocol or app callbacks.
//!
//! Keep one machine per authenticated participant and use a fresh scope instance
//! for every new run. The host supplies grants independently of app input and
//! serializes delivery, permission changes and effect commits. Check payload
//! sizes and operation-specific permissions separately (including draft rules).
//! This machine retains only counters and the latest response slot.

use crate::shared::{Grant, Permission};

pub const VERSION: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Created,
    Restored,
    Active,
    Suspended,
    Closed,
    Revoked,
}

/// Host delivery metadata. Map ordinary SDK callbacks to `Input` after open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Restore,
    Open,
    Input,
    Suspend,
    Resume,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    WrongParticipant,
    StaleGrant,
    Revoked,
    InvalidTransition,
    OutOfOrder,
    Exhausted,
    Inactive,
    ReadOnly,
    StaleResponse,
}

/// Host-held correlation for a single proposed write. Never accept a grant
/// supplied by the app as proof of current authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    grant: Grant,
    sequence: u32,
}

#[derive(Debug)]
pub struct Lifecycle {
    grant: Grant,
    state: State,
    sequence: u32,
    pending: bool,
}

impl Lifecycle {
    /// Bind the full room, package, instance and pseudonym before delivery.
    pub fn new(grant: Grant) -> Result<Self, Error> {
        if grant.generation == 0 {
            return Err(Error::StaleGrant);
        }
        if grant.permission == Permission::Revoked {
            return Err(Error::Revoked);
        }
        Ok(Self {
            grant,
            state: State::Created,
            sequence: 0,
            pending: false,
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Last accepted event; zero before the first delivery.
    pub fn sequence(&self) -> u32 {
        self.sequence
    }

    fn check_participant(&self, grant: Grant) -> Result<(), Error> {
        if grant.participant != self.grant.participant {
            return Err(Error::WrongParticipant);
        }
        if self.state == State::Revoked {
            return Err(Error::Revoked);
        }
        Ok(())
    }

    fn check_current(&self, current: Grant) -> Result<(), Error> {
        self.check_participant(current)?;
        if current != self.grant {
            return Err(Error::StaleGrant);
        }
        Ok(())
    }

    /// Apply trusted permission changes immediately, even at sequence exhaustion.
    /// Every change cancels pending work. Revocation ends this run permanently.
    pub fn change_grant(&mut self, next: Grant) -> Result<(), Error> {
        self.check_participant(next)?;
        if self.state == State::Closed {
            return Err(Error::InvalidTransition);
        }
        if next.generation <= self.grant.generation {
            return Err(Error::StaleGrant);
        }
        self.grant = next;
        self.pending = false;
        if next.permission == Permission::Revoked {
            self.state = State::Revoked;
        }
        Ok(())
    }

    /// Accept exactly the next one-based sequence, with no buffering or wrap.
    /// Each accepted event supersedes the previous response. Only writable
    /// open, input and resume callbacks may propose a write. At `u32::MAX`
    /// retire the run after handling its final response.
    pub fn deliver(
        &mut self,
        current: Grant,
        sequence: u32,
        event: Event,
    ) -> Result<Option<Response>, Error> {
        self.check_current(current)?;
        if sequence != self.sequence.checked_add(1).ok_or(Error::Exhausted)? {
            return Err(Error::OutOfOrder);
        }
        use State::*;
        self.state = match (self.state, event) {
            (Created, Event::Restore) => Restored,
            (Created | Restored, Event::Open)
            | (Active, Event::Input)
            | (Suspended, Event::Resume) => Active,
            (Active, Event::Suspend) => Suspended,
            (Created | Restored | Active | Suspended, Event::Close) => Closed,
            _ => return Err(Error::InvalidTransition),
        };
        self.sequence = sequence;
        self.pending = self.state == Active && current.permission == Permission::Write;
        Ok(self.pending.then_some(Response {
            grant: current,
            sequence,
        }))
    }

    /// Consume the latest response immediately before committing a write.
    /// Supply the live host grant on every attempt, including delayed replies.
    pub fn authorize_effect(&mut self, current: Grant, response: Response) -> Result<(), Error> {
        self.check_current(current)?;
        self.check_current(response.grant)?;
        if self.state != State::Active {
            return Err(Error::Inactive);
        }
        if current.permission != Permission::Write {
            return Err(Error::ReadOnly);
        }
        if !self.pending || response.sequence != self.sequence {
            return Err(Error::StaleResponse);
        }
        self.pending = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{Participant, Scope};

    const WRITE: Grant = Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [2; 32],
                package: "test",
            },
            pseudonym: [3; 32],
        },
        generation: 1,
        permission: Permission::Write,
    };

    fn opened() -> (Lifecycle, Response) {
        let mut host = Lifecycle::new(WRITE).unwrap();
        let reply = host.deliver(WRITE, 1, Event::Open).unwrap().unwrap();
        (host, reply)
    }

    #[test]
    fn restore_once_then_open_and_close() {
        let mut host = Lifecycle::new(WRITE).unwrap();
        assert_eq!(
            host.deliver(WRITE, 1, Event::Input),
            Err(Error::InvalidTransition)
        );
        assert_eq!(host.deliver(WRITE, 1, Event::Restore), Ok(None));
        assert_eq!(
            host.deliver(WRITE, 2, Event::Restore),
            Err(Error::InvalidTransition)
        );
        let reply = host.deliver(WRITE, 2, Event::Open).unwrap().unwrap();
        assert_eq!(host.deliver(WRITE, 3, Event::Close), Ok(None));
        assert_eq!(host.authorize_effect(WRITE, reply), Err(Error::Inactive));
        assert_eq!(
            host.deliver(WRITE, 4, Event::Open),
            Err(Error::InvalidTransition)
        );
        assert_eq!(host.state(), State::Closed);
    }

    #[test]
    fn rejected_events_preserve_the_single_response_slot() {
        let (mut host, reply) = opened();
        for seq in [0, 1, 3, u32::MAX] {
            assert_eq!(
                host.deliver(WRITE, seq, Event::Input),
                Err(Error::OutOfOrder)
            );
        }
        assert_eq!(
            host.deliver(WRITE, 2, Event::Resume),
            Err(Error::InvalidTransition)
        );
        assert_eq!(host.sequence(), 1);
        assert_eq!(host.authorize_effect(WRITE, reply), Ok(()));
        assert_eq!(
            host.authorize_effect(WRITE, reply),
            Err(Error::StaleResponse)
        );
    }

    #[test]
    fn suspension_discards_work_even_across_resume() {
        let (mut host, before) = opened();
        assert_eq!(host.deliver(WRITE, 2, Event::Suspend), Ok(None));
        assert_eq!(host.authorize_effect(WRITE, before), Err(Error::Inactive));
        assert_eq!(
            host.deliver(WRITE, 3, Event::Input),
            Err(Error::InvalidTransition)
        );
        let after = host.deliver(WRITE, 3, Event::Resume).unwrap().unwrap();
        assert_eq!(
            host.authorize_effect(WRITE, before),
            Err(Error::StaleResponse)
        );
        assert_eq!(host.authorize_effect(WRITE, after), Ok(()));
    }

    #[test]
    fn exact_identity_checked_on_delivery_rotation_and_reply() {
        let (mut host, reply) = opened();
        let mut others = [WRITE; 4];
        others[0].participant.scope.instance[31] ^= 1;
        others[1].participant.scope.room[0] ^= 1;
        others[2].participant.scope.package = "other";
        others[3].participant.pseudonym[0] ^= 1;
        for other in others {
            let mut peer = Lifecycle::new(other).unwrap();
            let foreign = peer.deliver(other, 1, Event::Open).unwrap().unwrap();
            assert_eq!(
                host.deliver(other, 2, Event::Input),
                Err(Error::WrongParticipant)
            );
            assert_eq!(
                host.change_grant(Grant {
                    generation: 2,
                    ..other
                }),
                Err(Error::WrongParticipant)
            );
            assert_eq!(
                host.authorize_effect(WRITE, foreign),
                Err(Error::WrongParticipant)
            );
        }
        assert_eq!(host.authorize_effect(WRITE, reply), Ok(()));
    }

    #[test]
    fn generation_changes_require_explicit_rotation_and_fresh_work() {
        assert_eq!(
            Lifecycle::new(Grant {
                generation: 0,
                ..WRITE
            })
            .unwrap_err(),
            Error::StaleGrant
        );
        let (mut host, old) = opened();
        let read = Grant {
            generation: 2,
            permission: Permission::Read,
            ..WRITE
        };
        let renewed = Grant {
            generation: 3,
            ..WRITE
        };
        assert_eq!(host.authorize_effect(read, old), Err(Error::StaleGrant));
        assert_eq!(
            host.change_grant(Grant {
                generation: 1,
                ..read
            }),
            Err(Error::StaleGrant)
        );
        host.change_grant(read).unwrap();
        assert_eq!(host.deliver(read, 2, Event::Input), Ok(None));
        assert_eq!(host.change_grant(WRITE), Err(Error::StaleGrant));
        host.change_grant(renewed).unwrap();
        assert_eq!(host.deliver(WRITE, 3, Event::Input), Err(Error::StaleGrant));
        let fresh = host.deliver(renewed, 3, Event::Input).unwrap().unwrap();
        assert_eq!(host.authorize_effect(renewed, old), Err(Error::StaleGrant));
        assert_eq!(host.authorize_effect(renewed, fresh), Ok(()));
    }

    #[test]
    fn exhaustion_cannot_wrap_or_block_revocation() {
        let (mut host, _) = opened();
        host.sequence = u32::MAX - 1;
        let last = host
            .deliver(WRITE, u32::MAX, Event::Input)
            .unwrap()
            .unwrap();
        assert_eq!(host.deliver(WRITE, 0, Event::Input), Err(Error::Exhausted));
        let revoked = Grant {
            generation: 2,
            permission: Permission::Revoked,
            ..WRITE
        };
        host.change_grant(revoked).unwrap();
        assert_eq!(host.authorize_effect(WRITE, last), Err(Error::Revoked));
        assert_eq!(
            host.change_grant(Grant {
                generation: 3,
                ..WRITE
            }),
            Err(Error::Revoked)
        );
        assert_eq!(Lifecycle::new(revoked).unwrap_err(), Error::Revoked);
    }
}
