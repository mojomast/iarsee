//! One bounded, blocking worker per exclusively leased profile. No desktop
//! credentials, invitations or private endpoint state are stored in actions.
use super::{Panel, adapter::*, handoff, sync};
use irc_mailbox::{
    client::Failure,
    persistent::{Binding, Delivery, Endpoint as Store, Error, State},
};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::Duration,
};
use tokio::{
    runtime::{Handle, Runtime},
    sync::watch,
};
use zeroize::Zeroizing;

mod supervised;
use supervised::ReceiveJob;

/// Immutable, independently reviewed public identity. MLS display pins are
/// SHA-256 of serde_json::to_vec(&binding.pin) for this library version.
pub struct Profile {
    pub directory: PathBuf,
    pub route: Route,
    pub local: Binding,
    pub peer: Binding,
    pub service: String,
}

pub struct Keys {
    pub identity: Zeroizing<Pin>,
    pub state: Zeroizing<Pin>,
}

/// Host holds the exclusive directory lease for this object's lifetime.
/// All callbacks are bounded local operations. Never fetch data on demand.
/// The independent record must bind the exact profile (including both full
/// bindings, role, service and desktop owner) to the keys and revision.
/// Refuse missing, replaced, rolled-back or uncertain records. Never derive
/// authority from the endpoint's own database or the displayed fingerprints.
pub trait Host: Send + 'static {
    fn retained(&self, profile: &Profile) -> Option<u64>;
    /// Durable compare-and-set; return true only after independent readback.
    fn advance(&mut self, profile: &Profile, expected: u64, committed: u64) -> bool;
    /// Consume one unused, operation-specific invitation. Never recycle one,
    /// including across process restarts, timeout or cancellation.
    fn take_invitation(&mut self, call: Call) -> Option<handoff::Invitation>;
    /// Independently verified recipient publication and agreed delivery ID.
    fn take_package(&mut self) -> Option<(u64, Vec<u8>)>;
    /// Hand the public package to local host storage only.
    fn save_package(&mut self, package: Vec<u8>) -> bool;
}

