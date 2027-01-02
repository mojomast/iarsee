//! Trusted, synchronous host for one mapped producer and one local destination.
//! Serialize calls with the grant registry and log. Obtain `Access` from that
//! registry at each boundary, never from a plugin or the displayed preview.
//! Keep a shared budget per policy window, including across session restarts.
use crate::{
    lifecycle::{self, Event, Lifecycle, Response},
    shared::{
        Delivery, Error, Grant, Permission, Replica, SharedApp, Status, VERSION,
        checklist::Checklist, pixel_board::PixelBoard, poll::Poll, sequencer::Sequencer,
    },
    transfer::{Direction, GameScore, Payload, Quota, Request, Review, Source},
};
use std::sync::{Arc, Mutex};

/// Trusted registry entry for one independent permission. Keep this object
/// across callbacks. On withdrawal call `withdraw`; renewal must use `issue`
/// even if every field in the request stayed identical. Each issuance has a
/// distinct allocation, so no counter rollover or identifier reuse is possible.
#[derive(Debug)]
pub struct Consent {
    side: Direction,
    target: Request,
    live: Option<Arc<()>>,
}

impl Consent {
    pub fn issue(side: Direction, target: Request) -> Self {
        Self {
            side,
            target,
            live: Some(Arc::new(())),
        }
    }

    pub fn withdraw(&mut self) {
        self.live = None;
    }
}

/// A point-in-time lookup. Copies retain weak references only, so withdrawal
/// or removal of either registry entry also invalidates cached lookups.
#[derive(Clone, Debug)]
pub struct Access {
    mapped: Request,
    export: std::sync::Weak<()>,
    import: std::sync::Weak<()>,
}

impl Access {
    pub fn mapped(&self) -> Request {
        self.mapped
    }

    pub fn lookup(mapped: Request, export: Option<&Consent>, import: Option<&Consent>) -> Self {
        let lookup = |record: Option<&Consent>, side| {
            record
                .filter(|c| c.side == side && c.target == mapped)
                .and_then(|c| c.live.as_ref())
                .map(Arc::downgrade)
                .unwrap_or_default()
        };
        Self {
            mapped,
            export: lookup(export, Direction::Export),
            import: lookup(import, Direction::Import),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.mapped == other.mapped
            && self.export.ptr_eq(&other.export)
            && self.import.ptr_eq(&other.import)
    }

    fn allows(&self, side: Direction, target: &Request) -> bool {
        let policy = match side {
            Direction::Export => &self.export,
            Direction::Import => &self.import,
        };
        self.mapped == *target && policy.upgrade().is_some()
    }
}

#[derive(Clone)]
pub struct Budget(Arc<Mutex<Quota>>);

impl Budget {
    pub fn new(transfers: usize, bytes: usize) -> Self {
        Self(Arc::new(Mutex::new(Quota::new(transfers, bytes))))
    }
}

mod sealed {
    pub trait Producer {}
}

/// Closed set of projections supported by `transfer`.
pub trait Producer: SharedApp + sealed::Producer {
    const DESTINATION: &'static str;
    fn source(replica: &Replica<Self>) -> Source<'_>;
}

macro_rules! producer {
    ($app:ty, $kind:ident, $destination:ident) => {
        impl sealed::Producer for $app {}
        impl Producer for $app {
            const DESTINATION: &'static str = crate::transfer::$destination;
            fn source(replica: &Replica<Self>) -> Source<'_> {
                Source::$kind(replica)
            }
        }
    };
}
producer!(Poll, Poll, DASHBOARD);
producer!(Checklist, Tasks, TASK_WIDGET);
producer!(PixelBoard, Sprite, GAME);
producer!(Sequencer, Pattern, PATTERN_VIEWER);
producer!(GameScore, Score, LEADERBOARD);

fn active(grant: Grant, restoring: bool) -> Result<Lifecycle, Error> {
    if grant.permission != Permission::Write {
        return Err(Error::Unauthorized);
    }
    let mut run = Lifecycle::new(grant).map_err(|_| Error::StaleGrant)?;
    if restoring {
        event(&mut run, grant, Event::Restore)?;
    }
    event(&mut run, grant, Event::Open)?;
    Ok(run)
}

fn event(run: &mut Lifecycle, grant: Grant, kind: Event) -> Result<Option<Response>, Error> {
    let seq = run.sequence().checked_add(1).ok_or(Error::Capacity)?;
    run.deliver(grant, seq, kind).map_err(|e| match e {
        lifecycle::Error::Revoked => Error::Revoked,
        lifecycle::Error::InvalidTransition => Error::Disconnected,
        _ => Error::StaleGrant,
    })
}

fn input(run: &mut Lifecycle, grant: Grant) -> Result<Response, Error> {
    event(run, grant, Event::Input)?.ok_or(Error::Unauthorized)
}

