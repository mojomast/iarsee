//! Bounded, in-memory catch-up for one authorized group sender and epoch.
//!
//! The host supplies the trusted committed prefix, inclusive target, verified
//! sources and fresh authorization (`None` on revocation). Serialize these
//! calls with permission changes. Revoke immediately on loss of access and
//! advance the generation on regrant or changes to source authorization.
//! A source can supply history without being its author.
//!
//! Requests are local handles. The host owns scheduling, source verification,
//! event authentication, application and durable storage. Bound the number
//! of concurrent streams at the host. No event bytes are interpreted here.

use crate::{DeviceId, MAX_EVENTS, MAX_FRAME, RoomId};
use std::collections::VecDeque;
use std::sync::Arc;

pub const MAX_SOURCES: usize = 8;
pub const MAX_IN_FLIGHT: usize = 4;
/// Per position, across all sources. Bounds each run to at most
/// `MAX_EVENTS * MAX_ATTEMPTS` single-event requests.
pub const MAX_ATTEMPTS: u8 = 16;
pub const TIMEOUT_MS: u64 = 10_000;
const WINDOW: usize = 8;
/// Each slot reserves space for one full frame, including the oldest gap.
pub const MAX_BUFFERED_BYTES: usize = WINDOW * MAX_FRAME;

/// A current host decision. Generation is nonzero and monotonically increasing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub group: RoomId,
    pub sender: DeviceId,
    pub epoch: u64,
    pub generation: u64,
}

/// Retain the original handle for `respond`. Pointer identity distinguishes
/// retries, concurrent streams and resets even with identical metadata.
pub struct Request {
    pub scope: Scope,
    pub source: DeviceId,
    pub sequence: u64,
    pub deadline_ms: u64,
}

pub enum Response<'a> {
    /// Check the association before buffering. The host must still authenticate
    /// the actual event and its position before committing.
    Event {
        scope: Scope,
        sequence: u64,
        bytes: &'a [u8],
    },
    /// This source lacks this position. Try another verified source.
    Unavailable,
    TransientFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    AuthenticatedAndCommitted,
    /// Keep the same bytes for another attempt at local commit.
    Deferred,
    /// Authentication or application rejected the event. Stop for review.
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    HistoryUnavailable,
    AttemptsExhausted,
    RejectedEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Fetching,
    ReadyToCommit,
    ReviewNeeded(Review),
    Complete,
    Cancelled,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub status: Status,
    pub committed: u64,
    pub target: u64,
    pub requests: u64,
    pub in_flight: usize,
    pub buffered: usize,
    pub buffered_bytes: usize,
    /// Earliest request timeout or retry after polling until `None`.
    pub wake_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidRange,
    InvalidSources,
    Unauthorized,
    Cancelled,
    StaleRequest,
    WrongEvent,
    InvalidSize,
    NotReady,
    ClockOverflow,
}

enum State {
    Pending(u64),
    InFlight(Arc<Request>),
    Held(Arc<Request>, Box<[u8]>),
    Blocked(Review),
}

struct Slot {
    state: State,
    attempts: u8,
    next_source: usize,
    unavailable: [bool; MAX_SOURCES],
}

impl Slot {
    fn retry(&mut self, now_ms: u64, source_count: usize, unavailable: bool) {
        if unavailable {
            self.unavailable[self.next_source] = true;
        }
        if self.unavailable[..source_count].iter().all(|&v| v) {
            self.state = State::Blocked(Review::HistoryUnavailable);
            return;
        }
        if self.attempts == MAX_ATTEMPTS {
            self.state = State::Blocked(Review::AttemptsExhausted);
            return;
        }
        loop {
            self.next_source = (self.next_source + 1) % source_count;
            if !self.unavailable[self.next_source] {
                break;
            }
        }
        let delay = if unavailable {
            0
        } else {
            250_u64 << (self.attempts - 1).min(5)
        };
        self.state = State::Pending(now_ms.saturating_add(delay));
    }
}

pub struct CatchUp {
    scope: Scope,
    sources: Vec<DeviceId>,
    committed: u64,
    target: u64,
    requests: u64,
    slots: VecDeque<Slot>,
    stopped: Option<Status>,
}

