use super::*;
use std::sync::Mutex;
use tokio::{sync::Notify, time::sleep_until};

struct Grant {
    id: Approval,
    expires: Instant,
    due: Instant,
    authorized: bool,
}

#[derive(Default)]
struct State {
    health: Health,
    grant: Option<Grant>,
    closed: bool,
}

struct Flight {
    id: Approval,
    number: u8,
    deadline: Instant,
}

enum Plan {
    Stop,
    Idle,
    Wait(Instant),
    Start(Flight),
}

impl State {
    fn end(&mut self, phase: Phase) {
        self.grant = None;
        self.health.phase = phase;
    }

    fn matches(&self, id: &Approval, number: u8) -> bool {
        self.health.phase == Phase::Running
            && self.health.starts == number
            && self
                .grant
                .as_ref()
                .is_some_and(|g| Arc::ptr_eq(&g.id.0, &id.0))
    }

    fn plan(&mut self, now: Instant) -> Plan {
        if self.closed {
            return Plan::Stop;
        }
        let Some(grant) = &mut self.grant else {
            return Plan::Idle;
        };
        if now >= grant.expires {
            self.end(Phase::Attention(Reason::Expired));
            return Plan::Idle;
        }
        if self.health.phase == Phase::Armed {
            return Plan::Wait(grant.expires);
        }
        if now < grant.due {
            return Plan::Wait(grant.due.min(grant.expires));
        }
        debug_assert!(matches!(self.health.phase, Phase::Queued | Phase::Backoff));
        self.health.phase = Phase::Running;
        self.health.starts += 1;
        grant.authorized = false;
        Plan::Start(Flight {
            id: grant.id.clone(),
            number: self.health.starts,
            deadline: grant.expires.min(now + ATTEMPT_TIMEOUT),
        })
    }

    fn complete(&mut self, flight: &Flight, result: Outcome, now: Instant) {
        if !self.matches(&flight.id, flight.number) {
            return;
        }
        let grant = self.grant.as_mut().expect("matching flight");
        let reason = if self.health.may_have_sent
            && (now >= flight.deadline || result != Outcome::Finished)
        {
            Reason::Uncertain
        } else if now >= grant.expires {
            Reason::Expired
        } else if now >= flight.deadline {
            Reason::TimedOut
        } else {
            match result {
                Outcome::Finished if grant.authorized => {
                    self.end(Phase::Finished);
                    return;
                }
                Outcome::Finished | Outcome::Stop => Reason::Stopped,
                Outcome::Ambiguous => Reason::Uncertain,
                Outcome::Transient => {
                    if let Some(seconds) = RETRY_SECONDS.get(usize::from(flight.number - 1)) {
                        // Never advance from the previous scheduled time. Late
                        // wakeups must not produce a burst of missed retries.
                        grant.due = now + Duration::from_secs(*seconds);
                        self.health.phase = Phase::Backoff;
                        return;
                    }
                    Reason::Exhausted
                }
            }
        };
        self.end(Phase::Attention(reason));
    }
}

// Synchronous control and the last-use gate serialize on this short lock.
// No adapter code, task cancellation, I/O or await occurs while holding it.
pub(super) struct Shared {
    state: Mutex<State>,
    updates: watch::Sender<Health>,
    signal: Notify,
}

