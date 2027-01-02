//! Transport-independent two-member rooms. The caller supplies the device
//! authenticated by its channel. No wire field can select the sender.
#![forbid(unsafe_code)]

pub mod catch_up;
pub mod community;
pub mod group_status;
pub mod voice;

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const VERSION: u8 = 1;
/// Normal events in flight per sender, plus one reserved slot for Leave.
pub const WINDOW: usize = 64;
pub const MAX_FRAME: usize = 16 * 1024;
/// Normal events per sender over the room lifetime. Leave may use MAX_EVENTS + 1.
pub const MAX_EVENTS: u64 = 16_384;

macro_rules! identifier {
    ($name:ident, $n:literal) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub struct $name(pub [u8; $n]);
    };
}
identifier!(IdentityId, 32);
identifier!(DeviceId, 32);
identifier!(RoomId, 16);
identifier!(AppId, 32);
identifier!(InstanceId, 16);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemberId(pub RoomId, pub DeviceId);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventId(pub MemberId, pub u64);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MessageId(pub EventId);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unauthorized,
    Version,
    Invalid,
    Full,
    Incomplete,
    Closed,
}

/// These commands come from distinct host entry points. App operations require
/// a separate grant check by the host at dispatch and delivery.
pub enum Action {
    Message(String),
    Leave,
    Rename(String),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub app: AppId,
    pub instance: InstanceId,
    pub data: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    Text(String),
    Left,
    Title(String),
    App(Operation),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    version: u8,
    room: RoomId,
    body: Body,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Body {
    Event { seq: u64, change: Change },
    Ack(u64),
    Missing(u64),
}

pub enum Effect {
    Applied(EventId, Change),
    Acknowledged(std::ops::RangeInclusive<u64>),
    Duplicate,
    Gap,
    Replay,
}

pub struct Received {
    pub effect: Effect,
    pub replies: Vec<Vec<u8>>,
}

pub fn printable(value: &str, limit: usize) -> bool {
    value.len() <= limit
        && !value.trim().is_empty()
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Change {
    fn check(&self, owner: bool) -> Result<(), Error> {
        match self {
            Self::Text(s) if printable(s, 4096) => Ok(()),
            Self::Title(_) if !owner => Err(Error::Unauthorized),
            Self::Title(s) if printable(s, 80) => Ok(()),
            Self::App(op) if (1..=2048).contains(&op.data.len()) => Ok(()),
            Self::Left => Ok(()),
            _ => Err(Error::Invalid),
        }
    }
}

#[derive(PartialEq, Eq)]
enum State {
    Open,
    LeftLocally,
    LeftRemotely,
}

/// Exactly one pinned peer. Membership is established outside the data
/// stream. Leave closes this room permanently; admission needs a new room.
pub struct Room {
    local: MemberId,
    peer: MemberId,
    creator: bool,
    state: State,
    sent: u64,
    acked: u64,
    received: u64,
    pending: VecDeque<Vec<u8>>,
}

impl Room {
    pub fn open(id: RoomId, local: DeviceId, peer: DeviceId, creator: bool) -> Result<Self, Error> {
        if local == peer {
            return Err(Error::Unauthorized);
        }
        Ok(Self {
            local: MemberId(id, local),
            peer: MemberId(id, peer),
            creator,
            state: State::Open,
            sent: 0,
            acked: 0,
            received: 0,
            pending: VecDeque::new(),
        })
    }

    pub fn members(&self) -> Option<[MemberId; 2]> {
        (self.state == State::Open).then_some([self.local, self.peer])
    }

    /// Includes a pending Leave, so this can reach WINDOW + 1.
    pub fn unacknowledged(&self) -> usize {
        self.pending.len()
    }

    pub fn local(&mut self, action: Action) -> Result<(EventId, Vec<u8>), Error> {
        self.queue(match action {
            Action::Message(text) => Change::Text(text),
            Action::Leave => Change::Left,
            Action::Rename(title) => Change::Title(title),
        })
    }

    pub fn application(&mut self, op: Operation) -> Result<(EventId, Vec<u8>), Error> {
        self.queue(Change::App(op))
    }

    fn encode(&self, body: Body) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(&Frame {
            version: VERSION,
            room: self.local.0,
            body,
        })
        .map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        Ok(bytes)
    }

    fn queue(&mut self, change: Change) -> Result<(EventId, Vec<u8>), Error> {
        if self.state != State::Open {
            return Err(Error::Closed);
        }
        let closing = matches!(change, Change::Left);
        if !closing && (self.pending.len() >= WINDOW || self.sent >= MAX_EVENTS) {
            return Err(Error::Full);
        }
        change.check(self.creator)?;
        let seq = self.sent + 1;
        let bytes = self.encode(Body::Event { seq, change })?;
        self.pending.push_back(bytes.clone());
        self.sent = seq;
        if closing {
            self.state = State::LeftLocally;
        }
        Ok((EventId(self.local, seq), bytes))
    }

    /// A receipt means applied by the remote reducer, never read by a person.
    /// Retry the oldest pending event. After leaving, retry Leave itself so
    /// the peer can repeat its final receipt or request the missing prefix.
    pub fn retry(&self) -> Option<&[u8]> {
        match self.state {
            State::Open => self.pending.front(),
            State::LeftLocally => self.pending.back(),
            State::LeftRemotely => None,
        }
        .map(Vec::as_slice)
    }

    pub fn receive(&mut self, source: DeviceId, bytes: &[u8]) -> Result<Received, Error> {
        if source != self.peer.1 {
            return Err(Error::Unauthorized);
        }
        if bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let frame: Frame = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if frame.version != VERSION {
            return Err(Error::Version);
        }
        if frame.room != self.peer.0 {
            return Err(Error::Unauthorized);
        }
        // Membership ends immediately. Only finish delivery of our own Leave
        // or replace a lost receipt for the peer's already-applied Leave.
        match (&self.state, &frame.body) {
            (State::Open, _) | (State::LeftLocally, Body::Ack(_) | Body::Missing(_)) => {}
            (
                State::LeftRemotely,
                Body::Event {
                    seq,
                    change: Change::Left,
                },
            ) if *seq == self.received => {}
            _ => return Err(Error::Closed),
        }
        let mut replies = Vec::new();
        let effect = match frame.body {
            Body::Ack(n) if n != 0 && n <= self.sent => {
                if n <= self.acked {
                    Effect::Duplicate
                } else {
                    let start = self.acked + 1;
                    self.pending.drain(..(n - self.acked) as usize);
                    self.acked = n;
                    Effect::Acknowledged(start..=n)
                }
            }
            Body::Missing(n) if n > self.acked && n <= self.sent => {
                replies.extend(
                    self.pending
                        .iter()
                        .skip((n - self.acked - 1) as usize)
                        .cloned(),
                );
                Effect::Replay
            }
            Body::Missing(_) => return Err(Error::Incomplete),
            Body::Event { seq, change } => {
                let closing = matches!(change, Change::Left);
                let extra = u64::from(closing);
                if seq == 0 || seq > MAX_EVENTS + extra {
                    return Err(Error::Invalid);
                }
                change.check(!self.creator)?;
                if seq <= self.received {
                    replies.push(self.encode(Body::Ack(self.received))?);
                    Effect::Duplicate
                } else if seq > self.received + WINDOW as u64 + extra {
                    return Err(Error::Incomplete);
                } else if seq != self.received + 1 {
                    replies.push(self.encode(Body::Missing(self.received + 1))?);
                    Effect::Gap
                } else {
                    replies.push(self.encode(Body::Ack(seq))?);
                    self.received = seq;
                    if closing {
                        self.state = State::LeftRemotely;
                    }
                    Effect::Applied(EventId(self.peer, seq), change)
                }
            }
            _ => return Err(Error::Invalid),
        };
        Ok(Received { effect, replies })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: DeviceId = DeviceId([1; 32]);
    const B: DeviceId = DeviceId([2; 32]);
    const ID: RoomId = RoomId([8; 16]);

    fn pair() -> (Room, Room) {
        (
            Room::open(ID, A, B, true).unwrap(),
            Room::open(ID, B, A, false).unwrap(),
        )
    }
    fn send(r: &mut Room) -> Vec<u8> {
        r.local(Action::Message("/join #private".into())).unwrap().1
    }
    #[test]
    fn memory_link_reorders_drops_and_duplicates() {
        let (mut a, mut b) = pair();
        let first = send(&mut a);
        let second = send(&mut a);
        let gap = b.receive(A, &second).unwrap();
        assert!(matches!(gap.effect, Effect::Gap));
        let replay = a.receive(B, &gap.replies[0]).unwrap();
        assert_eq!(replay.replies, [first, second.clone()]);
        for event in replay.replies {
            assert!(matches!(b.receive(A,&event).unwrap().effect,
                Effect::Applied(_,Change::Text(text)) if text=="/join #private"));
        }
        let repeated = b.receive(A, a.retry().unwrap()).unwrap();
        assert!(matches!(repeated.effect, Effect::Duplicate));
        let ack = &repeated.replies[0];
        assert!(
            matches!(a.receive(B,ack).unwrap().effect,Effect::Acknowledged(ids) if ids==(1..=2))
        );
        assert!(matches!(
            a.receive(B, ack).unwrap().effect,
            Effect::Duplicate
        ));
        assert_eq!(a.unacknowledged(), 0);
        assert!(matches!(
            a.receive(B, &gap.replies[0]),
            Err(Error::Incomplete)
        ));
    }
    #[test]
    fn wrong_room_source_role_version_and_leave() {
        let (mut a, mut b) = pair();
        let data = send(&mut a);
        assert!(matches!(b.receive(B, &data), Err(Error::Unauthorized)));
        let mut frame: Frame = serde_json::from_slice(&data).unwrap();
        frame.room = RoomId([0; 16]);
        assert!(matches!(
            b.receive(A, &serde_json::to_vec(&frame).unwrap()),
            Err(Error::Unauthorized)
        ));
        frame.version += 1;
        assert!(matches!(
            b.receive(A, &serde_json::to_vec(&frame).unwrap()),
            Err(Error::Version)
        ));
        assert!(matches!(
            b.local(Action::Rename("admin".into())),
            Err(Error::Unauthorized)
        ));
        let forgery = b
            .encode(Body::Event {
                seq: 1,
                change: Change::Title("admin".into()),
            })
            .unwrap();
        assert!(matches!(a.receive(B, &forgery), Err(Error::Unauthorized)));
        b.receive(A, &data).unwrap();
        b.receive(A, &a.local(Action::Leave).unwrap().1).unwrap();
        assert!(a.members().is_none() && b.members().is_none());
        assert!(matches!(b.receive(A, &data), Err(Error::Closed)));
    }
    #[test]
    fn leave_at_full_window_replays_in_order_and_recovers_lost_receipts() {
        let (mut a, mut b) = pair();
        let mut events: Vec<_> = (0..WINDOW).map(|_| send(&mut a)).collect();
        let (id, leave) = a.local(Action::Leave).unwrap();
        assert_eq!(id.1, 65);
        assert_eq!(a.unacknowledged(), 65);
        assert!(a.members().is_none());
        assert!(matches!(a.local(Action::Leave), Err(Error::Closed)));
        assert!(matches!(a.receive(B, &send(&mut b)), Err(Error::Closed)));

        for (seq, change) in [(65, Change::Text("extra".into())), (66, Change::Left)] {
            let invalid = a.encode(Body::Event { seq, change }).unwrap();
            assert!(matches!(b.receive(A, &invalid), Err(Error::Incomplete)));
        }
        let gap = b.receive(A, &leave).unwrap();
        assert!(matches!(gap.effect, Effect::Gap));
        assert!(b.members().is_some());
        let replay = a.receive(B, &gap.replies[0]).unwrap();
        events.push(leave.clone());
        assert_eq!(replay.replies, events);
        for event in &replay.replies[..WINDOW] {
            assert!(matches!(
                b.receive(A, event).unwrap().effect,
                Effect::Applied(_, Change::Text(_))
            ));
        }
        let applied = b.receive(A, &leave).unwrap();
        assert!(matches!(applied.effect, Effect::Applied(got, Change::Left) if got == id));
        assert!(b.members().is_none());
        assert_eq!(a.retry(), Some(leave.as_slice()));
        let repeated = b.receive(A, a.retry().unwrap()).unwrap();
        assert!(matches!(repeated.effect, Effect::Duplicate));
        assert_eq!(repeated.replies, applied.replies);
        let ack = &repeated.replies[0];
        assert!(matches!(
            a.receive(B, ack).unwrap().effect,
            Effect::Acknowledged(ids) if ids == (1..=65)
        ));
        assert_eq!(a.unacknowledged(), 0);
        assert!(a.retry().is_none());
        assert!(matches!(
            a.receive(B, ack).unwrap().effect,
            Effect::Duplicate
        ));
    }
    #[test]
    fn only_leave_can_follow_the_lifetime_limit() {
        let (mut a, mut b) = pair();
        for _ in 0..16_384 {
            let received = b.receive(A, &send(&mut a)).unwrap();
            a.receive(B, &received.replies[0]).unwrap();
        }
        assert_eq!(a.unacknowledged(), 0);
        assert!(matches!(
            a.local(Action::Message("extra".into())),
            Err(Error::Full)
        ));
        for (seq, change) in [
            (16_385, Change::Text("extra".into())),
            (16_386, Change::Left),
        ] {
            let invalid = a.encode(Body::Event { seq, change }).unwrap();
            assert!(matches!(b.receive(A, &invalid), Err(Error::Invalid)));
        }
        let (id, leave) = a.local(Action::Leave).unwrap();
        assert_eq!(id.1, 16_385);
        let applied = b.receive(A, &leave).unwrap();
        assert!(matches!(applied.effect, Effect::Applied(got, Change::Left) if got == id));
        assert!(matches!(
            a.receive(B, &applied.replies[0]).unwrap().effect,
            Effect::Acknowledged(ids) if ids == (16_385..=16_385)
        ));
        assert_eq!(a.unacknowledged(), 0);
    }
    #[test]
    fn leave_at_both_limits_survives_partial_acknowledgement() {
        let (mut a, mut b) = pair();
        let prefix = MAX_EVENTS - WINDOW as u64;
        for _ in 0..prefix {
            let received = b.receive(A, &send(&mut a)).unwrap();
            a.receive(B, &received.replies[0]).unwrap();
        }
        let pending: Vec<_> = (0..WINDOW).map(|_| send(&mut a)).collect();
        let (_, leave) = a.local(Action::Leave).unwrap();
        assert_eq!(a.unacknowledged(), WINDOW + 1);
        for event in pending {
            let received = b.receive(A, &event).unwrap();
            a.receive(B, &received.replies[0]).unwrap();
        }
        assert_eq!(a.unacknowledged(), 1);
        assert_eq!(a.retry(), Some(leave.as_slice()));
        let received = b.receive(A, &leave).unwrap();
        assert!(matches!(
            a.receive(B, &received.replies[0]).unwrap().effect,
            Effect::Acknowledged(ids) if ids == (MAX_EVENTS + 1..=MAX_EVENTS + 1)
        ));
        assert!(a.retry().is_none());
    }
    #[test]
    fn bounds_and_invalid_receipts_do_not_advance_state() {
        let (mut a, b) = pair();
        for text in ["", "  ", "line\nbreak", "\u{202e}admin"] {
            assert!(matches!(
                a.local(Action::Message(text.into())),
                Err(Error::Invalid)
            ));
        }
        for _ in 0..WINDOW {
            send(&mut a);
        }
        let fake = b.encode(Body::Ack(u64::MAX)).unwrap();
        assert!(matches!(a.receive(B, &fake), Err(Error::Invalid)));
        assert_eq!(a.unacknowledged(), WINDOW);
        assert!(matches!(
            a.local(Action::Message("extra".into())),
            Err(Error::Full)
        ));
        assert!(matches!(
            a.receive(B, &vec![0; MAX_FRAME + 1]),
            Err(Error::Full)
        ));
    }
}