/// Rebuild a writer or migrate a reader from an authenticated live writer in
/// the same scope. Caller supplies both current grants and the independent log
/// head. The source must be a different current writer for generation changes.
pub fn restore<A: SharedApp>(
    source: &Replica<A>,
    writer: Grant,
    recipient: Grant,
    head: u64,
) -> Result<Replica<A>, Error> {
    if source.status() != Status::Live || source.revision() != head {
        return Err(Error::InvalidRevision);
    }
    let snapshot = source.defer_snapshot(recipient)?;
    let mut fresh = Replica::open(VERSION, recipient, head)?;
    fresh.recover_checked(snapshot, source.participant(), writer, recipient)?;
    Ok(fresh)
}

/// Non-copyable confirmation handle. Dropping it cannot commit anything.
pub struct Ticket(Arc<()>);

struct Pending {
    id: Arc<()>,
    access: Access,
    review: Review,
    export: Response,
    import: Response,
}

pub struct Host<A: Producer> {
    source: Replica<A>,
    awaiting_snapshot: bool,
    binding: Request,
    sender: Lifecycle,
    receiver: Lifecycle,
    budget: Budget,
    pending: Option<Pending>,
    delivered: Option<(Access, Payload)>,
}

impl<A: Producer> Host<A> {
    /// Register one authenticated resource. A new mapping requires a new host.
    pub fn new(source: Replica<A>, binding: Request, budget: Budget) -> Result<Self, Error> {
        let from = binding.producer.participant.scope;
        let to = binding.consumer.participant.scope;
        if source.participant() != binding.producer.participant
            || from.room != to.room
            || from.instance == to.instance
            || to.package != A::DESTINATION
        {
            return Err(Error::WrongScope);
        }
        if source.status() != Status::Live || source.revision() != binding.revision {
            return Err(Error::InvalidRevision);
        }
        if source.snapshot()?.generation() != binding.producer.generation {
            return Err(Error::StaleGrant);
        }
        Ok(Self {
            source,
            awaiting_snapshot: false,
            binding,
            sender: active(binding.producer, false)?,
            receiver: active(binding.consumer, false)?,
            budget,
            pending: None,
            delivered: None,
        })
    }

    fn check(&self, current: Request) -> Result<(), Error> {
        if self.source.status() == Status::Revoked {
            return Err(Error::Revoked);
        }
        if current.resource != self.binding.resource {
            return Err(Error::WrongScope);
        }
        if self.awaiting_snapshot
            || current.producer != self.binding.producer
            || current.consumer != self.binding.consumer
        {
            return Err(Error::StaleGrant);
        }
        if current.revision != self.source.revision() {
            return Err(Error::InvalidRevision);
        }
        Ok(())
    }

    /// Local writer operation, serialized with the host log. Policy for
    /// exporting this new revision must be supplied separately.
    pub fn commit(&mut self, current: Request, operation: A::Operation) -> Result<u64, Error> {
        self.check(current)?;
        let grant = current.producer;
        let effect = self.source.propose(operation)?;
        let next = current.revision.checked_add(1).ok_or(Error::Capacity)?;
        self.cancel();
        let response = input(&mut self.sender, grant)?;
        self.sender
            .authorize_effect(grant, response)
            .map_err(|_| Error::Unauthorized)?;
        if self
            .source
            .receive(next, &effect, grant.participant, grant)?
            != Delivery::Applied
        {
            return Err(Error::InvalidRevision);
        }
        self.binding.revision = next;
        Ok(next)
    }

