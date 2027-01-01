//! Session-local grants for paired apps. This layer never loads an app, reads a
//! path, or interprets an action as chat. Only the UI can issue local consent.
use super::{PeerError, random_bytes};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const REVIEW: Duration = Duration::from_secs(90);
const MAX_INVITES: usize = 16;
const MAX_ACTIONS: u16 = 256;
const MAX_ACTION_BYTES: usize = crate::plugins::peer::MAX_EVENT_BYTES;
const BURST: usize = 12;

pub type Ticket = [u8; 16];
pub type Digest = [u8; 32];

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields, rename_all = "snake_case")]
enum Packet {
    Offer {
        ticket: Ticket,
        digest: Digest,
    },
    Accept {
        ticket: Ticket,
        digest: Digest,
    },
    Input {
        ticket: Ticket,
        seq: u16,
        data: Vec<u8>,
    },
    End {
        ticket: Ticket,
    },
}

impl Packet {
    fn bytes(&self) -> Result<Vec<u8>, &'static str> {
        serde_json::to_vec(self).map_err(|_| "Could not encode the app action.")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Offered,
    Review,
    Active,
}

#[derive(Clone, Copy)]
pub struct Grant {
    pub ticket: Ticket,
    pub digest: Digest,
    pub phase: Phase,
    deadline: Instant,
    sent: u16,
    received: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Ignore,
    Review,
    Accepted,
    Input(Vec<u8>),
    Ended,
}

#[derive(Default)]
pub struct Play {
    grant: Option<Grant>,
    used: Vec<Ticket>,
    recent: std::collections::VecDeque<Instant>,
}

type ResultOf<T> = Result<T, &'static str>;
type SendResult = Result<(), PeerError>;

impl Play {
    pub fn grant(&self) -> Option<Grant> {
        self.grant
    }

    fn start(&mut self, ticket: Ticket, digest: Digest, phase: Phase) {
        self.used.push(ticket);
        self.grant = Some(Grant {
            ticket,
            digest,
            phase,
            deadline: Instant::now() + REVIEW,
            sent: 0,
            received: 0,
        });
    }

    pub fn offer(
        &mut self,
        digest: Digest,
        send: impl FnOnce(Vec<u8>) -> SendResult,
    ) -> ResultOf<()> {
        if self.grant.is_some() || self.used.len() >= MAX_INVITES {
            return Err("Finish the current app or start a fresh contact session.");
        }
        let mut ticket = [0; 16];
        ticket.copy_from_slice(&random_bytes().map_err(|_| "Could not start an app.")?[..16]);
        send(Packet::Offer { ticket, digest }.bytes()?)
            .map_err(|_| "Could not send the app invitation.")?;
        self.start(ticket, digest, Phase::Offered);
        Ok(())
    }

    pub fn accept(
        &mut self,
        ticket: Ticket,
        digest: Digest,
        send: impl FnOnce(Vec<u8>) -> SendResult,
    ) -> ResultOf<()> {
        let g = self
            .grant
            .as_mut()
            .filter(|g| {
                g.phase == Phase::Review
                    && g.ticket == ticket
                    && g.digest == digest
                    && Instant::now() < g.deadline
            })
            .ok_or("Check the app and invitation again.")?;
        send(Packet::Accept { ticket, digest }.bytes()?)
            .map_err(|_| "Could not accept the invitation.")?;
        g.phase = Phase::Active;
        Ok(())
    }

    pub fn send_input(
        &mut self,
        ticket: Ticket,
        data: Vec<u8>,
        send: impl FnOnce(Vec<u8>) -> SendResult,
    ) -> ResultOf<()> {
        let g = self
            .grant
            .as_mut()
            .filter(|g| g.ticket == ticket && g.phase == Phase::Active)
            .ok_or("This app is no longer active.")?;
        if data.is_empty() || data.len() > MAX_ACTION_BYTES || g.sent >= MAX_ACTIONS {
            return Err("App action limit reached. End the app to start a new round.");
        }
        send(
            Packet::Input {
                ticket,
                seq: g.sent,
                data,
            }
            .bytes()?,
        )
        .map_err(|_| "Action was not queued. Try again.")?;
        g.sent += 1;
        Ok(())
    }

    pub fn end(&mut self, ticket: Ticket, send: impl FnOnce(Vec<u8>) -> SendResult) {
        if self.grant.is_some_and(|g| g.ticket == ticket) {
            self.grant = None;
            // Local revocation takes effect even if the connection has gone away.
            if let Ok(bytes) = (Packet::End { ticket }).bytes() {
                let _ = send(bytes);
            }
        }
    }

    pub fn expired(&self) -> Option<Ticket> {
        self.grant
            .filter(|g| g.phase != Phase::Active && Instant::now() >= g.deadline)
            .map(|g| g.ticket)
    }