pub(super) fn hash(bytes: &[u8]) -> Pin {
    digest::digest(&digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256")
}

impl Profile {
    fn valid(&self) -> bool {
        self.directory.is_absolute()
            && handoff::route(self.route.desktop, &self.local, &self.peer, &self.service)
                == Some(self.route)
    }

    fn matches(&self, (local, peer, service): (&Binding, &Binding, &str)) -> bool {
        local == &self.local && peer == &self.peer && service == self.service
    }
}

struct Job {
    intent: Intent,
    reply: SyncSender<Event>,
    cancel: Cancel,
}

struct Cancel {
    pending: Receiver<()>,
    reset: watch::Receiver<bool>,
}

enum Message {
    Work(Box<Job>),
    Receive(Box<ReceiveJob>),
    Reset,
}
struct Bridge {
    tx: SyncSender<Message>,
    reset: watch::Sender<bool>,
    receiving: Option<watch::Sender<bool>>,
}

impl Bridge {
    fn new(tx: SyncSender<Message>) -> Self {
        Self {
            tx,
            reset: watch::channel(false).0,
            receiving: None,
        }
    }
    fn revoke(&mut self) {
        if let Some(stop) = self.receiving.take() {
            stop.send_replace(true);
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.revoke();
        self.reset.send_replace(true);
    }
}

impl Endpoint for Bridge {
    fn start(&mut self, intent: Intent, reply: SyncSender<Event>, cancel: Receiver<()>) {
        self.revoke();
        if self
            .tx
            .try_send(Message::Work(Box::new(Job {
                intent,
                reply: reply.clone(),
                cancel: Cancel {
                    pending: cancel,
                    reset: self.reset.subscribe(),
                },
            })))
            .is_err()
        {
            let _ = reply.try_send(Event::Unavailable);
        }
    }
    fn start_supervised(
        &mut self,
        approved: &Snapshot,
        invitation: handoff::Invitation,
        runtime: Handle,
        reply: SyncSender<Event>,
        stop: watch::Sender<bool>,
    ) {
        self.revoke();
        if *self.reset.borrow() || !sync::eligible(approved) {
            let _ = reply.try_send(Event::Changed);
            return;
        }
        let job = ReceiveJob {
            scope: approved.scope,
            invitation,
            runtime,
            reply: reply.clone(),
            stop: stop.subscribe(),
            deadline: tokio::time::Instant::now() + iarsee_native::sync::ATTEMPT_TIMEOUT,
        };
        if self.tx.try_send(Message::Receive(Box::new(job))).is_ok() {
            self.receiving = Some(stop);
        } else {
            let _ = reply.try_send(Event::Unavailable);
        }
    }
    fn reset(&mut self) {
        self.revoke();
        self.reset.send_replace(true);
        // If the queue is full, keep this endpoint revoked. An old grant
        // must never escape a reset which could not reach the worker.
        if self.tx.try_send(Message::Reset).is_ok() {
            self.reset = watch::channel(false).0;
        }
    }
}

impl Panel {
    /// Missing credentials leave a disabled panel. Provision revision 1
    /// separately with Endpoint::create, then review its exact local binding.
    /// No disk or network work happens until the user requests inspection.
    pub(in crate::ui::rooms) fn persistent(
        profile: Profile,
        keys: Option<Keys>,
        host: Box<dyn Host>,
    ) -> Self {
        let mut panel = Self::default();
        let Some(keys) = keys else {
            return panel;
        };
        if *keys.identity == [0; 32]
            || *keys.state == [0; 32]
            || *keys.identity == *keys.state
            || !profile.valid()
        {
            return panel;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = Worker {
            profile,
            keys,
            host: panel.slot.wrap(host),
            revision: None,
            current: None,
            blocked: false,
            used: Vec::new(),
        };
        if std::thread::Builder::new()
            .name("mailbox".into())
            .spawn(move || worker.run(rx))
            .is_ok()
        {
            panel.connect(Box::new(Bridge::new(tx)));
        }
        panel
    }
}

struct Worker {
    profile: Profile,
    keys: Keys,
    host: Box<dyn Host>,
    revision: Option<u64>,
    current: Option<Grant>,
    blocked: bool,
    used: Vec<Pin>,
}

type ResultOf<T> = Result<T, Event>;

#[derive(PartialEq, Eq)]
enum Grant {
    Compare(Scope, bool),
    Manage(Scope),
    Prune(Scope, usize),
}

enum Outcome {
    Local,
    Export(Vec<u8>),
    Send(Outgoing),
    Receive(Delivery),
}

fn local(error: Failure) -> Event {
    match error {
        Failure::Storage => Event::Reconcile,
        Failure::Full => Event::Full,
        Failure::NeedsNewSession => Event::NeedsNewSession,
        _ => Event::Changed,
    }
}

fn active(cancel: &Cancel) -> ResultOf<()> {
    if !*cancel.reset.borrow() && matches!(cancel.pending.try_recv(), Err(TryRecvError::Empty)) {
        Ok(())
    } else {
        Err(Event::Uncertain)
    }
}

// Drop pending network futures on stop. Synchronous commits finish on the
// worker and still go through revision reconciliation before the next job.
fn once<T>(
    rt: &Runtime,
    cancel: &Cancel,
    request: impl Future<Output = Result<T, Error>>,
) -> ResultOf<T> {
    active(cancel)?;
    let mut reset = cancel.reset.clone();
    rt.block_on(async {
        tokio::select! {
            biased;
            _ = reset.changed() => Err(Event::Uncertain),
            _ = async { while active(cancel).is_ok() { tokio::time::sleep(Duration::from_millis(40)).await; } } => Err(Event::Uncertain),
            result = request => result.map_err(|e| match e {
                Error::Local(f) => local(f),
                _ => Event::Uncertain,
            }),
        }
    })
}

fn record(id: u64, bytes: &[u8]) -> ResultOf<Record> {
    let text = std::str::from_utf8(bytes).map_err(|_| Event::Changed)?;
    Ok(Record {
        id,
        body: Text::new(text.to_owned()),
    })
}

impl Worker {
    fn run(mut self, rx: Receiver<Message>) {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let mut deferred = None;
        while let Some(message) = deferred.take().or_else(|| rx.recv().ok()) {
            let job = match message {
                Message::Work(job) => job,
                Message::Receive(job) => {
                    self.supervised(&rt, *job);
                    continue;
                }
                Message::Reset => {
                    self.current = None;
                    continue;
                }
            };
            let result = self.execute(&rt, &rx, &job, &mut deferred);
            if matches!(result, Err(Event::Reconcile)) {
                self.blocked = true;
            }
            if let Some(event) = result.unwrap_or_else(Some) {
                let _ = job.reply.try_send(event);
            }
        }
    }

    fn open(&mut self) -> ResultOf<Store> {
        let p = &self.profile;
        let rev = self
            .host
            .retained(p)
            .filter(|v| *v > 0)
            .ok_or(Event::Unavailable)?;
        if self.revision.is_some_and(|old| old != rev) {
            return Err(Event::Reconcile);
        }
        let ep = Store::open_existing(
            &p.directory,
            &self.keys.identity,
            &self.keys.state,
            p.route.local,
            (rev != 1).then_some(p.service.as_str()),
            rev,
        )
        .map_err(|e| {
            if e == Failure::Conflict {
                Event::Reconcile
            } else {
                local(e)
            }
        })?;
        if ep.binding() != &p.local || ep.revision() != rev {
            return Err(Event::Changed);
        }
        if rev != 1 {
            ep.verify_route(&p.local, &p.peer, &p.service)
                .map_err(local)?;
        }
        self.revision = Some(rev);
        Ok(ep)
    }

    fn reconcile(&mut self, ep: &Store) -> ResultOf<()> {
        let rev = self.revision.ok_or(Event::Reconcile)?;
        let next = ep.revision();
        ep.state().map_err(|_| Event::Reconcile)?;
        if next != 1 {
            ep.verify_route(
                &self.profile.local,
                &self.profile.peer,
                &self.profile.service,
            )
            .map_err(|_| Event::Reconcile)?;
        }
        if next < rev
            || (next > rev && !self.host.advance(&self.profile, rev, next))
            || self.host.retained(&self.profile) != Some(next)
        {
            return Err(Event::Reconcile);
        }
        self.revision = Some(next);
        Ok(())
    }

    fn scope(&mut self) -> ResultOf<Scope> {
        let mut version = [0; 32];
        SystemRandom::new()
            .fill(&mut version)
            .map_err(|_| Event::Unavailable)?;
        let scope = Scope {
            route: self.profile.route,
            version,
        };
        Ok(scope)
    }

    fn invitation(&mut self, call: Call, cancel: &Cancel) -> ResultOf<handoff::Invitation> {
        active(cancel)?;
        if self.used.len() >= 4096 {
            return Err(Event::Unavailable);
        }
        let invite = self.host.take_invitation(call).ok_or(Event::MissingInput)?;
        self.consume(invite)
    }

    fn consume(&mut self, invite: handoff::Invitation) -> ResultOf<handoff::Invitation> {
        if self.used.len() >= 4096 {
            return Err(Event::Unavailable);
        }
        if invite.text.is_empty() || invite.text.len() > 32768 {
            return Err(Event::MissingInput);
        }
        let token = hash(invite.text.as_bytes());
        if self.used.contains(&token) {
            return Err(Event::MissingInput);
        }
        self.used.push(token);
        // Keep the reviewed address separate from the token. Transport
        // rechecks the exact socket, expiry and both pins before connecting.
        Ok(invite)
    }

    fn execute(
        &mut self,
        rt: &Runtime,
        rx: &Receiver<Message>,
        job: &Job,
        deferred: &mut Option<Message>,
    ) -> ResultOf<Option<Event>> {
        active(&job.cancel)?;
        if self.blocked {
            return Err(Event::Reconcile);
        }
        let expected = self.current.take();
        let scope = match &job.intent {
            Intent::Inspect { owner, setup } => {
                if *owner != self.profile.route.desktop {
                    return Err(Event::Changed);
                }
                let mut ep = self.open()?;
                if *setup != (ep.state().map_err(local)? == State::Unbound) {
                    return Err(Event::Changed);
                }
                if *setup {
                    let p = &self.profile;
                    let review = ep.review(p.peer.clone(), &p.service).map_err(local)?;
                    if !p.matches(review.bindings()) {
                        return Err(Event::Changed);
                    }
                }
                let scope = self.scope()?;
                self.current = Some(Grant::Compare(scope, *setup));
                return Ok(Some(Event::Candidate(Box::new(scope))));
            }
            Intent::Reopen(s)
            | Intent::Provision(s)
            | Intent::Publish(s)
            | Intent::Transition(s, _)
            | Intent::SealLocally(s, _)
            | Intent::PrepareRemoval(s, _)
            | Intent::ConfirmRemoval(s, _)
            | Intent::Once(s, _) => *s,
        };
        let authorized = match &job.intent {
            Intent::Provision(_) => expected == Some(Grant::Compare(scope, true)),
            Intent::Reopen(_) => expected == Some(Grant::Compare(scope, false)),
            Intent::ConfirmRemoval(_, review) => {
                expected == Some(Grant::Prune(scope, review.selected.len()))
            }
            // Going back discards the UI review. A new operation invalidates
            // that approval without changing the underlying store revision.
            _ => matches!(expected,Some(Grant::Manage(s) | Grant::Prune(s,_)) if s==scope),
        };
        if !authorized {
            return Err(Event::Changed);
        }
        let mut ep = self.open()?;
        active(&job.cancel)?;
        if let Intent::PrepareRemoval(_, count) = job.intent {
            let review = ep.review_prune(count).map_err(local)?;
            let selected = review
                .selected()
                .map(|(id, b)| record(id, b))
                .collect::<ResultOf<_>>()?;
            self.current = Some(Grant::Prune(scope, count));
            return Ok(Some(Event::Reviewed(Box::new(Review { scope, selected }))));
        }
        if let Intent::Once(_, Call::RecoverHead(id)) = job.intent {
            return self.ack(rt, rx, job, deferred, &mut ep, id);
        }
        let result = self.apply(rt, &mut ep, job);
        self.reconcile(&ep)?;
        // A sealed profile stores no transport result. Reopening it always
        // requires reviewing a possible retry, never an inferred first send.
        let mut outgoing = Outgoing::Uncertain;
        let mut status = None;
        match result? {
            Outcome::Local => {}
            Outcome::Send(value) => outgoing = value,
            Outcome::Export(package) => {
                active(&job.cancel)?;
                if !self.host.save_package(package) {
                    return Err(Event::MissingInput);
                }
            }
            Outcome::Receive(delivery) => {
                status = Some(match delivery {
                    Delivery::Empty => Receive::NoHead,
                    Delivery::Accepted(id) | Delivery::Recovered(id) => Receive::AckUncertain(id),
                })
            }
        }
        let snapshot = self.snapshot(&mut ep, outgoing, status)?;
        self.current = Some(Grant::Manage(snapshot.scope));
        Ok(Some(Event::Loaded(Box::new(snapshot))))
    }

    fn apply(&mut self, rt: &Runtime, ep: &mut Store, job: &Job) -> ResultOf<Outcome> {
        let p = &self.profile;
        match &job.intent {
            Intent::Provision(_) => {
                let review = ep.review(p.peer.clone(), &p.service).map_err(local)?;
                if !p.matches(review.bindings()) {
                    return Err(Event::Changed);
                }
                active(&job.cancel)?;
                review.confirm().map_err(local)?;
            }
            Intent::Reopen(_) if ep.state().map_err(local)? != State::Unbound => {}
            Intent::Publish(_) => return ep.publish().map(Outcome::Export).map_err(local),
            Intent::SealLocally(_, body)
                if valid_text(body)
                    && ep.state().map_err(local)? == State::Ready
                    && p.route.local == Role::Sender =>
            {
                let (id, package) = self.host.take_package().ok_or(Event::MissingInput)?;
                if id <= ep.replay_floor().map_err(local)? || !(1..=8192).contains(&package.len()) {
                    return Err(Event::Changed);
                }
                active(&job.cancel)?;
                ep.seal(&package, id, body.as_bytes()).map_err(local)?;
                return Ok(Outcome::Send(Outgoing::Queued));
            }
            Intent::Once(_, call) => match (*call, ep.state().map_err(local)?) {
                (Call::Put(id) | Call::RetrySameWire(id), State::Sealed(current))
                    if id == current =>
                {
                    let invite = self.invitation(*call, &job.cancel)?;
                    once(rt, &job.cancel, ep.put_at(&invite.text, invite.address))?;
                    return Ok(Outcome::Send(Outgoing::Pending));
                }
                (Call::PeekAndAccept, State::Published) => {
                    let invite = self.invitation(*call, &job.cancel)?;
                    return once(rt, &job.cancel, ep.receive_at(&invite.text, invite.address))
                        .map(Outcome::Receive);
                }
                _ => return Err(Event::Changed),
            },
            Intent::ConfirmRemoval(scope, r) if *scope == r.scope => {
                let review = ep.review_prune(r.selected.len()).map_err(local)?;
                if !review
                    .selected()
                    .eq(r.selected.iter().map(|row| (row.id, row.body.as_bytes())))
                {
                    return Err(Event::Changed);
                }
                active(&job.cancel)?;
                review.confirm(&p.peer, &p.service).map_err(local)?;
            }
            Intent::Transition(_, e) => {
                let review = ep.review_transition(e.change).map_err(local)?;
                if !p.matches(review.bindings()) || evidence(&review)? != *e {
                    return Err(Event::Changed);
                }
                active(&job.cancel)?;
                review
                    .confirm(&p.peer, &p.service, e.delivery)
                    .map_err(local)?;
            }
            _ => return Err(Event::Changed),
        }
        Ok(Outcome::Local)
    }

    fn snapshot(
        &mut self,
        ep: &mut Store,
        outgoing: Outgoing,
        status: Option<Receive>,
    ) -> ResultOf<Snapshot> {
        let floor = ep.replay_floor().map_err(local)?;
        let state = ep.state().map_err(local)?;
        let published = state == State::Published;
        let change = match state {
            State::Sealed(_) => Some(Change::Retire),
            State::Opening(_) => Some(Change::Replace),
            State::Accepted(_) => Some(Change::Rotate),
            _ => None,
        };
        let transition = match change.map(|c| ep.review_transition(c)) {
            Some(Ok(review)) if self.profile.matches(review.bindings()) => Some(evidence(&review)?),
            Some(Err(Failure::Full)) | None => None,
            _ => return Err(Event::Changed),
        };
        let contents = match (self.profile.route.local, state) {
            (Role::Sender, State::Ready) => Contents::Send(None),
            (Role::Sender, State::Sealed(id)) => Contents::Send(Some((id, outgoing))),
            (Role::Recipient, state) => {
                let mut rows = Vec::new();
                for id in ep.receipt_ids().map_err(local)? {
                    rows.push(record(id, &ep.read_accepted(id).map_err(local)?)?);
                }
                let receive = match state {
                    State::Ready => Receive::Unpublished,
                    State::Published => Receive::Ready,
                    State::Opening(id) => Receive::Interrupted(id),
                    State::Accepted(id) => Receive::AckUncertain(id),
                    _ => return Err(Event::Changed),
                };
                Contents::Inbox(rows, status.unwrap_or(receive))
            }
            _ => return Err(Event::Changed),
        };
        Ok(Snapshot {
            scope: self.scope()?,
            contents,
            floor,
            published,
            transition,
        })
    }

    // Keep the borrowed authority on this stack for exactly one subsequent
    // action. No serialized token, ID or automatic re-peek can replace it.
    fn ack(
        &mut self,
        rt: &Runtime,
        rx: &Receiver<Message>,
        job: &Job,
        deferred: &mut Option<Message>,
        ep: &mut Store,
        id: u64,
    ) -> ResultOf<Option<Event>> {
        if ep.receipt_ids().map_err(local)?.last() != Some(&id)
            || matches!(ep.state().map_err(local)?, State::Opening(_))
        {
            return Err(Event::Changed);
        }
        let preview = self.snapshot(ep, Outgoing::Uncertain, Some(Receive::AckPending(id)))?;
        let scope = preview.scope;
        let invite = self.invitation(Call::RecoverHead(id), &job.cancel)?;
        let Some(authority) = once(
            rt,
            &job.cancel,
            ep.prepare_ack_at(&invite.text, invite.address),
        )?
        else {
            self.current = Some(Grant::Manage(scope));
            return Ok(Some(Event::Loaded(Box::new(Snapshot {
                contents: match preview.contents {
                    Contents::Inbox(rows, _) => Contents::Inbox(rows, Receive::NoHead),
                    _ => return Err(Event::Changed),
                },
                ..preview
            }))));
        };
        active(&job.cancel)?;
        if job
            .reply
            .try_send(Event::Loaded(Box::new(preview)))
            .is_err()
        {
            return Ok(None);
        }
        let Ok(next) = rx.recv_timeout(Duration::from_secs(90)) else {
            self.current = None;
            return Ok(None);
        };
        let send = match next {
            Message::Work(send) if matches!(send.intent, Intent::Once(s,Call::SendAck(n)) if s==scope && n==id) => {
                send
            }
            other => {
                *deferred = Some(other);
                return Ok(None);
            }
        };
        self.current = None;
        let result = (|| {
            if self.host.retained(&self.profile) != self.revision {
                return Err(Event::Reconcile);
            }
            ep.verify_route(
                &self.profile.local,
                &self.profile.peer,
                &self.profile.service,
            )
            .map_err(local)?;
            let invite = self.invitation(Call::SendAck(id), &send.cancel)?;
            once(
                rt,
                &send.cancel,
                authority.send_at(&invite.text, invite.address),
            )
        })()
        .and_then(|()| {
            self.reconcile(ep)?;
            let snapshot = self.snapshot(ep, Outgoing::Uncertain, Some(Receive::Acknowledged))?;
            self.current = Some(Grant::Manage(snapshot.scope));
            Ok(Event::Loaded(Box::new(snapshot)))
        });
        if matches!(result, Err(Event::Reconcile)) {
            self.blocked = true;
        }
        let _ = send.reply.try_send(result.unwrap_or_else(|e| e));
        Ok(None)
    }
}

fn evidence(review: &irc_mailbox::persistent::Transition<'_>) -> ResultOf<Evidence> {
    let change = review.action();
    let publication = if change == Change::Retire {
        Some(review.publication_used().map_err(local)?.1)
    } else {
        None
    };
    Ok(Evidence {
        change,
        delivery: review.delivery(),
        publication,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Local {
        revision: u64,
    }

    impl Host for Local {
        fn retained(&self, _: &Profile) -> Option<u64> {
            Some(self.revision)
        }
        fn advance(&mut self, _: &Profile, old: u64, new: u64) -> bool {
            assert_eq!(self.revision, old);
            self.revision = new;
            true
        }
        fn take_invitation(&mut self, _: Call) -> Option<handoff::Invitation> {
            panic!("unexpected network intent")
        }
        fn take_package(&mut self) -> Option<(u64, Vec<u8>)> {
            panic!("custody must never provide a package")
        }
        fn save_package(&mut self, _: Vec<u8>) -> bool {
            panic!("wrong role")
        }
    }

    fn key() -> Pin {
        let mut key = [0; 32];
        SystemRandom::new().fill(&mut key).unwrap();
        key
    }

    fn tls(card: &str) -> Pin {
        let display = crate::native::inspect_card(card).unwrap().replace(' ', "");
        std::array::from_fn(|i| u8::from_str_radix(&display[i * 2..i * 2 + 2], 16).unwrap())
    }

    #[test]
    fn stop_before_dispatch_never_polls_a_request() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (stop, pending) = mpsc::sync_channel(1);
        let (_reset, reset) = watch::channel(false);
        let cancel = Cancel { pending, reset };
        stop.send(()).unwrap();
        let outcome = once::<()>(&rt, &cancel, async { panic!("unexpected dispatch") });
        assert!(matches!(outcome, Err(Event::Uncertain)));
    }

    #[test]
    fn handoff_is_one_shot_and_cannot_fall_back_to_custody() {
        let slot = handoff::Slot::default();
        let mut host = slot.wrap(Box::new(Local { revision: 1 }));
        let input = || {
            handoff::Decision::Contact(
                Call::RecoverHead(8),
                handoff::Invitation {
                    address: "127.0.0.1:9000".parse().unwrap(),
                    text: Text::new("test".into()),
                },
            )
        };
        assert!(slot.put(input()));
        assert!(!slot.put(input()));
        assert!(host.take_invitation(Call::SendAck(8)).is_none());
        assert!(host.take_invitation(Call::RecoverHead(8)).is_none());
        assert!(slot.put(input()));
        assert!(host.take_invitation(Call::RecoverHead(8)).is_some());
        assert!(host.take_invitation(Call::RecoverHead(8)).is_none());
        assert!(host.take_package().is_none());
        assert!(host.save_package(vec![1, 2]));
        assert!(!host.save_package(vec![3]));
        assert!(matches!(slot.take(),Some(handoff::Decision::Export(v)) if v==[1,2]));
    }

    #[test]
    fn real_local_store_seals_reopens_and_rejects_stale_or_unverified_changes() {
        let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let dir = || tempfile::tempdir_in(root.path()).unwrap();
        let (a, b, c) = (dir(), dir(), dir());
        let keys = Keys {
            identity: Zeroizing::new(key()),
            state: Zeroizing::new(key()),
        };
        let local = Store::create(
            a.path(),
            &keys.identity,
            &keys.state,
            Role::Sender,
            "test-a",
        )
        .unwrap()
        .binding()
        .clone();
        let mut recipient =
            Store::create(b.path(), &key(), &key(), Role::Recipient, "test-b").unwrap();
        let service = Store::create(c.path(), &key(), &key(), Role::Sender, "test-c")
            .unwrap()
            .binding()
            .card
            .clone();
        let peer = recipient.binding().clone();
        let code = handoff::endpoint(&peer).unwrap();
        assert!(handoff::parse_endpoint(&code) == Some(peer.clone()));
        assert!(handoff::parse_endpoint(&(code + "!")).is_none());
        assert!(handoff::registration(&peer, &peer).is_none());
        assert!(handoff::registration(&local, &peer) == handoff::registration(&peer, &local));
        recipient
            .review(local.clone(), &service)
            .unwrap()
            .confirm()
            .unwrap();
        let package = recipient.publish().unwrap();
        assert!(recipient.verify_route(&peer, &local, &service).is_ok());
        let mut different = local.clone();
        different.pin = peer.pin.clone();
        assert!(recipient.verify_route(&peer, &different, &service).is_err());
        let owner = key();
        let route = Route {
            desktop: owner,
            local: Role::Sender,
            service: tls(&service),
            sender_tls: tls(&local.card),
            recipient_tls: tls(&peer.card),
            sender_mls: hash(&serde_json::to_vec(&local.pin).unwrap()),
            recipient_mls: hash(&serde_json::to_vec(&peer.pin).unwrap()),
        };
        let profile = Profile {
            directory: a.path().to_owned(),
            route,
            local,
            peer,
            service,
        };
        assert!(profile.valid());
        assert!(!route.valid(route.sender_tls));
        let mut panel = Panel::persistent(profile, Some(keys), Box::new(Local { revision: 1 }));
        let mut request = |intent| {
            let (reply, events) = mpsc::sync_channel(1);
            let (_cancel, stop) = mpsc::sync_channel(1);
            panel.host.as_mut().unwrap().start(intent, reply, stop);
            events.recv_timeout(Duration::from_secs(15)).unwrap()
        };
        let Event::Candidate(setup) = request(Intent::Inspect { owner, setup: true }) else {
            panic!()
        };
        let Event::Loaded(ready) = request(Intent::Provision(*setup)) else {
            panic!()
        };
        let public = handoff::Package {
            id: 17,
            bytes: package,
        }
        .encode(Route {
            local: Role::Recipient,
            ..route
        })
        .unwrap();
        let imported = handoff::Package::parse(&public, &ready).unwrap();
        let mut wrong = ready.scope.route;
        wrong.service = key();
        let stale = Snapshot {
            scope: Scope {
                route: wrong,
                ..ready.scope
            },
            contents: Contents::Send(None),
            floor: 0,
            published: false,
            transition: None,
        };
        assert!(handoff::Package::parse(&public, &stale).is_none());
        assert!(
            handoff::Package::parse(
                &public,
                &Snapshot {
                    scope: ready.scope,
                    floor: 17,
                    ..stale
                }
            )
            .is_none()
        );
        assert!(panel.slot.put(handoff::Decision::Seal(imported)));
        let Event::Loaded(sealed) = request(Intent::SealLocally(
            ready.scope,
            Text::new("fixture".into()),
        )) else {
            panic!()
        };
        assert!(matches!(
            sealed.contents,
            Contents::Send(Some((17, Outgoing::Queued)))
        ));
        assert!(matches!(
            request(Intent::Once(ready.scope, Call::Put(17))),
            Event::Changed
        ));
        let Event::Candidate(open) = request(Intent::Inspect {
            owner,
            setup: false,
        }) else {
            panic!()
        };
        let Event::Loaded(reopened) = request(Intent::Reopen(*open)) else {
            panic!()
        };
        assert!(matches!(
            reopened.contents,
            Contents::Send(Some((17, Outgoing::Uncertain)))
        ));
        let mut wrong = reopened.transition.unwrap();
        wrong.delivery.1[0] ^= 1;
        assert!(matches!(
            request(Intent::Transition(reopened.scope, wrong)),
            Event::Changed
        ));
        let Event::Candidate(open) = request(Intent::Inspect {
            owner,
            setup: false,
        }) else {
            panic!()
        };
        let Event::Loaded(again) = request(Intent::Reopen(*open)) else {
            panic!()
        };
        assert!(again.transition == reopened.transition);
        assert_eq!(again.floor, 17);
    }
}