impl Shared {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            updates: watch::channel(Health::default()).0,
            signal: Notify::new(),
        }
    }

    fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().expect("sync state");
        let prior = state.health;
        let result = f(&mut state);
        if prior != state.health {
            self.updates.send_replace(state.health);
            self.signal.notify_one();
        }
        result
    }

    pub(super) fn health(&self) -> Health {
        *self.updates.borrow()
    }
    pub(super) fn subscribe(&self) -> Changes {
        Changes(self.updates.subscribe())
    }

    pub(super) fn approve(
        &self,
        binding: Binding,
        lifetime: Duration,
    ) -> Result<Approval, Refusal> {
        self.change(|state| {
            if state.closed {
                return Err(Refusal::Shutdown);
            }
            if state.grant.is_some() {
                return Err(Refusal::Busy);
            }
            if !binding.valid() || lifetime.is_zero() || lifetime > MAX_LIFETIME {
                return Err(Refusal::Invalid);
            }
            let now = Instant::now();
            let id = Approval(Arc::new(binding));
            state.grant = Some(Grant {
                id: id.clone(),
                due: now,
                expires: now + lifetime,
                authorized: false,
            });
            state.health = Health {
                phase: Phase::Armed,
                ..Health::default()
            };
            Ok(id)
        })
    }

    pub(super) fn wake(&self, id: &Approval, current: Binding) -> Result<(), Refusal> {
        self.change(|state| {
            if state.closed {
                return Err(Refusal::Shutdown);
            }
            let grant = state.grant.as_ref().ok_or(Refusal::Stale)?;
            if !Arc::ptr_eq(&grant.id.0, &id.0) {
                return Err(Refusal::Stale);
            }
            if Instant::now() >= grant.expires {
                state.end(Phase::Attention(Reason::Expired));
                return Err(Refusal::Expired);
            }
            if *grant.id.0 != current {
                state.end(Phase::Attention(Reason::Changed));
                return Err(Refusal::Stale);
            }
            if state.health.phase != Phase::Armed {
                return Err(Refusal::Busy);
            }
            state.health.phase = Phase::Queued;
            Ok(())
        })
    }

    pub(super) fn current(&self, attempt: &Attempt) -> bool {
        let state = self.state.lock().expect("sync state");
        state.matches(&attempt.approval, attempt.number) && Instant::now() < attempt.deadline
    }

    pub(super) fn authorize(&self, attempt: &Attempt, current: Binding) -> Result<(), Refusal> {
        self.change(|state| {
            if state.closed {
                return Err(Refusal::Shutdown);
            }
            if !state.matches(&attempt.approval, attempt.number) {
                return Err(Refusal::Stale);
            }
            if Instant::now() >= attempt.deadline {
                return Err(Refusal::Expired);
            }
            let grant = state.grant.as_mut().expect("matching flight");
            if *grant.id.0 != current {
                state.end(Phase::Attention(Reason::Changed));
                return Err(Refusal::Stale);
            }
            if grant.authorized {
                return Err(Refusal::Busy);
            }
            grant.authorized = true;
            state.health.may_have_sent = current.action.sends();
            Ok(())
        })
    }

    pub(super) fn stop(&self, phase: Phase) {
        self.change(|state| {
            if !state.closed {
                state.closed = matches!(
                    phase,
                    Phase::Shutdown | Phase::Attention(Reason::WorkerLost)
                );
                state.end(phase);
            }
        });
    }

    async fn invalidated(&self, flight: &Flight) {
        loop {
            if !self
                .state
                .lock()
                .expect("sync state")
                .matches(&flight.id, flight.number)
            {
                return;
            }
            // A stored notification may describe this flight's own start.
            // Only a changed generation/phase cancels its dispatch.
            self.signal.notified().await;
        }
    }
}

struct Guard(Arc<Shared>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.stop(Phase::Attention(Reason::WorkerLost));
    }
}

pub(super) fn run(shared: Arc<Shared>, dispatch: impl Dispatch) -> impl Future<Output = ()> + Send {
    // Construct before spawn so losing the runtime before the first poll is
    // terminal too.
    drive(Guard(shared), dispatch)
}

async fn drive(guard: Guard, mut dispatch: impl Dispatch) {
    let shared = &guard.0;
    loop {
        match shared.change(|state| state.plan(Instant::now())) {
            Plan::Stop => return,
            Plan::Idle => shared.signal.notified().await,
            Plan::Wait(at) => tokio::select! {
                _ = shared.signal.notified() => {},
                _ = sleep_until(at) => {},
            },
            Plan::Start(flight) => {
                let attempt = Attempt {
                    shared: shared.clone(),
                    approval: flight.id.clone(),
                    number: flight.number,
                    deadline: flight.deadline,
                };
                let result = tokio::select! {
                    biased;
                    _ = shared.invalidated(&flight) => continue,
                    _ = sleep_until(flight.deadline) => Outcome::Stop,
                    result = async { dispatch.dispatch(attempt).await } => result,
                };
                shared.change(|state| state.complete(&flight, result, Instant::now()));
            }
        }
    }
}

