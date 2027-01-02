//! The window owns only bounded mailboxes and an opener. The opener runs on
//! the worker: no Vault, Store, review authority or MLS state crosses back.
use super::model::{Backend, Event, Refusal, Request, Ticket};
use super::{live, recovery};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{
    mpsc::{
        self, Receiver, Sender,
        error::{TryRecvError, TrySendError},
    },
    watch,
};

pub type Open<T> = Arc<dyn Fn() -> Result<T, Refusal> + Send + Sync>;

pub struct Host {
    /// Acquire exclusive provisioned handles, or refuse. Never provision
    /// from a local file or retry a transaction with an uncertain outcome.
    pub open: Option<Open<live::Session>>,
    pub recovery: Option<Open<recovery::Access>>,
    pub changes: watch::Receiver<()>,
}

enum Session {
    Live(Box<live::Session>),
    Recovery(Box<recovery::Session>),
}

impl Host {
    fn opener(&self) -> Result<Open<Session>, Refusal> {
        match (&self.open, &self.recovery) {
            (None, Some(open)) => {
                let open = open.clone();
                Ok(Arc::new(move || {
                    open()?
                        .reopen()
                        .map(|p| Session::Recovery(Box::new(recovery::Session::new(p))))
                }))
            }
            (Some(open), None) => {
                let open = open.clone();
                Ok(Arc::new(move || open().map(|s| Session::Live(Box::new(s)))))
            }
            _ => Err(Refusal::Unavailable),
        }
    }
}

