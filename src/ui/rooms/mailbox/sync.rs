//! One explicitly reviewed recipient check. The leased worker keeps the
//! supervisor alive through reconciliation. No approval survives the job.

use super::{
    adapter::{Call, Contents, Event, ITEMS, Intent, Pin, Receive, Role, Scope, Snapshot},
    handoff::Invitation,
    worker,
};
use iarsee_native::sync::{
    Action, Approval, Attempt, Binding, Changes, Health, MailboxRole, Outcome, Phase, Refusal,
    Route, Supervisor,
};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
    time::Instant,
};

pub(super) fn eligible(snapshot: &Snapshot) -> bool {
    snapshot.scope.route.local == Role::Recipient
        && snapshot.scope.route.valid(snapshot.scope.route.desktop)
        && snapshot.published
        && snapshot.transition.is_none()
        && matches!(&snapshot.contents,
            Contents::Inbox(rows, Receive::Ready | Receive::NoHead | Receive::Acknowledged)
                if rows.len() < ITEMS)
}

/// Host observation after checking owner, receive permission, pause state,
/// lease and the worker's current Manage grant. `revision` is the independently
/// retained custody revision, never `Snapshot::floor` or a UI generation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Current {
    scope: Scope,
    revision: u64,
}

impl Current {
    pub(super) fn new(owner: Pin, scope: Scope, revision: u64, call: Call) -> Option<Self> {
        (call == Call::PeekAndAccept
            && scope.route.local == Role::Recipient
            && scope.route.valid(owner)
            && scope.version != [0; 32]
            && revision != 0)
            .then_some(Self { scope, revision })
    }

    pub(super) fn binding(self) -> Binding {
        let r = self.scope.route;
        Binding {
            owner: r.desktop,
            route: Route::Mailbox {
                service: r.service,
                sender_tls: r.sender_tls,
                recipient_tls: r.recipient_tls,
                sender_mls: r.sender_mls,
                recipient_mls: r.recipient_mls,
                local: MailboxRole::Recipient,
            },
            revision: self.revision,
            version: self.scope.version,
            action: Action::MailboxPeek,
        }
    }
}

/// Result of one worker call after local reconciliation. Private `Event`s
/// stay in the coordinator's owner- and generation-checked UI channel.
pub(super) enum Completion {
    Finished,
    Refused,
    Uncertain,
}

/// Move all fields together to the exclusive worker. Recheck `attempt.is_current()`,
/// the exact grant and revision under the lease immediately before contact.
/// Keep the existing one-use invitation ledger and `receive_at` checks.
/// A disconnected cancel channel also means stop. Never chain recovery or ACK.
pub(super) struct Request {
    pub(super) intent: Intent,
    pub(super) invitation: Invitation,
    pub(super) revision: u64,
    pub(super) attempt: Attempt,
    pub(super) cancel: mpsc::Receiver<()>,
    pub(super) reply: oneshot::Sender<Completion>,
}

/// Both hooks must be nonblocking. `current` must read independent live
/// authorization, returning None on revocation, busy, uncertainty or mismatch.
/// `start` queues exactly this request or refuses it. Never fetch an invite.
pub(super) trait Worker: Send + 'static {
    fn current(&mut self) -> Option<Current>;
    fn start(&mut self, request: Request);
}

struct CancelOnDrop(Option<mpsc::SyncSender<()>>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.try_send(());
        }
    }
}

fn checked(invitation: Invitation, expected: Current) -> Option<Invitation> {
    let address = invitation.address;
    let parsed = Invitation::parse(invitation.text, expected.scope.route)?;
    (parsed.address == address).then_some(parsed)
}

struct Dispatch<W> {
    worker: W,
    expected: Current,
    slot: Arc<Mutex<Option<Invitation>>>,
}

impl<W: Worker> iarsee_native::sync::Dispatch for Dispatch<W> {
    async fn dispatch(&mut self, attempt: Attempt) -> Outcome {
        let input = self.slot.lock().ok().and_then(|mut slot| slot.take());
        let Some(invitation) = input.and_then(|i| checked(i, self.expected)) else {
            return Outcome::Stop;
        };
        let Some(current) = self.worker.current() else {
            return Outcome::Stop;
        };
        let (reply, result) = oneshot::channel();
        let (tx, cancel) = mpsc::sync_channel(1);
        let mut guard = CancelOnDrop(Some(tx));
        if attempt.authorize(current.binding()).is_err() {
            return Outcome::Stop;
        }
        self.worker.start(Request {
            intent: Intent::Once(current.scope, Call::PeekAndAccept),
            invitation,
            revision: current.revision,
            attempt,
            cancel,
            reply,
        });
        let completion = result.await;
        if completion.is_ok() {
            guard.0 = None;
        }
        match completion {
            Ok(Completion::Finished) => Outcome::Finished,
            Ok(Completion::Refused) => Outcome::Stop,
            Ok(Completion::Uncertain) | Err(_) => Outcome::Ambiguous,
        }
    }
}

