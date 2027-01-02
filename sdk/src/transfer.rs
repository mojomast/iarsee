//! Host-local, one-shot transfers. The host supplies authenticated grants,
//! resource mapping and committed head independently at review and delivery.
//! Serialize delivery with grant/policy changes. A package signature conveys
//! no permission. Neither a review nor a delivery is a plugin wire object.

use std::sync::{Arc, Weak};

use crate::shared::{
    Error, Grant, Id, Participant, Permission, Replica, SharedApp, Status,
    checklist::{CHECKLIST_SIZE, Checklist},
    pixel_board::{BOARD_SIDE, PixelBoard},
    poll::Poll,
    sequencer::{ROWS, STEPS, Sequencer},
};

pub const DASHBOARD: &str = "example.dashboard/1";
pub const GAME: &str = "example.game/1";
pub const PATTERN_VIEWER: &str = "example.pattern-viewer/1";
pub const LEADERBOARD: &str = "example.leaderboard/1";
pub const TASK_WIDGET: &str = "example.task-widget/1";

/// Single-player fixture. The host validates gameplay before committing each
/// point. The first scorer owns this run; no operation sets an arbitrary total.
#[derive(Clone, Default)]
pub struct GameScore {
    player: Option<Participant>,
    points: u32,
}

impl SharedApp for GameScore {
    const PACKAGE: &'static str = GAME;
    type Operation = ();

    fn transition(&self, author: Participant, _: &()) -> Result<Self, Error> {
        if self.player.is_some_and(|player| player != author) {
            return Err(Error::Unauthorized);
        }
        Ok(Self {
            player: Some(author),
            points: self.points.checked_add(1).ok_or(Error::Capacity)?,
        })
    }
}