    pub fn receive(
        &mut self,
        bytes: &[u8],
        send: impl FnOnce(Vec<u8>) -> SendResult,
    ) -> ResultOf<Update> {
        let now = Instant::now();
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= BURST || bytes.len() > super::MAX_APP_BYTES {
            return Err("Peer app traffic limit exceeded.");
        }
        self.recent.push_back(now);
        let data =
            serde_json::from_slice::<Packet>(bytes).map_err(|_| "Unexpected peer app message.")?;
        if let Packet::Offer { ticket, digest } = data {
            if self.used.contains(&ticket) {
                return Ok(Update::Ignore);
            }
            if self.grant.is_some() || self.used.len() >= MAX_INVITES {
                let _ = send(Packet::End { ticket }.bytes()?);
                return Ok(Update::Ignore);
            }
            self.start(ticket, digest, Phase::Review);
            return Ok(Update::Review);
        }
        let Some(g) = &mut self.grant else {
            return Ok(Update::Ignore);
        };
        match data {
            Packet::End { ticket } if ticket == g.ticket => {
                self.grant = None;
                Ok(Update::Ended)
            }
            Packet::Accept { ticket, digest } if ticket == g.ticket => {
                if g.phase != Phase::Offered || now >= g.deadline || digest != g.digest {
                    return Err("This app invitation is no longer valid.");
                }
                g.phase = Phase::Active;
                Ok(Update::Accepted)
            }
            Packet::Input { ticket, seq, data } if ticket == g.ticket => {
                if g.phase != Phase::Active
                    || seq != g.received
                    || seq >= MAX_ACTIONS
                    || data.is_empty()
                    || data.len() > MAX_ACTION_BYTES
                {
                    return Err("App action was unexpected or out of order.");
                }
                g.received += 1;
                Ok(Update::Input(data))
            }
            _ => Ok(Update::Ignore),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_is_bound_to_content_ticket_and_session() {
        let (mut one, mut two) = (Play::default(), Play::default());
        let mut offer = vec![];
        one.offer([7; 32], |msg| {
            offer = msg;
            Ok(())
        })
        .unwrap();
        let ticket = one.grant().unwrap().ticket;
        assert_eq!(two.receive(&offer, |_| unreachable!()), Ok(Update::Review));
        assert!(two.accept(ticket, [8; 32], |_| unreachable!()).is_err());
        assert!(two.accept([0; 16], [7; 32], |_| unreachable!()).is_err());
        assert!(one.send_input(ticket, vec![1], |_| unreachable!()).is_err());
        let mut accept = vec![];
        two.accept(ticket, [7; 32], |msg| {
            accept = msg;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            one.receive(&accept, |_| unreachable!()),
            Ok(Update::Accepted)
        );
        assert!(
            one.send_input(ticket, vec![1], |_| Err(PeerError::Unavailable))
                .is_err()
        );
        let mut packet = vec![];
        one.send_input(ticket, vec![2], |msg| {
            packet = msg;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            two.receive(&packet, |_| unreachable!()),
            Ok(Update::Input(vec![2]))
        );
        assert!(two.receive(&packet, |_| unreachable!()).is_err());
        two.end(ticket, |_| Err(PeerError::Unavailable));
        assert_eq!(two.receive(&packet, |_| unreachable!()), Ok(Update::Ignore));
        assert_eq!(two.receive(&offer, |_| unreachable!()), Ok(Update::Ignore));
        assert_eq!(
            Play::default().receive(&packet, |_| unreachable!()),
            Ok(Update::Ignore)
        );
    }

    #[test]
    fn wrong_definition_and_excess_traffic_never_activate_a_round() {
        let mut play = Play::default();
        let ticket = [42; 16];
        play.start(ticket, [5; 32], Phase::Offered);
        let wrong = Packet::Accept {
            ticket,
            digest: [6; 32],
        }
        .bytes()
        .unwrap();
        assert!(play.receive(&wrong, |_| unreachable!()).is_err());
        let unrelated = Packet::End { ticket: [9; 16] }.bytes().unwrap();
        for _ in 1..BURST {
            assert_eq!(
                play.receive(&unrelated, |_| unreachable!()),
                Ok(Update::Ignore)
            );
        }
        let valid = Packet::Accept {
            ticket,
            digest: [5; 32],
        }
        .bytes()
        .unwrap();
        assert!(play.receive(&valid, |_| unreachable!()).is_err());
        assert_eq!(play.grant().unwrap().phase, Phase::Offered);
    }

    #[test]
    fn review_expires_and_unexpected_inputs_do_not_grant_access() {
        let mut peer = Play::default();
        let ticket = [1; 16];
        peer.start(ticket, [2; 32], Phase::Review);
        let packet = Packet::Input {
            ticket,
            seq: 0,
            data: vec![2],
        }
        .bytes()
        .unwrap();
        assert!(peer.receive(&packet, |_| unreachable!()).is_err());
        assert!(peer.receive(&vec![0; 4097], |_| unreachable!()).is_err());
        peer.grant.as_mut().unwrap().deadline = Instant::now();
        assert_eq!(peer.expired(), Some(ticket));
        assert!(peer.accept(ticket, [2; 32], |_| unreachable!()).is_err());
    }
}