struct Running(Arc<AtomicBool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Worker {
    commands: Sender<Request>,
    events: Receiver<Event>,
    changes: watch::Receiver<()>,
    cancelled: Arc<AtomicBool>,
    pending: Option<(Ticket, Instant)>,
}

impl Worker {
    pub fn start(host: &mut Host, running: Arc<AtomicBool>) -> Result<Self, Refusal> {
        if running.swap(true, Ordering::AcqRel) {
            return Err(Refusal::Busy);
        }
        let guard = Running(running);
        host.changes.mark_unchanged();
        let changes = host.changes.clone();
        changes.has_changed().map_err(|_| Refusal::Unavailable)?;
        let open = host.opener()?;
        let (commands, mut requests) = mpsc::channel::<Request>(1);
        let (results, events) = mpsc::channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let thread = std::thread::Builder::new()
            .name("group-session".into())
            .spawn(move || {
                let _guard = guard;
                let current =
                    || !stop.load(Ordering::Acquire) && matches!(changes.has_changed(), Ok(false));
                let mut session: Option<Session> = None;
                while let Some(request) = requests.blocking_recv() {
                    if !current() {
                        break;
                    }
                    let ticket = request.ticket;
                    let acquired = match session.take() {
                        Some(existing) => Ok(existing),
                        None => open(),
                    };
                    let result = acquired.and_then(|s| match session.insert(s) {
                        Session::Live(s) => s.execute(request, &current),
                        Session::Recovery(s) => s.execute(request, &current),
                    });
                    // A failed check can poison provider/checkpoint state.
                    // The next explicit load must reacquire all handles.
                    if result.is_err() {
                        session = None;
                    }
                    if !current() || results.try_send(Event { ticket, result }).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| Refusal::Unavailable)?;
        drop(thread);
        Ok(Self {
            commands,
            events,
            changes: host.changes.clone(),
            cancelled,
            pending: None,
        })
    }

    fn check(&self) -> Result<(), Refusal> {
        match self.changes.has_changed() {
            Ok(false) => Ok(()),
            Ok(true) if self.pending.is_none() => Err(Refusal::Changed),
            Err(_) if self.pending.is_none() => Err(Refusal::Unavailable),
            _ => Err(Refusal::UnknownOutcome),
        }
    }

    pub fn poll(&mut self) -> Result<Option<Event>, Refusal> {
        self.check()?;
        if self
            .pending
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(90))
        {
            return Err(Refusal::UnknownOutcome);
        }
        match self.events.try_recv() {
            Ok(event) => {
                self.check()?;
                if self.pending.map(|(ticket, _)| ticket) != Some(event.ticket) {
                    // Do not clear the deadline of a newer request.
                    return Ok(None);
                }
                self.pending = None;
                Ok(Some(event))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) if self.pending.is_some() => {
                Err(Refusal::UnknownOutcome)
            }
            Err(TryRecvError::Disconnected) => Err(Refusal::Unavailable),
        }
    }
}

impl Backend for Worker {
    fn submit(&mut self, request: Request) -> Result<(), Refusal> {
        self.check()?;
        if self.pending.is_some() {
            return Err(Refusal::Busy);
        }
        let ticket = request.ticket;
        self.commands.try_send(request).map_err(|e| match e {
            TrySendError::Full(_) => Refusal::Busy,
            TrySendError::Closed(_) => Refusal::Unavailable,
        })?;
        self.pending = Some((ticket, Instant::now()));
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Dropping commands wakes recv. Never join, interrupt a durable
        // transaction, or let a replacement overlap this worker.
        self.cancelled.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::Intent;
    use super::*;

    fn load(generation: u64) -> Request {
        Request {
            ticket: Ticket {
                generation,
                pin: None,
            },
            intent: Intent::Load,
        }
    }

    struct Mailboxes {
        worker: Worker,
        requests: Receiver<Request>,
        events: Sender<Event>,
        changes: watch::Sender<()>,
    }

    fn channels() -> Mailboxes {
        let (commands, requests) = mpsc::channel(1);
        let (tx, events) = mpsc::channel(1);
        let (changes, rx) = watch::channel(());
        let worker = Worker {
            commands,
            events,
            changes: rx,
            cancelled: Arc::new(AtomicBool::new(false)),
            pending: None,
        };
        Mailboxes {
            worker,
            requests,
            events: tx,
            changes,
        }
    }

    #[test]
    fn recovery_refusal_never_falls_back_to_the_live_opener() {
        let (_sender, changes) = watch::channel(());
        let mut host = Host {
            open: Some(Arc::new(|| panic!("must not open the other vault"))),
            recovery: Some(Arc::new(|| Err(Refusal::Witness))),
            changes,
        };
        assert!(matches!(host.opener(), Err(Refusal::Unavailable)));
        host.open = None;
        let Ok(open) = host.opener() else {
            panic!("missing recovery opener")
        };
        assert!(matches!(open(), Err(Refusal::Witness)));
    }

    #[test]
    fn opener_runs_off_window_and_refusal_preserves_ticket() {
        let (_sender, changes) = watch::channel(());
        let caller = std::thread::current().id();
        let mut host = Host {
            open: Some(Arc::new(move || {
                assert_ne!(std::thread::current().id(), caller);
                Err(Refusal::Locked)
            })),
            recovery: None,
            changes,
        };
        let running = Arc::new(AtomicBool::new(false));
        let Ok(mut worker) = Worker::start(&mut host, running.clone()) else {
            panic!("could not start group worker");
        };
        assert!(matches!(
            Worker::start(&mut host, running),
            Err(Refusal::Busy)
        ));
        assert!(worker.submit(load(7)).is_ok());
        let event = worker.events.blocking_recv().unwrap();
        assert!(event.ticket == load(7).ticket && matches!(event.result, Err(Refusal::Locked)));
    }

    #[test]
    fn one_outstanding_request_and_late_completion_cannot_steal_it() {
        let mut c = channels();
        assert!(c.worker.submit(load(2)).is_ok());
        let request = c.requests.try_recv().unwrap();
        assert!(matches!(c.worker.submit(load(3)), Err(Refusal::Busy)));
        assert!(
            c.events
                .try_send(Event {
                    ticket: load(1).ticket,
                    result: Err(Refusal::Changed)
                })
                .is_ok()
        );
        assert!(matches!(c.worker.poll(), Ok(None)));
        assert!(c.worker.pending.is_some());
        assert!(
            c.events
                .try_send(Event {
                    ticket: request.ticket,
                    result: Err(Refusal::Denied)
                })
                .is_ok()
        );
        assert!(matches!(
            c.worker.poll(),
            Ok(Some(Event {
                result: Err(Refusal::Denied),
                ..
            }))
        ));
        assert!(c.worker.pending.is_none());
    }

    #[test]
    fn invalidation_beats_queued_reply_and_teardown_disconnects() {
        let mut c = channels();
        let ticket = load(5).ticket;
        assert!(c.worker.submit(load(5)).is_ok());
        assert!(
            c.events
                .try_send(Event {
                    ticket,
                    result: Err(Refusal::Busy)
                })
                .is_ok()
        );
        c.changes.send(()).unwrap();
        assert!(matches!(c.worker.poll(), Err(Refusal::UnknownOutcome)));
        let stop = c.worker.cancelled.clone();
        drop(c.worker);
        assert!(stop.load(Ordering::Acquire));
        assert!(
            c.events
                .try_send(Event {
                    ticket,
                    result: Err(Refusal::Busy)
                })
                .is_err()
        );
    }

    #[test]
    fn lost_event_producer_or_host_and_timeout_fail_closed() {
        let mut c = channels();
        drop(c.changes);
        assert!(matches!(c.worker.poll(), Err(Refusal::Unavailable)));
        let mut c = channels();
        assert!(c.worker.submit(load(8)).is_ok());
        drop(c.events);
        assert!(matches!(c.worker.poll(), Err(Refusal::UnknownOutcome)));
        let mut c = channels();
        c.worker.pending = Some((load(9).ticket, Instant::now() - Duration::from_secs(91)));
        assert!(matches!(c.worker.poll(), Err(Refusal::UnknownOutcome)));
    }
}