/// Both grants include room, package, instance, pseudonym and generation.
/// `resource` names the host's source resource within the producer instance.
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
    Pattern(&'a Replica<Sequencer>),
    Score(&'a Replica<GameScore>),
    Tasks(&'a Replica<Checklist>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Payload {
    Tally {
        morning: u8,
        afternoon: u8,
    },
    Sprite(Box<[[u8; BOARD_SIDE]; BOARD_SIDE]>),
    /// Inert cells only, with no timing or playback instructions.
    Pattern(Box<[[bool; STEPS]; ROWS]>),
    Score(u32),
    TaskCounts {
        open: u8,
        done: u8,
    },
}

impl Payload {
    /// Logical data bytes, excluding host metadata.
    pub fn bytes(&self) -> usize {
        match self {
            Self::Tally { .. } | Self::TaskCounts { .. } => 2,
            Self::Sprite(_) => BOARD_SIDE * BOARD_SIDE,
            Self::Pattern(_) => ROWS * STEPS,
            Self::Score(_) => size_of::<u32>(),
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

fn live<'a, A: SharedApp>(replica: &'a Replica<A>, request: &Request) -> Result<&'a A, Error> {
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
            Source::Pattern(_) => PATTERN_VIEWER,
            Source::Score(_) => LEADERBOARD,
            Source::Tasks(_) => TASK_WIDGET,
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
            Source::Pattern(replica) => {
                let pattern = live(replica, &request)?;
                let mut cells = Box::new([[false; STEPS]; ROWS]);
                for (row, steps) in cells.iter_mut().enumerate() {
                    for (step, cell) in steps.iter_mut().enumerate() {
                        *cell = pattern
                            .cell(row as u8, step as u8)
                            .ok_or(Error::InvalidOperation)?;
                    }
                }
                Payload::Pattern(cells)
            }
            Source::Score(replica) => {
                let score = live(replica, &request)?;
                if score.player != Some(request.producer.participant) {
                    return Err(Error::Unauthorized);
                }
                Payload::Score(score.points)
            }
            Source::Tasks(replica) => {
                let tasks = live(replica, &request)?;
                let (mut open, mut done) = (0, 0);
                for slot in 0..CHECKLIST_SIZE {
                    match tasks.item(slot as u8) {
                        Some((_, true)) => done += 1,
                        Some((_, false)) => open += 1,
                        None => {}
                    }
                }
                Payload::TaskCounts { open, done }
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

// Only the issuing registry owns the allocation. Weak lookups prevent address
// reuse without extending consent beyond withdrawal or registry replacement.
#[derive(Debug)]
pub(crate) struct Consent {
    target: Request,
    direction: Direction,
    generation: Arc<()>,
}

impl Consent {
    pub(crate) fn issue(direction: Direction, target: Request) -> Self {
        Self {
            target,
            direction,
            generation: Arc::new(()),
        }
    }

    fn matches(&self, request: &Request, direction: Direction) -> bool {
        self.target.producer == request.producer
            && self.target.consumer == request.consumer
            && self.target.resource == request.resource
            && self.direction == direction
    }
}

/// Host-owned ledger, initially empty. Holds at most 256 directional grants.
/// Consent follows the resource across revisions; each approval binds one revision.
#[derive(Default)]
pub struct Policy {
    grants: Vec<Consent>,
}

impl Policy {
    const LIMIT: usize = 256;

    /// Record an explicit decision for these exact application grants.
    /// Setting `true` again renews consent and invalidates outstanding reviews.
    pub fn set(
        &mut self,
        request: &Request,
        direction: Direction,
        allowed: bool,
    ) -> Result<(), Error> {
        let index = self
            .grants
            .iter()
            .position(|g| g.matches(request, direction));
        if let Some(index) = index {
            if allowed {
                self.grants[index] = Consent::issue(direction, *request);
            } else {
                self.grants.swap_remove(index);
            }
        } else if allowed {
            if self.grants.len() >= Self::LIMIT {
                return Err(Error::Capacity);
            }
            self.grants.push(Consent::issue(direction, *request));
        }
        Ok(())
    }

    fn lookup(&self, request: &Request) -> PolicyAccess {
        let lookup = |direction| self.grants.iter().find(|g| g.matches(request, direction));
        PolicyAccess::new(lookup(Direction::Export), lookup(Direction::Import))
    }

    /// Capture both generations before exposing a preview to the trusted UI.
    pub fn prepare(
        &self,
        request: Request,
        source: Source<'_>,
        quota: &Quota,
    ) -> Result<PolicyReview, Error> {
        let access = self.lookup(&request);
        if !access.live(Direction::Export) || !access.live(Direction::Import) {
            return Err(Error::Unauthorized);
        }
        access.prepare(request, source, quota)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PolicyAccess {
    export: Weak<()>,
    import: Weak<()>,
}

impl PolicyAccess {
    fn new(export: Option<&Consent>, import: Option<&Consent>) -> Self {
        let weak = |grant: Option<&Consent>| {
            grant
                .map(|g| Arc::downgrade(&g.generation))
                .unwrap_or_default()
        };
        Self {
            export: weak(export),
            import: weak(import),
        }
    }

    /// Host registry entries are narrower than resource policy: they also
    /// require explicit consent for this exact committed revision.
    pub(crate) fn exact(
        mapped: Request,
        export: Option<&Consent>,
        import: Option<&Consent>,
    ) -> Self {
        Self::new(
            export.filter(|g| g.direction == Direction::Export && g.target == mapped),
            import.filter(|g| g.direction == Direction::Import && g.target == mapped),
        )
    }

    fn live(&self, direction: Direction) -> bool {
        match direction {
            Direction::Export => self.export.strong_count() != 0,
            Direction::Import => self.import.strong_count() != 0,
        }
    }

    fn unchanged(&self, previous: &Self, side: Direction) -> bool {
        let same = match side {
            Direction::Export => self.export.ptr_eq(&previous.export),
            Direction::Import => self.import.ptr_eq(&previous.import),
        };
        same && self.live(side)
    }

    pub(crate) fn authorizes(&self, previous: &Self) -> bool {
        self.unchanged(previous, Direction::Export) && self.unchanged(previous, Direction::Import)
    }

    pub(crate) fn prepare(
        &self,
        request: Request,
        source: Source<'_>,
        quota: &Quota,
    ) -> Result<PolicyReview, Error> {
        let review = Review::prepare(request, source, quota, |side, _| self.live(side))?;
        Ok(PolicyReview {
            review,
            access: self.clone(),
        })
    }
}

/// A one-shot review bound to the issuing ledger's bilateral consent.
pub struct PolicyReview {
    review: Review,
    access: PolicyAccess,
}

impl PolicyReview {
    pub fn preview(&self) -> (&Request, &Payload) {
        self.review.preview()
    }

    /// Call only on explicit user confirmation. Drop to cancel.
    pub fn approve(self) -> PolicyApproval {
        PolicyApproval(self)
    }
}

pub struct PolicyApproval(PolicyReview);

impl PolicyApproval {
    /// Consume even on denial. Supply current authenticated grants and source.
    pub fn deliver(
        self,
        current: Request,
        source: Source<'_>,
        quota: &mut Quota,
        policy: &Policy,
    ) -> Result<Payload, Error> {
        self.deliver_checked(current, source, quota, &policy.lookup(&current))
    }

    pub(crate) fn deliver_checked(
        self,
        current: Request,
        source: Source<'_>,
        quota: &mut Quota,
        access: &PolicyAccess,
    ) -> Result<Payload, Error> {
        let PolicyReview {
            review,
            access: reviewed,
        } = self.0;
        review.approve().deliver(current, source, quota, |side, _| {
            access.unchanged(&reviewed, side)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{
        Scope, VERSION, checklist::Item, pixel_board::Pixel, poll::Choice, sequencer::SetCell,
    };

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

    fn bilateral(request: &Request) -> Policy {
        let mut policy = Policy::default();
        for side in [Direction::Export, Direction::Import] {
            policy.set(request, side, true).unwrap();
        }
        policy
    }

    #[test]
    fn policy_renewal_or_regrant_requires_a_new_preview_on_either_side() {
        let (request, game) = setup::<GameScore>(LEADERBOARD, ());
        let source = Source::Score(&game);
        for side in [Direction::Export, Direction::Import] {
            let mut quota = Quota::new(1, 4);
            let mut policy = bilateral(&request);
            let pending = policy.prepare(request, source, &quota).unwrap();
            let approved = policy.prepare(request, source, &quota).unwrap().approve();
            policy.set(&request, side, false).unwrap();
            assert!(matches!(
                policy.prepare(request, source, &quota),
                Err(Error::Unauthorized)
            ));
            assert_eq!(
                approved.deliver(request, source, &mut quota, &policy),
                Err(Error::Unauthorized)
            );
            policy.set(&request, side, true).unwrap();
            assert_eq!(
                pending
                    .approve()
                    .deliver(request, source, &mut quota, &policy),
                Err(Error::Unauthorized)
            );

            let renewed = policy.prepare(request, source, &quota).unwrap().approve();
            policy.set(&request, side, true).unwrap();
            assert_eq!(
                renewed.deliver(request, source, &mut quota, &policy),
                Err(Error::Unauthorized)
            );
            assert_eq!((quota.transfers, quota.bytes), (1, 4));
            let fresh = policy.prepare(request, source, &quota).unwrap();
            assert_eq!(fresh.preview(), (&request, &Payload::Score(1)));
            let waiting = policy.prepare(request, source, &quota).unwrap().approve();
            assert_eq!(
                fresh
                    .approve()
                    .deliver(request, source, &mut quota, &policy),
                Ok(Payload::Score(1))
            );
            assert_eq!(
                waiting.deliver(request, source, &mut quota, &policy),
                Err(Error::Capacity)
            );
            assert_eq!((quota.transfers, quota.bytes), (0, 0));
        }
    }

    #[test]
    fn policy_replacement_cannot_recreate_consent() {
        let (request, poll) = setup::<Poll>(DASHBOARD, None);
        let source = Source::Poll(&poll);
        let mut quota = Quota::new(1, 2);
        let approved = bilateral(&request)
            .prepare(request, source, &quota)
            .unwrap()
            .approve();
        let replacement = bilateral(&request);
        assert_eq!(
            approved.deliver(request, source, &mut quota, &replacement),
            Err(Error::Unauthorized)
        );
        assert_eq!((quota.transfers, quota.bytes), (1, 2));
    }

    #[test]
    fn policy_grants_are_exact_and_unrelated_changes_leave_approval_live() {
        let (request, poll) = setup::<Poll>(DASHBOARD, None);
        let source = Source::Poll(&poll);
        let mut quota = Quota::new(1, 2);
        let mut policy = Policy::default();
        assert!(matches!(
            policy.prepare(request, source, &quota),
            Err(Error::Unauthorized)
        ));
        policy.set(&request, Direction::Import, true).unwrap();
        assert!(matches!(
            policy.prepare(request, source, &quota),
            Err(Error::Unauthorized)
        ));
        policy.set(&request, Direction::Export, true).unwrap();
        let approved = policy.prepare(request, source, &quota).unwrap().approve();
        let changes: &[fn(&mut Request)] = &[
            |r| r.producer.generation += 1,
            |r| r.consumer.generation += 1,
            |r| r.consumer.participant.pseudonym[0] += 1,
            |r| r.resource[0] += 1,
        ];
        for change in changes {
            let mut other = request;
            change(&mut other);
            policy.set(&other, Direction::Export, true).unwrap();
            assert!(matches!(
                policy.prepare(other, source, &quota),
                Err(Error::Unauthorized)
            ));
        }
        approved
            .deliver(request, source, &mut quota, &policy)
            .unwrap();
    }

    #[test]
    fn policy_at_capacity_still_allows_renewal_and_withdrawal() {
        let (mut request, _) = setup::<Poll>(DASHBOARD, None);
        let mut policy = Policy::default();
        for id in 0..Policy::LIMIT {
            request.resource[..8].copy_from_slice(&(id as u64).to_le_bytes());
            policy.set(&request, Direction::Export, true).unwrap();
        }
        assert_eq!(
            policy.set(&request, Direction::Import, true),
            Err(Error::Capacity)
        );
        policy.set(&request, Direction::Export, true).unwrap();
        policy.set(&request, Direction::Export, false).unwrap();
        policy.set(&request, Direction::Import, true).unwrap();
    }

    #[test]
    fn only_counts_leave_poll_and_pending_reviews_share_quota() {
        let (request, poll) = setup::<Poll>(DASHBOARD, Some(Choice::Morning));
        let source = Source::Poll(&poll);
        check_route(
            request,
            source,
            Payload::Tally {
                morning: 1,
                afternoon: 0,
            },
            2,
        );
        for mut quota in [Quota::new(1, 4), Quota::new(2, 2)] {
            let review = Review::prepare(request, source, &quota, allow).unwrap();
            let pending = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            review
                .approve()
                .deliver(request, source, &mut quota, allow)
                .unwrap();
            let remaining = (quota.transfers, quota.bytes);
            assert_eq!(
                pending.deliver(request, source, &mut quota, allow),
                Err(Error::Capacity)
            );
            assert_eq!((quota.transfers, quota.bytes), remaining);
        }
    }

    #[test]
    fn matching_provenance_cannot_substitute_a_different_tally_after_review() {
        let (request, original) = setup::<Poll>(DASHBOARD, Some(Choice::Morning));
        let (same_request, replacement) = setup::<Poll>(DASHBOARD, Some(Choice::Afternoon));
        assert_eq!(request, same_request);
        let mut quota = Quota::new(1, 2);
        let review = Review::prepare(request, Source::Poll(&original), &quota, allow).unwrap();
        assert_eq!(
            review.preview().1,
            &Payload::Tally {
                morning: 1,
                afternoon: 0
            }
        );
        assert_eq!(
            review
                .approve()
                .deliver(same_request, Source::Poll(&replacement), &mut quota, allow),
            Err(Error::InvalidRevision)
        );
        assert_eq!((quota.transfers, quota.bytes), (1, 2));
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
        let mut rows = [[0; BOARD_SIDE]; BOARD_SIDE];
        rows[3][2] = 15;
        check_route(
            request,
            Source::Sprite(&board),
            Payload::Sprite(Box::new(rows)),
            256,
        );
    }

    #[test]
    fn pattern_is_an_inert_grid_for_the_viewer_only() {
        let (request, pattern) = setup::<Sequencer>(
            PATTERN_VIEWER,
            SetCell {
                row: 7,
                step: 15,
                active: true,
            },
        );
        let mut cells = Box::new([[false; STEPS]; ROWS]);
        cells[7][15] = true;
        check_route(
            request,
            Source::Pattern(&pattern),
            Payload::Pattern(cells),
            128,
        );
    }

    #[test]
    fn only_the_player_can_export_the_committed_score() {
        let (request, game) = setup::<GameScore>(LEADERBOARD, ());
        check_route(request, Source::Score(&game), Payload::Score(1), 4);

        let mut spectator = request.producer;
        spectator.participant.pseudonym = [99; 32];
        let mut other = Replica::<GameScore>::open(VERSION, spectator, 0).unwrap();
        let producer = request.producer;
        other
            .receive(
                1,
                &game.propose(()).unwrap(),
                producer.participant,
                producer,
            )
            .unwrap();
        assert_eq!(other.propose(()), Err(Error::Unauthorized));
        assert!(matches!(
            Review::prepare(
                Request {
                    producer: spectator,
                    ..request
                },
                Source::Score(&other),
                &Quota::new(1, 4),
                allow
            ),
            Err(Error::Unauthorized)
        ));
    }

    #[test]
    fn task_review_and_delivery_disclose_only_counts() {
        for (slot, label) in [(0, "private appointment"), (30, "confidential draft")] {
            let (mut request, mut tasks) = setup::<Checklist>(
                TASK_WIDGET,
                Item {
                    slot,
                    label: label.into(),
                    done: false,
                },
            );
            let effect = tasks
                .propose(Item {
                    slot: 31,
                    label: "another task".into(),
                    done: true,
                })
                .unwrap();
            let producer = request.producer;
            tasks
                .receive(2, &effect, producer.participant, producer)
                .unwrap();
            request.revision = 2;
            check_route(
                request,
                Source::Tasks(&tasks),
                Payload::TaskCounts { open: 1, done: 1 },
                2,
            );
        }
    }

    fn check_route(request: Request, source: Source<'_>, expected: Payload, bytes: usize) {
        use Direction::{Export, Import};

        let mut quota = Quota::new(1, bytes);
        let destination = request.consumer.participant.scope.package;
        let wrong = Request {
            consumer: grant(
                if destination == DASHBOARD {
                    GAME
                } else {
                    DASHBOARD
                },
                3,
            ),
            ..request
        };
        assert!(matches!(
            Review::prepare(wrong, source, &quota, allow),
            Err(Error::WrongScope)
        ));
        assert!(matches!(
            Review::prepare(request, source, &Quota::new(1, bytes - 1), allow),
            Err(Error::Capacity)
        ));
        for side in [Export, Import] {
            let mut current = request;
            match side {
                Export => current.producer.generation += 1,
                Import => current.consumer.generation += 1,
            }
            let approved = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            assert_eq!(
                approved.deliver(current, source, &mut quota, allow),
                Err(Error::Unauthorized),
                "{destination}: stale {side:?} grant"
            );
            assert_eq!((quota.transfers, quota.bytes), (1, bytes));

            // Keep both grants current and withdraw only this policy decision.
            let approved = Review::prepare(request, source, &quota, allow)
                .unwrap()
                .approve();
            assert_eq!(
                approved.deliver(request, source, &mut quota, |direction, _| direction
                    != side),
                Err(Error::Unauthorized),
                "{destination}: revoked {side:?} policy"
            );
            assert_eq!((quota.transfers, quota.bytes), (1, bytes));
        }

        let mut decisions = Vec::new();
        let mut policy = |direction, target: &Request| {
            decisions.push(direction);
            target == &request
        };
        let review = Review::prepare(request, source, &quota, &mut policy).unwrap();
        assert_eq!(review.preview(), (&request, &expected));
        assert_eq!(
            review
                .approve()
                .deliver(request, source, &mut quota, policy),
            Ok(expected)
        );
        assert_eq!(decisions, [Export, Import, Export, Import]);
        assert_eq!((quota.transfers, quota.bytes), (0, 0));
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