impl CatchUp {
    /// At most `MAX_EVENTS` missing positions per run. A longer history
    /// requires another run from the newly committed prefix.
    pub fn new(
        scope: Scope,
        verified_sources: &[DeviceId],
        committed: u64,
        target: u64,
    ) -> Result<Self, Error> {
        if scope.generation == 0 {
            return Err(Error::Unauthorized);
        }
        if target < committed || target - committed > MAX_EVENTS {
            return Err(Error::InvalidRange);
        }
        if verified_sources.is_empty()
            || verified_sources.len() > MAX_SOURCES
            || verified_sources
                .iter()
                .enumerate()
                .any(|(i, source)| verified_sources[..i].contains(source))
        {
            return Err(Error::InvalidSources);
        }
        let mut run = Self {
            scope,
            sources: verified_sources.to_vec(),
            committed,
            target,
            requests: 0,
            slots: VecDeque::new(),
            stopped: None,
        };
        run.fill_window();
        Ok(run)
    }

    /// Discard outstanding work even if the replacement is invalid. Only a
    /// newer grant can reopen revoked work or replace the verified source list.
    /// Preserve the committed prefix within an epoch; a new epoch needs its
    /// own trusted starting position.
    pub fn reset(
        &mut self,
        scope: Scope,
        verified_sources: &[DeviceId],
        committed: u64,
        target: u64,
    ) -> Result<(), Error> {
        self.cancel();
        if scope.group != self.scope.group
            || scope.sender != self.scope.sender
            || scope.epoch < self.scope.epoch
            || scope.generation < self.scope.generation
            || (scope.generation == self.scope.generation
                && (self.stopped == Some(Status::Revoked) || verified_sources != self.sources))
        {
            return Err(Error::Unauthorized);
        }
        if scope.epoch == self.scope.epoch && committed != self.committed {
            return Err(Error::InvalidRange);
        }
        *self = Self::new(scope, verified_sources, committed, target)?;
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.slots.clear();
        self.stopped.get_or_insert(Status::Cancelled);
    }

    pub fn revoke(&mut self) {
        self.slots.clear();
        self.stopped = Some(Status::Revoked);
    }

    fn authorize(&mut self, current: Option<Scope>) -> Result<(), Error> {
        if current != Some(self.scope) {
            self.revoke();
        }
        match self.stopped {
            Some(Status::Revoked) => Err(Error::Unauthorized),
            Some(_) => Err(Error::Cancelled),
            None => Ok(()),
        }
    }

    fn fill_window(&mut self) {
        if matches!(self.slots.back().map(|s| &s.state), Some(State::Blocked(_))) {
            return;
        }
        while self.slots.len() < WINDOW && (self.slots.len() as u64) < self.target - self.committed
        {
            let offset = self.committed + self.slots.len() as u64;
            self.slots.push_back(Slot {
                state: State::Pending(0),
                attempts: 0,
                next_source: (offset % self.sources.len() as u64) as usize,
                unavailable: [false; MAX_SOURCES],
            });
        }
    }

    fn retry(&mut self, index: usize, now_ms: u64, unavailable: bool) {
        let slot = &mut self.slots[index];
        slot.retry(now_ms, self.sources.len(), unavailable);
        if matches!(slot.state, State::Blocked(_)) {
            // Finish the recoverable prefix. Nothing past this gap can commit.
            self.slots.truncate(index + 1);
        }
    }

    /// Use a monotonic millisecond clock. Poll until `None`, then poll on
    /// response, commit or `wake_at_ms`. Each handle requests one position.
    pub fn poll(
        &mut self,
        current: Option<Scope>,
        now_ms: u64,
    ) -> Result<Option<Arc<Request>>, Error> {
        self.authorize(current)?;
        let mut in_flight = 0;
        let mut pending = None;
        // Expiring a request may truncate the remaining window.
        let mut i = 0;
        while i < self.slots.len() {
            match &self.slots[i].state {
                State::InFlight(r) if now_ms >= r.deadline_ms => self.retry(i, now_ms, false),
                State::InFlight(_) => in_flight += 1,
                State::Pending(at) if *at <= now_ms && pending.is_none() => pending = Some(i),
                _ => {}
            }
            i += 1;
        }
        let Some(i) = pending.filter(|_| in_flight < MAX_IN_FLIGHT) else {
            return Ok(None);
        };
        let slot = &mut self.slots[i];
        let request = Arc::new(Request {
            scope: self.scope,
            source: self.sources[slot.next_source],
            sequence: self.committed + i as u64 + 1,
            deadline_ms: now_ms.checked_add(TIMEOUT_MS).ok_or(Error::ClockOverflow)?,
        });
        slot.attempts += 1;
        slot.state = State::InFlight(Arc::clone(&request));
        self.requests += 1;
        Ok(Some(request))
    }