#[cfg(test)]
mod policy {
    use super::*;

    fn queued(now: Instant) -> State {
        State {
            health: Health {
                phase: Phase::Queued,
                ..Health::default()
            },
            grant: Some(Grant {
                id: Approval(Arc::new(super::super::tests::room())),
                expires: now + MAX_LIFETIME,
                due: now,
                authorized: false,
            }),
            closed: false,
        }
    }

    #[test]
    fn retries_start_from_completion_and_do_not_catch_up_missed_ticks() {
        let mut now = Instant::now();
        let mut state = queued(now);
        for (i, seconds) in [1, 2, 4, 8, 8].into_iter().enumerate() {
            let Plan::Start(flight) = state.plan(now) else {
                panic!("expected attempt")
            };
            assert_eq!(usize::from(flight.number), i + 1);
            now += Duration::from_secs(3);
            state.complete(&flight, Outcome::Transient, now);
            let due = now + Duration::from_secs(seconds);
            assert!(matches!(state.plan(due - Duration::from_nanos(1)), Plan::Wait(t) if t == due));
            now = due + Duration::from_secs(20);
        }
        let Plan::Start(last) = state.plan(now) else {
            panic!("expected last attempt")
        };
        state.complete(&last, Outcome::Transient, now);
        assert_eq!(state.health.starts, 6);
        assert_eq!(state.health.phase, Phase::Attention(Reason::Exhausted));
        assert!(matches!(state.plan(now + MAX_LIFETIME), Plan::Idle));
    }

    #[test]
    fn stale_completion_cannot_finish_replacement_or_later_attempt() {
        let now = Instant::now();
        let mut state = queued(now);
        let Plan::Start(old) = state.plan(now) else {
            panic!()
        };
        state.complete(&old, Outcome::Transient, now);
        let later = now + Duration::from_secs(1);
        let Plan::Start(second) = state.plan(later) else {
            panic!()
        };
        state.complete(&old, Outcome::Ambiguous, later);
        assert!(state.matches(&second.id, second.number));
        state = queued(now);
        let Plan::Start(new) = state.plan(now) else {
            panic!()
        };
        state.complete(&old, Outcome::Stop, now);
        assert!(state.matches(&new.id, new.number));
        state.complete(&new, Outcome::Finished, new.deadline);
        assert_eq!(state.health.phase, Phase::Attention(Reason::TimedOut));
    }

    #[test]
    fn completion_needs_authorization_and_uncertain_offers_are_terminal() {
        let now = Instant::now();
        for (outcome, exposed, expected) in [
            (Outcome::Finished, false, Reason::Stopped),
            (Outcome::Ambiguous, false, Reason::Uncertain),
            (Outcome::Transient, true, Reason::Uncertain),
            (Outcome::Stop, true, Reason::Uncertain),
        ] {
            let mut state = queued(now);
            let Plan::Start(flight) = state.plan(now) else {
                panic!()
            };
            state.grant.as_mut().unwrap().authorized = exposed;
            state.health.may_have_sent = exposed;
            state.complete(&flight, outcome, now);
            assert_eq!(state.health.phase, Phase::Attention(expected));
            assert!(matches!(state.plan(now + MAX_LIFETIME), Plan::Idle));
        }
    }

    #[test]
    fn expiry_is_exclusive_even_during_backoff() {
        let now = Instant::now();
        let mut state = queued(now);
        let expiry = now + Duration::from_millis(200);
        state.grant.as_mut().unwrap().expires = expiry;
        let Plan::Start(first) = state.plan(now) else {
            panic!()
        };
        assert_eq!(first.deadline, expiry);
        state.complete(&first, Outcome::Transient, now);
        assert!(matches!(state.plan(now), Plan::Wait(t) if t == expiry));
        assert!(matches!(state.plan(expiry), Plan::Idle));
        assert_eq!(state.health.phase, Phase::Attention(Reason::Expired));
        assert_eq!(state.health.starts, 1);
    }
}
