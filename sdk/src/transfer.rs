//! Host-local, one-shot transfers. The host supplies authenticated grants,
//! resource mapping and committed head independently at review and delivery.
//! Serialize delivery with grant/policy changes. A package signature conveys
//! no permission. Neither a review nor a delivery is a plugin wire object.

use crate::shared::{
    Error, Grant, Id, Permission, Replica, Status,
    pixel_board::{BOARD_SIDE, PixelBoard},
    poll::Poll,
};

pub const DASHBOARD: &str = "example.dashboard/1";
pub const GAME: &str = "example.game/1";

/// Both grants include room, package, instance, pseudonym and generation.
/// `resource` names the host's poll or sprite within the producer instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub producer: Grant,
    pub consumer: Grant,
    pub resource: Id,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Export,
    Import,
}

/// Only original live replicas can supply data. A delivered value cannot
/// be used as a source or carry a grant to another app.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    Poll(&'a Replica<Poll>),
    Sprite(&'a Replica<PixelBoard>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Payload {
    Tally { morning: u8, afternoon: u8 },
    Sprite(Box<[[u8; BOARD_SIDE]; BOARD_SIDE]>),
}

impl Payload {
    /// Logical data bytes, excluding host metadata.
    pub fn bytes(&self) -> usize {
        match self {
            Self::Tally { .. } => 2,
            Self::Sprite(_) => BOARD_SIDE * BOARD_SIDE,
        }
    }
}

/// Host-owned budget for a policy window. Share across attempts; only
/// successful deliveries charge it. Each review holds one fixed-size value.
pub struct Quota {
    transfers: usize,
    bytes: usize,
}

impl Quota {
    pub fn new(transfers: usize, bytes: usize) -> Self {
        Self { transfers, bytes }
    }

    fn check(&self, bytes: usize) -> Result<(), Error> {
        if self.transfers == 0 || self.bytes < bytes {
            return Err(Error::Capacity);
        }
        Ok(())
    }
}

fn live<'a, A: crate::shared::SharedApp>(
    replica: &'a Replica<A>,
    request: &Request,
) -> Result<&'a A, Error> {
    if replica.participant() != request.producer.participant {
        return Err(Error::WrongScope);
    }
    match replica.status() {
        Status::Live => {}
        Status::Disconnected => return Err(Error::Disconnected),
        Status::CatchingUp(_) => return Err(Error::CatchingUp),
        Status::Revoked => return Err(Error::Revoked),
    }
    if request.revision == 0 || request.revision != replica.revision() {
        return Err(Error::InvalidRevision);
    }
    // The public replica API exposes the local writer generation on snapshots.
    if replica.snapshot()?.generation() != request.producer.generation {
        return Err(Error::StaleGrant);
    }
    replica.state()
}

/// Private fields prevent substitutions after the host renders the review.
pub struct Review {
    request: Request,
    payload: Payload,
}

impl Review {
    /// `allows` must independently authorize this exact export and import,
    /// including the resource and revision, beyond ordinary app write access.
    pub fn prepare(
        request: Request,
        source: Source<'_>,
        quota: &Quota,
        mut allows: impl FnMut(Direction, &Request) -> bool,
    ) -> Result<Self, Error> {
        let from = request.producer.participant.scope;
        let to = request.consumer.participant.scope;
        let destination = match source {
            Source::Poll(_) => DASHBOARD,
            Source::Sprite(_) => GAME,
        };
        if from.room != to.room || from.instance == to.instance || to.package != destination {
            return Err(Error::WrongScope);
        }
        for grant in [request.producer, request.consumer] {
            if grant.permission != Permission::Write || grant.generation == 0 {
                return Err(Error::Unauthorized);
            }
        }
        if !allows(Direction::Export, &request) || !allows(Direction::Import, &request) {
            return Err(Error::Unauthorized);
        }
        let payload = match source {
            Source::Poll(replica) => {
                let (morning, afternoon) = live(replica, &request)?.tally();
                Payload::Tally {
                    morning: morning.try_into().map_err(|_| Error::Capacity)?,
                    afternoon: afternoon.try_into().map_err(|_| Error::Capacity)?,
                }
            }
            Source::Sprite(replica) => {
                let board = live(replica, &request)?;
                let mut rows = [[0; BOARD_SIDE]; BOARD_SIDE];
                for (y, row) in rows.iter_mut().enumerate() {
                    for (x, cell) in row.iter_mut().enumerate() {
                        *cell = board
                            .pixel(x as u8, y as u8)
                            .ok_or(Error::InvalidOperation)?;
                    }
                }
                Payload::Sprite(Box::new(rows))
            }
        };
        quota.check(payload.bytes())?;
        Ok(Self { request, payload })
    }

