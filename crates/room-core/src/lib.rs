//! Transport-independent two-member rooms. The caller supplies the device
//! authenticated by its channel. No wire field can select the sender.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const VERSION: u8 = 1;
pub const WINDOW: usize = 64;
pub const MAX_FRAME: usize = 16 * 1024;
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

/// Exactly one pinned peer. Membership is established outside the data
/// stream. Leave closes this room permanently; admission needs a new room.
pub struct Room {
    local: MemberId,
    peer: MemberId,
    creator: bool,
    closed: bool,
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
            closed: false,
            sent: 0,
            acked: 0,
            received: 0,
            pending: VecDeque::new(),
        })
    }

    pub fn members(&self) -> Option<[MemberId; 2]> {
        (!self.closed).then_some([self.local, self.peer])
    }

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
        if self.closed {
            return Err(Error::Closed);
        }
        if self.pending.len() >= WINDOW || self.sent >= MAX_EVENTS {
            return Err(Error::Full);
        }
        change.check(self.creator)?;
        let closing = matches!(change, Change::Left);
        let seq = self.sent + 1;
        let bytes = self.encode(Body::Event { seq, change })?;
        self.pending.push_back(bytes.clone());
        self.sent = seq;
        self.closed = closing;
        Ok((EventId(self.local, seq), bytes))
    }

    /// A receipt means applied by the remote reducer, never read by a person.
    /// Retrying sends the identical bytes and does not allocate another id.
    pub fn retry(&self) -> Option<&[u8]> {
        (!self.closed)
            .then(|| self.pending.front().map(Vec::as_slice))
            .flatten()
    }

    pub fn receive(&mut self, source: DeviceId, bytes: &[u8]) -> Result<Received, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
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
            Body::Event { seq, change } if (1..=MAX_EVENTS).contains(&seq) => {
                change.check(!self.creator)?;
                if seq <= self.received {
                    replies.push(self.encode(Body::Ack(self.received))?);
                    Effect::Duplicate
                } else if seq > self.received + WINDOW as u64 {
                    return Err(Error::Incomplete);
                } else if seq != self.received + 1 {
                    replies.push(self.encode(Body::Missing(self.received + 1))?);
                    Effect::Gap
                } else {
                    replies.push(self.encode(Body::Ack(seq))?);
                    self.received = seq;
                    self.closed = matches!(change, Change::Left);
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