pub(super) struct ReceiveSync {
    supervisor: Supervisor,
    approval: Option<Approval>,
    expected: Current,
    address: SocketAddr,
    digest: Pin,
    slot: Arc<Mutex<Option<Invitation>>>,
}

impl ReceiveSync {
    /// Only after a separate user opt-in and the panel's exact preview check.
    /// No invitation is copied into the driver and no worker operation begins.
    pub(super) fn opt_in(
        runtime: &Handle,
        worker: impl Worker,
        expected: Current,
        approved: Scope,
        reviewed: &Invitation,
        lifetime: Duration,
    ) -> Result<Self, Refusal> {
        if approved != expected.scope {
            return Err(Refusal::Invalid);
        }
        let slot = Arc::new(Mutex::new(None));
        let mut supervisor = Supervisor::new(
            runtime,
            Dispatch {
                worker,
                expected,
                slot: slot.clone(),
            },
        );
        let approval = supervisor.approve(expected.binding(), lifetime)?;
        Ok(Self {
            supervisor,
            approval: Some(approval),
            expected,
            address: reviewed.address,
            digest: worker::hash(reviewed.text.as_bytes()),
            slot,
        })
    }

    /// One explicit event for this review. Move the original invitation out
    /// of the panel; never publish it to the shared manual handoff slot.
    pub(super) fn wake(&mut self, current: Current, invitation: Invitation) -> Result<(), Refusal> {
        let approval = self.approval.take().ok_or(Refusal::Stale)?;
        if current != self.expected
            || self.address != invitation.address
            || self.digest != worker::hash(invitation.text.as_bytes())
        {
            self.cancel();
            return Err(Refusal::Stale);
        }
        let Some(invitation) = checked(invitation, current) else {
            self.cancel();
            return Err(Refusal::Invalid);
        };
        {
            let mut slot = self.slot.lock().map_err(|_| Refusal::Stale)?;
            *slot = Some(invitation);
        }
        let result = self.supervisor.wake(&approval, current.binding());
        if result.is_err() {
            self.clear();
        }
        result
    }

    pub(super) fn health(&self) -> Health {
        self.supervisor.health()
    }
    pub(super) fn subscribe(&self) -> Changes {
        self.supervisor.subscribe()
    }

    /// Call on every policy, profile, lease or snapshot change. An unknown
    /// current observation revokes the pending action. No automatic resume.
    pub(super) fn revalidate(&mut self, current: Option<Current>) {
        if current != Some(self.expected) {
            self.cancel();
        }
    }

    fn clear(&mut self) {
        self.approval = None;
        if let Ok(mut slot) = self.slot.lock() {
            slot.take();
        }
    }

    pub(super) fn pause(&mut self) {
        self.supervisor.pause();
        self.clear();
    }

    pub(super) fn cancel(&mut self) {
        self.supervisor.cancel();
        self.clear();
    }

    pub(super) async fn shutdown(mut self) {
        self.supervisor.stop();
        self.clear();
        self.supervisor.shutdown().await;
    }
}

// The worker owns this grant exclusively while waiting for dispatch. Reset
// and Pending drop can revoke it without waiting for the worker thread.
struct Rendezvous {
    grant: Current,
    stop: watch::Receiver<bool>,
    ready: Option<oneshot::Sender<Request>>,
}

impl Worker for Rendezvous {
    fn current(&mut self) -> Option<Current> {
        (!*self.stop.borrow() && self.stop.has_changed().is_ok()).then_some(self.grant)
    }
    fn start(&mut self, request: Request) {
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(request);
        }
    }
}