    /// For the trusted review UI only.
    pub fn preview(&self) -> (&Request, &Payload) {
        (&self.request, &self.payload)
    }

    /// Call only on explicit user confirmation. Drop to cancel.
    pub fn approve(self) -> Approved {
        Approved(self)
    }
}

/// Non-cloneable. Every attempt, including denial, consumes the approval.
pub struct Approved(Review);

impl Approved {
    /// Supply fresh host state and policy. Route the result only to the
    /// authenticated `current.consumer`; it contains no forwarding authority.
    pub fn deliver(
        self,
        current: Request,
        source: Source<'_>,
        quota: &mut Quota,
        allows: impl FnMut(Direction, &Request) -> bool,
    ) -> Result<Payload, Error> {
        let reviewed = self.0;
        if current != reviewed.request {
            return Err(Error::Unauthorized);
        }
        let fresh = Review::prepare(current, source, quota, allows)?;
        if fresh.payload != reviewed.payload {
            return Err(Error::InvalidRevision);
        }
        quota.transfers -= 1;
        quota.bytes -= reviewed.payload.bytes();
        Ok(reviewed.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{Participant, Scope, SharedApp, VERSION, pixel_board::Pixel, poll::Choice};

    fn grant(package: &'static str, id: u8) -> Grant {
        Grant {
            participant: Participant {
                scope: Scope {
                    package,
                    room: [1; 32],
                    instance: [id; 32],
                },
                pseudonym: [id + 10; 32],
            },
            generation: 1,
            permission: Permission::Write,
        }
    }

    fn setup<A: SharedApp>(destination: &'static str, op: A::Operation) -> (Request, Replica<A>) {
        let producer = grant(A::PACKAGE, 2);
        let mut replica = Replica::<A>::open(VERSION, producer, 0).unwrap();
        let effect = replica.propose(op).unwrap();
        replica
            .receive(1, &effect, producer.participant, producer)
            .unwrap();
        (
            Request {
                producer,
                consumer: grant(destination, 3),
                resource: [4; 32],
                revision: 1,
            },
            replica,
        )
    }

    fn allow(_: Direction, _: &Request) -> bool {
        true
    }

    #[test]
    fn only_counts_leave_poll_and_pending_reviews_share_quota() {
        let (request, poll) = setup::<Poll>(DASHBOARD, Some(Choice::Morning));
        let source = Source::Poll(&poll);
        for mut quota in [Quota::new(1, 4), Quota::new(2, 2)] {
            let review = Review::prepare(request, source, &quota, allow).unwrap();
            let pending = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            let expected = Payload::Tally {
                morning: 1,
                afternoon: 0,
            };
            assert_eq!(review.preview(), (&request, &expected));
            assert_eq!(
                review.approve().deliver(request, source, &mut quota, allow),
                Ok(expected)
            );
            assert_eq!(
                pending.deliver(request, source, &mut quota, allow),
                Err(Error::Capacity)
            );
        }
    }

    #[test]
    fn sprite_is_bounded_and_game_only() {
        let (request, board) = setup::<PixelBoard>(
            GAME,
            Pixel {
                x: 2,
                y: 3,
                color: 15,
            },
        );
        let source = Source::Sprite(&board);
        let mut quota = Quota::new(1, 256);
        let wrong = Request {
            consumer: grant(DASHBOARD, 3),
            ..request
        };
        assert!(matches!(
            Review::prepare(wrong, source, &quota, allow),
            Err(Error::WrongScope)
        ));
        assert!(matches!(
            Review::prepare(request, source, &Quota::new(1, 255), allow),
            Err(Error::Capacity)
        ));
        let approved = Review::prepare(request, source, &quota, allow)
            .unwrap()
            .approve();
        let mut rows = [[0; BOARD_SIDE]; BOARD_SIDE];
        rows[3][2] = 15;
        assert_eq!(
            approved.deliver(request, source, &mut quota, allow),
            Ok(Payload::Sprite(Box::new(rows)))
        );
    }

    #[test]
    fn both_policies_required_twice_and_denials_do_not_charge() {
        let (request, poll) = setup::<Poll>(DASHBOARD, None);
        let source = Source::Poll(&poll);
        let mut quota = Quota::new(1, 2);
        for denied in [Direction::Export, Direction::Import] {
            let policy = |direction, _: &Request| direction != denied;
            assert!(matches!(
                Review::prepare(request, source, &quota, policy),
                Err(Error::Unauthorized)
            ));
            let approved = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            assert_eq!(
                approved.deliver(request, source, &mut quota, policy),
                Err(Error::Unauthorized)
            );
        }
        assert_eq!((quota.transfers, quota.bytes), (1, 2));
    }

    #[test]
    fn cannot_retarget_regrant_or_forward() {
        let (request, poll) = setup::<Poll>(DASHBOARD, None);
        let source = Source::Poll(&poll);
        let mut quota = Quota::new(1, 2);
        let changes: &[fn(&mut Request)] = &[
            |r| r.producer.participant.pseudonym[0] += 1,
            |r| r.consumer.participant.scope.instance[0] += 1,
            |r| r.consumer.participant.pseudonym[0] += 1,
            |r| r.producer.generation += 1,
            |r| r.consumer.generation += 1,
            |r| r.consumer.permission = Permission::Revoked,
            |r| r.resource[0] += 1,
            |r| r.revision += 1,
        ];
        for change in changes {
            let mut current = request;
            change(&mut current);
            let approved = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            assert_eq!(
                approved.deliver(current, source, &mut quota, allow),
                Err(Error::Unauthorized)
            );
        }
        let mut other_room = request;
        other_room.consumer.participant.scope.room[0] += 1;
        let forwarded = Request {
            producer: request.consumer,
            consumer: grant(DASHBOARD, 5),
            ..request
        };
        for bad in [other_room, forwarded] {
            assert!(matches!(
                Review::prepare(bad, source, &quota, allow),
                Err(Error::WrongScope)
            ));
        }
    }

    #[test]
    fn source_must_still_be_live_at_the_reviewed_revision() {
        let (request, mut poll) = setup::<Poll>(DASHBOARD, None);
        let mut quota = Quota::new(1, 2);
        let approved = Review::prepare(request, Source::Poll(&poll), &quota, allow)
            .unwrap()
            .approve();
        let producer = request.producer;
        let effect = poll.propose(None).unwrap();
        poll.receive(2, &effect, producer.participant, producer)
            .unwrap();
        assert_eq!(
            approved.deliver(request, Source::Poll(&poll), &mut quota, allow),
            Err(Error::InvalidRevision)
        );
        let current = Request {
            revision: 2,
            ..request
        };
        let approved = Review::prepare(current, Source::Poll(&poll), &quota, allow)
            .unwrap()
            .approve();
        poll.revoke();
        assert_eq!(
            approved.deliver(current, Source::Poll(&poll), &mut quota, allow),
            Err(Error::Revoked)
        );
    }
}