    /// `source` comes from independent host verification. Invalid replies
    /// cannot consume a live request; it can still expire normally.
    pub fn respond(
        &mut self,
        current: Option<Scope>,
        request: &Arc<Request>,
        source: DeviceId,
        response: Response<'_>,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.authorize(current)?;
        let index = self
            .slots
            .iter()
            .position(|s| matches!(&s.state, State::InFlight(r) if Arc::ptr_eq(r, request)))
            .ok_or(Error::StaleRequest)?;
        if source != request.source {
            return Err(Error::Unauthorized);
        }
        if now_ms >= request.deadline_ms {
            self.retry(index, now_ms, false);
            return Err(Error::StaleRequest);
        }
        match response {
            Response::Unavailable => self.retry(index, now_ms, true),
            Response::TransientFailure => self.retry(index, now_ms, false),
            Response::Event {
                scope,
                sequence,
                bytes,
            } => {
                if scope != self.scope || sequence != request.sequence {
                    return Err(Error::WrongEvent);
                }
                if bytes.is_empty() || bytes.len() > MAX_FRAME {
                    return Err(Error::InvalidSize);
                }
                self.slots[index].state = State::Held(Arc::clone(request), bytes.into());
            }
        }
        Ok(())
    }

    /// Authenticate scope, sequence and contents and commit under the same
    /// authorization decision. Only explicit success advances the prefix.
    pub fn commit_next(
        &mut self,
        current: Option<Scope>,
        commit: impl FnOnce(&Request, &[u8]) -> Commit,
    ) -> Result<Commit, Error> {
        self.authorize(current)?;
        let Some(State::Held(request, bytes)) = self.slots.front().map(|s| &s.state) else {
            return Err(Error::NotReady);
        };
        let outcome = commit(request, bytes);
        match outcome {
            Commit::AuthenticatedAndCommitted => {
                self.slots.pop_front();
                self.committed += 1;
                self.fill_window();
            }
            Commit::Deferred => {}
            Commit::Rejected => {
                self.slots.truncate(1);
                self.slots[0].state = State::Blocked(Review::RejectedEvent);
            }
        }
        Ok(outcome)
    }

    pub fn progress(&self) -> Progress {
        let status = self
            .stopped
            .unwrap_or_else(|| match self.slots.front().map(|s| &s.state) {
                None => Status::Complete,
                Some(State::Blocked(reason)) => Status::ReviewNeeded(*reason),
                Some(State::Held(..)) => Status::ReadyToCommit,
                _ => Status::Fetching,
            });
        let mut progress = Progress {
            status,
            committed: self.committed,
            target: self.target,
            requests: self.requests,
            in_flight: 0,
            buffered: 0,
            buffered_bytes: 0,
            wake_at_ms: None,
        };
        let mut pending = None;
        for slot in &self.slots {
            match &slot.state {
                State::Held(_, bytes) => {
                    progress.buffered += 1;
                    progress.buffered_bytes += bytes.len();
                }
                State::InFlight(r) => {
                    progress.in_flight += 1;
                    earlier(&mut progress.wake_at_ms, r.deadline_ms);
                }
                State::Pending(at) => earlier(&mut pending, *at),
                State::Blocked(_) => {}
            }
        }
        if progress.in_flight < MAX_IN_FLIGHT
            && let Some(at) = pending
        {
            earlier(&mut progress.wake_at_ms, at);
        }
        progress
    }
}