    /// At most one outstanding review. Render both endpoints, resource,
    /// revision and all preview fields as a one-time transfer in trusted UI.
    pub fn review(&mut self, access: &Access) -> Result<(Ticket, &Request, &Payload), Error> {
        self.check(access.mapped)?;
        if self.pending.is_some() {
            return Err(Error::Capacity);
        }
        let quota = self.budget.0.lock().map_err(|_| Error::Capacity)?;
        let review = Review::prepare(
            access.mapped,
            A::source(&self.source),
            &quota,
            |side, target| access.allows(side, target),
        )?;
        let id = Arc::new(());
        let pending = self.pending.insert(Pending {
            id: id.clone(),
            access: access.clone(),
            review,
            export: input(&mut self.sender, access.mapped.producer)?,
            import: input(&mut self.receiver, access.mapped.consumer)?,
        });
        let (request, payload) = pending.review.preview();
        Ok((Ticket(id), request, payload))
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Call only on explicit confirmation. A matching ticket is spent even
    /// on denial. An unrelated stale UI action cannot cancel a newer review.
    pub fn confirm(&mut self, ticket: Ticket, access: &Access) -> Result<(), Error> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&ticket.0, &p.id))
        {
            return Err(Error::Unauthorized);
        }
        let pending = self.pending.take().ok_or(Error::Unauthorized)?;
        let current = access.mapped;
        self.check(current)?;
        if !access.same(&pending.access) {
            return Err(Error::Unauthorized);
        }
        let mut quota = self.budget.0.lock().map_err(|_| Error::Capacity)?;
        self.sender
            .authorize_effect(current.producer, pending.export)
            .map_err(|_| Error::Unauthorized)?;
        self.receiver
            .authorize_effect(current.consumer, pending.import)
            .map_err(|_| Error::Unauthorized)?;
        let payload = pending.review.approve().deliver(
            current,
            A::source(&self.source),
            &mut quota,
            |side, target| access.allows(side, target),
        )?;
        self.delivered = Some((access.clone(), payload));
        Ok(())
    }

    /// Host-only routing. Give the authenticated consumer only the payload.
    pub fn view(&self, access: &Access) -> Result<&Payload, Error> {
        self.check(access.mapped)?;
        let (target, value) = self.delivered.as_ref().ok_or(Error::Unauthorized)?;
        if self.receiver.state() != lifecycle::State::Active
            || !access.same(target)
            || !access.allows(Direction::Export, &target.mapped)
            || !access.allows(Direction::Import, &target.mapped)
        {
            return Err(Error::Unauthorized);
        }
        Ok(value)
    }

    pub fn suspend(&mut self) -> Result<(), Error> {
        self.cancel();
        event(&mut self.sender, self.binding.producer, Event::Suspend)?;
        event(&mut self.receiver, self.binding.consumer, Event::Suspend)?;
        self.source.disconnect();
        Ok(())
    }

    pub fn resume(&mut self, current: Request) -> Result<(), Error> {
        self.check(current)?;
        event(&mut self.sender, current.producer, Event::Resume)?;
        event(&mut self.receiver, current.consumer, Event::Resume)?;
        self.source.reconnect(current.producer, current.revision)
    }

    /// In-process restart at a nonempty committed prefix. No reviews or
    /// imported values survive; the original budget remains in force.
    pub fn restart(&mut self, current: Request) -> Result<(), Error> {
        self.cancel();
        self.check(current)?;
        let fresh = restore(
            &self.source,
            current.producer,
            current.producer,
            current.revision,
        )?;
        let sender = active(current.producer, true)?;
        let receiver = active(current.consumer, true)?;
        self.source.revoke();
        self.source = fresh;
        self.sender = sender;
        self.receiver = receiver;
        self.delivered = None;
        Ok(())
    }

    /// Install a newer consumer grant, or rotate the producer using an
    /// independent authenticated writer at this exact committed prefix.
    /// Once notified of a producer rotation, block old grants even when the
    /// snapshot fails. Retry with the same new grant and a current witness.
    pub fn rotate(
        &mut self,
        next: Grant,
        witness: Option<(&Replica<A>, Grant)>,
    ) -> Result<(), Error> {
        self.cancel();
        if self.source.status() == Status::Revoked {
            return Err(Error::Revoked);
        }
        let producer = next.participant == self.binding.producer.participant;
        let previous = if producer {
            self.binding.producer
        } else {
            self.binding.consumer
        };
        let retry = producer && self.awaiting_snapshot && next == previous;
        if next.participant != previous.participant
            || (!retry && next.generation <= previous.generation)
        {
            return Err(Error::StaleGrant);
        }
        if next.permission != Permission::Write {
            self.revoke();
            return Ok(());
        }
        self.delivered = None;
        if producer {
            if !retry {
                self.sender
                    .change_grant(next)
                    .map_err(|_| Error::StaleGrant)?;
                self.binding.producer = next;
                self.awaiting_snapshot = true;
                self.source.disconnect();
            }
            let (peer, writer) = witness.ok_or(Error::Unauthorized)?;
            if writer.participant == next.participant {
                return Err(Error::Unauthorized);
            }
            let mut fresh = restore(peer, writer, next, self.binding.revision)?;
            if self.sender.state() == lifecycle::State::Suspended {
                fresh.disconnect();
            }
            self.source.revoke();
            self.source = fresh;
            self.awaiting_snapshot = false;
        } else {
            self.receiver
                .change_grant(next)
                .map_err(|_| Error::StaleGrant)?;
            self.binding.consumer = next;
        }
        Ok(())
    }

    /// Terminal, including while suspended or at generation exhaustion.
    pub fn revoke(&mut self) {
        self.cancel();
        self.delivered = None;
        self.source.revoke();
        for (run, grant) in [
            (&mut self.sender, self.binding.producer),
            (&mut self.receiver, self.binding.consumer),
        ] {
            if let Some(generation) = grant.generation.checked_add(1) {
                let _ = run.change_grant(Grant {
                    generation,
                    permission: Permission::Revoked,
                    ..grant
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskWidget {
    pub open: u8,
    pub done: u8,
}

impl Host<Checklist> {
    pub fn widget(&self, access: &Access) -> Result<TaskWidget, Error> {
        let Payload::TaskCounts { open, done } = self.view(access)? else {
            return Err(Error::InvalidOperation);
        };
        Ok(TaskWidget {
            open: *open,
            done: *done,
        })
    }
}

#[cfg(test)]
mod tests;