/// Single handoff to the already leased thread. Never block the desktop
/// executor on database operations or a synchronous worker reply.
pub(super) async fn begin(
    runtime: &Handle,
    approved: Scope,
    grant: Current,
    invitation: Invitation,
    stop: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> Result<(ReceiveSync, Request), Event> {
    let lifetime = deadline.saturating_duration_since(Instant::now());
    if lifetime.is_zero() || *stop.borrow() {
        return Err(Event::Changed);
    }
    let (ready, request) = oneshot::channel();
    let worker = Rendezvous {
        grant,
        stop: stop.clone(),
        ready: Some(ready),
    };
    let mut supervisor =
        ReceiveSync::opt_in(runtime, worker, grant, approved, &invitation, lifetime)
            .map_err(|_| Event::Changed)?;
    supervisor
        .wake(grant, invitation)
        .map_err(|_| Event::MissingInput)?;
    let mut changes = supervisor.subscribe();
    let request = tokio::select! {
        biased;
        _ = stop.changed() => Err(Event::Changed),
        _ = tokio::time::sleep_until(deadline) => Err(Event::Changed),
        _ = terminal(&supervisor, &mut changes) => Err(Event::Changed),
        result = request => result.map_err(|_| Event::Unavailable),
    }?;
    Ok((supervisor, request))
}

async fn terminal(supervisor: &ReceiveSync, changes: &mut Changes) -> Phase {
    let mut phase = supervisor.health().phase;
    while matches!(
        phase,
        Phase::Armed | Phase::Queued | Phase::Running | Phase::Backoff
    ) {
        let Some(next) = changes.changed().await else {
            return Phase::Shutdown;
        };
        phase = next.phase;
    }
    phase
}

impl ReceiveSync {
    pub(super) async fn finish(
        mut self,
        reply: oneshot::Sender<Completion>,
        completion: Completion,
        stop: &mut watch::Receiver<bool>,
        deadline: Instant,
    ) -> bool {
        let mut changes = self.subscribe();
        if *stop.borrow() || reply.send(completion).is_err() {
            self.pause();
            return false;
        }
        let finished = tokio::select! {
            biased;
            _ = stop.changed() => false,
            _ = tokio::time::sleep_until(deadline) => false,
            phase = terminal(&self, &mut changes) => phase == Phase::Finished,
        };
        if !finished {
            self.revalidate(None);
        }
        let _ = tokio::time::timeout_at(deadline, self.shutdown()).await;
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::super::adapter::{Route as DesktopRoute, Text};
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use iarsee_native::sync::{Phase, Reason};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::{sync::mpsc as channel, time::timeout};

    const LIMIT: Duration = Duration::from_secs(2);

    struct Fixture {
        current: Option<Current>,
        requests: channel::UnboundedSender<Request>,
    }

    impl Worker for Fixture {
        fn current(&mut self) -> Option<Current> {
            self.current
        }
        fn start(&mut self, request: Request) {
            assert!(self.requests.send(request).is_ok());
        }
    }

    // A throwaway card and a synthetic invitation for a nonexistent endpoint.
    // No listener, dial, persistent profile or real worker is involved.
    fn review() -> (Current, Snapshot, Invitation) {
        let service = iarsee_direct::Device::generate().unwrap();
        let route = DesktopRoute {
            desktop: [1; 32],
            service: service.fingerprint(),
            sender_tls: [2; 32],
            recipient_tls: [3; 32],
            sender_mls: [4; 32],
            recipient_mls: [5; 32],
            local: Role::Recipient,
        };
        let scope = Scope {
            route,
            version: [6; 32],
        };
        let current = Current::new(route.desktop, scope, 11, Call::PeekAndAccept).unwrap();
        let snapshot = Snapshot {
            scope,
            contents: Contents::Inbox(vec![], Receive::Ready),
            floor: 55,
            published: true,
            transition: None,
        };
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 60;
        let nonce = [7u8; 32];
        let body = serde_json::json!({
            "version":1, "address":"127.0.0.1:9", "cert":service.card(),
            "guest":route.recipient_tls, "expires":expires, "nonce":nonce
        });
        let text = Text::new(format!(
            "iarsee-room-v1.{}",
            URL_SAFE_NO_PAD.encode(body.to_string())
        ));
        (current, snapshot, Invitation::parse(text, route).unwrap())
    }

    fn arm(
        expected: Current,
        snapshot: &Snapshot,
        reviewed: &Invitation,
        current: Option<Current>,
    ) -> (ReceiveSync, channel::UnboundedReceiver<Request>) {
        let (requests, rx) = channel::unbounded_channel();
        let bridge = ReceiveSync::opt_in(
            &Handle::current(),
            Fixture { current, requests },
            expected,
            snapshot.scope,
            reviewed,
            Duration::from_secs(30),
        )
        .unwrap();
        (bridge, rx)
    }

    async fn wait(changes: &mut Changes, phase: Phase) {
        timeout(LIMIT, async {
            while changes.changed().await.unwrap().phase != phase {}
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn only_an_eligible_published_recipient_can_opt_in() {
        let (_, mut snapshot, _) = review();
        let scope = snapshot.scope;
        let owner = scope.route.desktop;
        for call in [
            Call::Put(1),
            Call::RetrySameWire(1),
            Call::SendAck(1),
            Call::RecoverHead(1),
        ] {
            assert!(Current::new(owner, scope, 11, call).is_none());
        }
        assert!(Current::new([9; 32], scope, 11, Call::PeekAndAccept).is_none());
        assert!(Current::new(owner, scope, 0, Call::PeekAndAccept).is_none());
        let mut sender = scope;
        sender.route.local = Role::Sender;
        assert!(Current::new(owner, sender, 11, Call::PeekAndAccept).is_none());
        for state in [
            Receive::Unpublished,
            Receive::Interrupted(2),
            Receive::AckPending(2),
            Receive::AckUncertain(2),
        ] {
            snapshot.contents = Contents::Inbox(vec![], state);
            assert!(!eligible(&snapshot));
        }
    }

    #[tokio::test]
    async fn one_review_one_receive_no_follow_up_even_when_uncertain() {
        for (reply, phase) in [
            (Completion::Finished, Phase::Finished),
            (Completion::Refused, Phase::Attention(Reason::Stopped)),
            (Completion::Uncertain, Phase::Attention(Reason::Uncertain)),
        ] {
            let (current, snapshot, invitation) = review();
            let (mut bridge, mut rx) = arm(current, &snapshot, &invitation, Some(current));
            let mut changes = bridge.subscribe();
            tokio::task::yield_now().await;
            assert_eq!(bridge.health().phase, Phase::Armed);
            assert!(rx.try_recv().is_err());
            let address = invitation.address;
            bridge.wake(current, invitation).unwrap();
            let job = timeout(LIMIT, rx.recv()).await.unwrap().unwrap();
            assert!(
                matches!(job.intent,Intent::Once(s,Call::PeekAndAccept) if s == snapshot.scope)
            );
            assert_eq!(job.revision, 11);
            assert!(job.invitation.address == address);
            assert!(job.attempt.is_current());
            assert_eq!(job.attempt.authorize(current.binding()), Err(Refusal::Busy));
            assert_eq!(bridge.wake(current, job.invitation), Err(Refusal::Stale));
            assert!(job.reply.send(reply).is_ok());
            wait(&mut changes, phase).await;
            assert!(!job.attempt.is_current());
            assert_eq!(bridge.health().starts, 1);
            assert!(rx.try_recv().is_err());
            bridge.shutdown().await;
        }
    }

    #[tokio::test]
    async fn stale_worker_observation_and_swapped_destination_fail_closed() {
        let (current, snapshot, mut invitation) = review();
        let (mut bridge, mut rx) = arm(current, &snapshot, &invitation, Some(current));
        invitation.address.set_port(10);
        assert_eq!(bridge.wake(current, invitation), Err(Refusal::Stale));
        bridge.shutdown().await;
        assert!(rx.try_recv().is_err());

        for change in 0..3 {
            let (current, snapshot, invitation) = review();
            let mut stale = current;
            match change {
                0 => stale.revision += 1,
                1 => stale.scope.version[31] ^= 1,
                _ => stale.scope.route.sender_mls[31] ^= 1,
            }
            let (mut bridge, mut rx) = arm(current, &snapshot, &invitation, Some(stale));
            let mut changes = bridge.subscribe();
            bridge.wake(current, invitation).unwrap();
            wait(&mut changes, Phase::Attention(Reason::Changed)).await;
            assert!(rx.try_recv().is_err());
            bridge.shutdown().await;
        }
    }

    #[tokio::test]
    async fn pause_and_revocation_cancel_the_worker_and_invalidate_late_results() {
        for pause in [true, false] {
            let (current, snapshot, invitation) = review();
            let (mut bridge, mut rx) = arm(current, &snapshot, &invitation, Some(current));
            bridge.wake(current, invitation).unwrap();
            let job = timeout(LIMIT, rx.recv()).await.unwrap().unwrap();
            if pause {
                bridge.pause();
            } else {
                bridge.revalidate(None);
            }
            assert!(!job.attempt.is_current());
            assert_eq!(
                bridge.health().phase,
                if pause {
                    Phase::Paused
                } else {
                    Phase::Cancelled
                }
            );
            bridge.shutdown().await;
            assert!(job.cancel.try_recv().is_ok());
            assert!(job.reply.send(Completion::Finished).is_err());
        }
    }
}