fn earlier(time: &mut Option<u64>, at: u64) {
    *time = Some(time.map_or(at, |old| old.min(at)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DeviceId = DeviceId([1; 32]);
    const B: DeviceId = DeviceId([2; 32]);
    const SCOPE: Scope = Scope {
        group: RoomId([3; 16]),
        sender: DeviceId([4; 32]),
        epoch: 5,
        generation: 6,
    };
    const CURRENT: Option<Scope> = Some(SCOPE);

    fn run(target: u64) -> CatchUp {
        CatchUp::new(SCOPE, &[A, B], 0, target).unwrap()
    }

    fn request(run: &mut CatchUp, now_ms: u64) -> Arc<Request> {
        run.poll(CURRENT, now_ms).unwrap().unwrap()
    }

    fn deliver(run: &mut CatchUp, r: &Arc<Request>, bytes: &[u8]) -> Result<(), Error> {
        let event = Response::Event {
            scope: SCOPE,
            sequence: r.sequence,
            bytes,
        };
        run.respond(CURRENT, r, r.source, event, 0)
    }

    #[test]
    fn reordered_sources_hold_gaps_until_authenticated_commit() {
        let mut run = run(3);
        let first = request(&mut run, 0);
        let second = request(&mut run, 0);
        let third = request(&mut run, 0);
        assert!(first.source == A && second.source == B);
        deliver(&mut run, &third, &[3]).unwrap();
        deliver(&mut run, &second, &[2]).unwrap();
        assert_eq!(deliver(&mut run, &second, &[9]), Err(Error::StaleRequest));
        assert_eq!(run.progress().status, Status::Fetching);
        assert_eq!(
            run.commit_next(CURRENT, |_, _| panic!()),
            Err(Error::NotReady)
        );
        run.respond(CURRENT, &first, A, Response::Unavailable, 0)
            .unwrap();
        let replacement = request(&mut run, 0);
        assert!(replacement.source == B && replacement.sequence == 1);
        deliver(&mut run, &replacement, &[1]).unwrap();
        run.commit_next(CURRENT, |_, _| Commit::Deferred).unwrap();
        assert_eq!(run.progress().committed, 0);
        for seq in 1..=3 {
            assert_eq!(run.progress().status, Status::ReadyToCommit);
            run.commit_next(CURRENT, |r, bytes| {
                assert!(r.scope == SCOPE);
                assert_eq!(r.sequence, seq);
                assert_eq!(bytes, [seq as u8]);
                Commit::AuthenticatedAndCommitted
            })
            .unwrap();
            assert_eq!(run.progress().committed, seq);
        }
        assert_eq!(run.progress().status, Status::Complete);
        assert_eq!(run.progress().buffered_bytes, 0);
        assert!(run.poll(CURRENT, 0).unwrap().is_none());
    }

    #[test]
    fn mismatched_metadata_source_or_size_keeps_the_request_live() {
        let mut run = run(1);
        let r = request(&mut run, 0);
        let before = run.progress();
        for scope in [
            Scope {
                group: RoomId([9; 16]),
                ..SCOPE
            },
            Scope { sender: A, ..SCOPE },
            Scope { epoch: 4, ..SCOPE },
            Scope {
                generation: 5,
                ..SCOPE
            },
        ] {
            let event = Response::Event {
                scope,
                sequence: 1,
                bytes: &[7],
            };
            assert_eq!(
                run.respond(CURRENT, &r, A, event, 0),
                Err(Error::WrongEvent)
            );
        }
        let wrong = Response::Event {
            scope: SCOPE,
            sequence: 2,
            bytes: &[7],
        };
        assert_eq!(
            run.respond(CURRENT, &r, A, wrong, 0),
            Err(Error::WrongEvent)
        );
        assert_eq!(
            run.respond(CURRENT, &r, B, Response::Unavailable, 0),
            Err(Error::Unauthorized)
        );
        assert_eq!(deliver(&mut run, &r, &[]), Err(Error::InvalidSize));
        assert_eq!(
            deliver(&mut run, &r, &[0; MAX_FRAME + 1]),
            Err(Error::InvalidSize)
        );
        assert_eq!(run.progress(), before);
    }

    #[test]
    fn full_window_reserves_space_for_the_gap_and_slides_after_commit() {
        let mut run = run(MAX_EVENTS);
        let mut pending: Vec<_> = (0..MAX_IN_FLIGHT).map(|_| request(&mut run, 0)).collect();
        assert!(run.poll(CURRENT, 0).unwrap().is_none());
        assert_eq!(run.progress().wake_at_ms, Some(TIMEOUT_MS));
        let gap = pending.remove(0);
        let frame = [0xff; MAX_FRAME];
        while let Some(r) = pending.pop() {
            deliver(&mut run, &r, &frame).unwrap();
            if let Some(next) = run.poll(CURRENT, 0).unwrap() {
                pending.push(next);
            }
        }
        assert_eq!(run.progress().buffered, WINDOW - 1);
        deliver(&mut run, &gap, &frame).unwrap();
        assert_eq!(run.progress().buffered_bytes, MAX_BUFFERED_BYTES);
        assert_eq!(run.progress().wake_at_ms, None);
        assert!(run.poll(CURRENT, 0).unwrap().is_none());
        run.commit_next(CURRENT, |_, _| Commit::AuthenticatedAndCommitted)
            .unwrap();
        assert_eq!(request(&mut run, 0).sequence, WINDOW as u64 + 1);
        assert_eq!(
            run.progress().buffered_bytes,
            MAX_BUFFERED_BYTES - MAX_FRAME
        );
    }

    #[test]
    fn unavailable_history_tries_other_sources_and_finishes_only_the_prefix() {
        let mut run = run(10);
        let first = request(&mut run, 0);
        let gap = request(&mut run, 0);
        let discarded = request(&mut run, 0);
        run.respond(CURRENT, &gap, B, Response::Unavailable, 0)
            .unwrap();
        let fallback = request(&mut run, 0);
        assert_eq!(fallback.sequence, gap.sequence);
        assert!(fallback.source == A);
        run.respond(CURRENT, &fallback, A, Response::Unavailable, 0)
            .unwrap();
        assert_eq!(
            deliver(&mut run, &discarded, &[3]),
            Err(Error::StaleRequest)
        );
        deliver(&mut run, &first, &[1]).unwrap();
        run.commit_next(CURRENT, |_, _| Commit::AuthenticatedAndCommitted)
            .unwrap();
        assert_eq!(
            run.progress().status,
            Status::ReviewNeeded(Review::HistoryUnavailable)
        );
        assert_eq!(run.progress().committed, 1);
        assert!(run.poll(CURRENT, 1).unwrap().is_none());
    }

    #[test]
    fn deadlines_rotate_sources_and_late_replies_cannot_replace_retries() {
        let mut run = run(1);
        let first = request(&mut run, 0);
        assert!(run.poll(CURRENT, TIMEOUT_MS).unwrap().is_none());
        let next = TIMEOUT_MS + 250;
        assert_eq!(run.progress().wake_at_ms, Some(next));
        assert!(run.poll(CURRENT, next - 1).unwrap().is_none());
        let second = request(&mut run, next);
        assert!(first.source != second.source);
        assert_eq!(
            run.respond(CURRENT, &first, A, Response::Unavailable, next),
            Err(Error::StaleRequest)
        );
        let deadline = second.deadline_ms;
        assert_eq!(
            run.respond(CURRENT, &second, B, Response::Unavailable, deadline),
            Err(Error::StaleRequest)
        );
        assert_eq!(run.progress().wake_at_ms, Some(deadline + 500));
    }

    #[test]
    fn transient_failure_has_a_finite_budget_and_capped_backoff() {
        let mut run = run(1);
        let mut now = 0;
        for attempt in 1..=MAX_ATTEMPTS {
            let r = request(&mut run, now);
            run.respond(CURRENT, &r, r.source, Response::TransientFailure, now)
                .unwrap();
            assert!(run.poll(CURRENT, now).unwrap().is_none());
            if attempt < MAX_ATTEMPTS {
                let retry = run.progress().wake_at_ms.unwrap();
                assert!((250..=8000).contains(&(retry - now)));
                now = retry;
            }
        }
        assert_eq!(run.progress().requests, u64::from(MAX_ATTEMPTS));
        assert_eq!(
            run.progress().status,
            Status::ReviewNeeded(Review::AttemptsExhausted)
        );
        assert_eq!(run.progress().wake_at_ms, None);
    }

    #[test]
    fn cancel_reset_and_independent_runs_never_reuse_requests() {
        let mut other = run(2);
        let mut run = run(2);
        let old = request(&mut run, 0);
        let held = request(&mut run, 0);
        deliver(&mut run, &held, &[2]).unwrap();
        request(&mut other, 0);
        assert_eq!(deliver(&mut other, &old, &[1]), Err(Error::StaleRequest));
        run.cancel();
        assert_eq!(run.progress().buffered_bytes, 0);
        assert_eq!(run.progress().in_flight, 0);
        assert_eq!(deliver(&mut run, &old, &[1]), Err(Error::Cancelled));
        run.reset(SCOPE, &[A, B], 0, 2).unwrap();
        let fresh = request(&mut run, 0);
        assert_eq!(deliver(&mut run, &old, &[1]), Err(Error::StaleRequest));
        deliver(&mut run, &fresh, &[1]).unwrap();
        run.commit_next(CURRENT, |_, _| Commit::Rejected).unwrap();
        assert_eq!(
            run.progress().status,
            Status::ReviewNeeded(Review::RejectedEvent)
        );
        assert_eq!(run.progress().committed, 0);
        assert_eq!(run.reset(SCOPE, &[A, B], 1, 2), Err(Error::InvalidRange));
    }

    #[test]
    fn grant_change_discards_held_events_and_requires_fresh_authorization() {
        let mut run = run(2);
        let held = request(&mut run, 0);
        let late = request(&mut run, 0);
        deliver(&mut run, &held, &[1]).unwrap();
        let fresh = Scope {
            generation: 7,
            ..SCOPE
        };
        assert_eq!(
            run.commit_next(Some(fresh), |_, _| panic!()),
            Err(Error::Unauthorized)
        );
        assert_eq!(run.progress().buffered, 0);
        assert_eq!(run.progress().status, Status::Revoked);
        assert_eq!(run.reset(SCOPE, &[A, B], 0, 2), Err(Error::Unauthorized));
        assert_eq!(deliver(&mut run, &late, &[2]), Err(Error::Unauthorized));
        run.reset(fresh, &[B], 0, 2).unwrap();
        let new = run.poll(Some(fresh), 0).unwrap().unwrap();
        assert_eq!(
            run.respond(Some(fresh), &late, B, Response::Unavailable, 0),
            Err(Error::StaleRequest)
        );
        assert_eq!(
            run.respond(None, &new, B, Response::Unavailable, 0),
            Err(Error::Unauthorized)
        );
        assert_eq!(run.progress().in_flight, 0);
        assert_eq!(run.progress().committed, 0);
    }

    #[test]
    fn validates_bounds_and_handles_the_last_sequence() {
        for sources in [&[][..], &[A, A], &[A; MAX_SOURCES + 1]] {
            assert!(matches!(
                CatchUp::new(SCOPE, sources, 0, 1),
                Err(Error::InvalidSources)
            ));
        }
        assert!(matches!(
            CatchUp::new(
                Scope {
                    generation: 0,
                    ..SCOPE
                },
                &[A],
                0,
                1
            ),
            Err(Error::Unauthorized)
        ));
        for (from, to) in [(2, 1), (0, MAX_EVENTS + 1)] {
            assert!(matches!(
                CatchUp::new(SCOPE, &[A], from, to),
                Err(Error::InvalidRange)
            ));
        }
        assert_eq!(run(0).progress().status, Status::Complete);
        let mut run = CatchUp::new(SCOPE, &[A], u64::MAX - 1, u64::MAX).unwrap();
        let last = request(&mut run, 0);
        assert_eq!(last.sequence, u64::MAX);
        deliver(&mut run, &last, &[7]).unwrap();
        run.commit_next(CURRENT, |_, _| Commit::AuthenticatedAndCommitted)
            .unwrap();
        assert_eq!(run.progress().status, Status::Complete);
        let next = Scope { epoch: 6, ..SCOPE };
        run.reset(next, &[A], 0, 1).unwrap();
        assert!(matches!(
            run.poll(Some(next), u64::MAX),
            Err(Error::ClockOverflow)
        ));
        assert_eq!(run.progress().requests, 0);
        assert_eq!(run.reset(SCOPE, &[A], 0, 1), Err(Error::Unauthorized));
    }
}
