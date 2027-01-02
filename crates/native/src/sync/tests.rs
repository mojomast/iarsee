use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::{sync::mpsc, time::timeout};

pub(super) fn room() -> Binding {
    Binding {
        owner: [1; 32],
        route: Route::Room {
            room: [2; 32],
            local_pin: [1; 32],
            peer_pin: [3; 32],
        },
        revision: 73,
        version: [4; 32],
        action: Action::RoomReceive,
    }
}

fn mailbox() -> Binding {
    Binding {
        route: Route::Mailbox {
            service: [2; 32],
            sender_tls: [3; 32],
            recipient_tls: [4; 32],
            sender_mls: [5; 32],
            recipient_mls: [6; 32],
            local: MailboxRole::Sender,
        },
        action: Action::MailboxPut { id: 97421 },
        ..room()
    }
}

async fn until(changes: &mut Changes, phase: Phase) -> Health {
    timeout(Duration::from_secs(5), async {
        loop {
            let health = changes.changed().await.expect("driver exited");
            if health.phase == phase {
                return health;
            }
        }
    })
    .await
    .expect("missing health transition")
}

#[test]
fn reject_cross_role_cross_route_and_empty_bindings() {
    let mut mail = mailbox();
    assert!(mail.valid());
    mail.action = Action::MailboxPeek;
    assert!(!mail.valid());
    if let Route::Mailbox { local, .. } = &mut mail.route {
        *local = MailboxRole::Recipient;
    }
    assert!(mail.valid());
    for invalid in [
        Binding {
            revision: 0,
            ..room()
        },
        Binding {
            version: [0; 32],
            ..room()
        },
        Binding {
            owner: [3; 32],
            ..room()
        },
        Binding {
            action: Action::MailboxPeek,
            ..room()
        },
        Binding {
            action: Action::RoomSend { sequence: 0 },
            ..room()
        },
        Binding {
            action: Action::RoomReceive,
            ..mail
        },
        Binding {
            owner: [2; 32],
            ..mail
        },
        Binding {
            action: Action::MailboxPut { id: 0 },
            ..mailbox()
        },
    ] {
        assert!(!invalid.valid());
    }
}

#[tokio::test]
async fn opt_in_and_a_distinct_bound_wake_are_both_required() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut supervisor = Supervisor::new(&Handle::current(), move |attempt: Attempt| {
        count.fetch_add(1, Ordering::SeqCst);
        async move {
            assert!(attempt.binding() == room());
            assert_eq!(attempt.number(), 1);
            attempt.authorize(room()).unwrap();
            assert_eq!(attempt.authorize(room()), Err(Refusal::Busy));
            Outcome::Finished
        }
    });
    let mut events = supervisor.subscribe();
    tokio::task::yield_now().await;
    assert_eq!(supervisor.health(), Health::default());
    assert_eq!(
        supervisor.approve(room(), Duration::ZERO).err(),
        Some(Refusal::Invalid)
    );
    assert_eq!(
        supervisor
            .approve(room(), MAX_LIFETIME + Duration::from_secs(1))
            .err(),
        Some(Refusal::Invalid)
    );
    let token = supervisor.approve(room(), MAX_LIFETIME).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(supervisor.health().phase, Phase::Armed);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    supervisor.wake(&token, room()).unwrap();
    assert_eq!(supervisor.wake(&token, room()), Err(Refusal::Busy));
    let done = until(&mut events, Phase::Finished).await;
    assert_eq!(done.starts, 1);
    assert!(!done.may_have_sent);
    assert_eq!(supervisor.wake(&token, room()), Err(Refusal::Stale));
    supervisor.shutdown().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn changed_host_evidence_revokes_the_approval_before_contact() {
    let mut supervisor = Supervisor::new(&Handle::current(), |attempt: Attempt| async move {
        let changed = Binding {
            version: [9; 32],
            ..mailbox()
        };
        assert_eq!(attempt.authorize(changed), Err(Refusal::Stale));
        assert!(!attempt.is_current());
        Outcome::Finished
    });
    let mut changes = supervisor.subscribe();
    let mut rerouted = mailbox();
    if let Route::Mailbox { service, .. } = &mut rerouted.route {
        *service = [8; 32];
    }
    for current in [
        rerouted,
        Binding {
            owner: [7; 32],
            ..mailbox()
        },
        Binding {
            revision: 74,
            ..mailbox()
        },
        Binding {
            action: Action::MailboxPut { id: 97422 },
            ..mailbox()
        },
    ] {
        let id = supervisor.approve(mailbox(), MAX_LIFETIME).unwrap();
        assert_eq!(supervisor.wake(&id, current), Err(Refusal::Stale));
        assert_eq!(supervisor.health().starts, 0);
    }
    let id = supervisor.approve(mailbox(), MAX_LIFETIME).unwrap();
    supervisor.wake(&id, mailbox()).unwrap();
    let health = until(&mut changes, Phase::Attention(Reason::Changed)).await;
    assert_eq!(health.starts, 1);
    assert!(!health.may_have_sent);
    supervisor.shutdown().await;
}

#[tokio::test]
async fn a_real_timer_retries_once_then_stops_on_changed_authority() {
    let mut supervisor = Supervisor::new(&Handle::current(), |attempt: Attempt| async move {
        if attempt.number() == 1 {
            return Outcome::Transient;
        }
        let changed = Binding {
            revision: 74,
            ..room()
        };
        assert_eq!(attempt.authorize(changed), Err(Refusal::Stale));
        Outcome::Stop
    });
    let mut changes = supervisor.subscribe();
    let id = supervisor.approve(room(), MAX_LIFETIME).unwrap();
    let start = Instant::now();
    supervisor.wake(&id, room()).unwrap();
    until(&mut changes, Phase::Backoff).await;
    assert_eq!(supervisor.wake(&id, room()), Err(Refusal::Busy));
    let health = until(&mut changes, Phase::Attention(Reason::Changed)).await;
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(health.starts, 2);
    supervisor.shutdown().await;
}

#[tokio::test]
async fn ambiguous_or_exposed_sends_never_reschedule_or_report_receipt() {
    for binding in [
        mailbox(),
        Binding {
            action: Action::RoomSend { sequence: 97421 },
            ..room()
        },
    ] {
        for result in [Outcome::Transient, Outcome::Ambiguous, Outcome::Stop] {
            let mut supervisor =
                Supervisor::new(&Handle::current(), move |attempt: Attempt| async move {
                    attempt.authorize(binding).unwrap();
                    result
                });
            let mut changes = supervisor.subscribe();
            let id = supervisor.approve(binding, MAX_LIFETIME).unwrap();
            supervisor.wake(&id, binding).unwrap();
            let health = until(&mut changes, Phase::Attention(Reason::Uncertain)).await;
            assert_eq!(health.starts, 1);
            assert!(health.may_have_sent);
            assert_eq!(
                format!("{health:?}"),
                "Health { phase: Attention(Uncertain), starts: 1, may_have_sent: true }"
            );
            assert_eq!(supervisor.wake(&id, binding), Err(Refusal::Stale));
            supervisor.shutdown().await;
        }
    }
}

struct Dropped(mpsc::UnboundedSender<()>);
impl Drop for Dropped {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[tokio::test]
async fn pause_cancel_and_shutdown_drop_flights_and_reject_old_tokens() {
    let (started, mut attempts) = mpsc::unbounded_channel();
    let (dropped, mut drops) = mpsc::unbounded_channel();
    let mut supervisor = Supervisor::new(&Handle::current(), move |attempt: Attempt| {
        let guard = Dropped(dropped.clone());
        let started = started.clone();
        async move {
            let _guard = guard;
            started.send(attempt).ok().unwrap();
            std::future::pending::<Outcome>().await
        }
    });
    let mut previous = None;
    for phase in [Phase::Paused, Phase::Cancelled, Phase::Shutdown] {
        let id = supervisor.approve(mailbox(), MAX_LIFETIME).unwrap();
        if let Some(old) = previous {
            assert_eq!(supervisor.wake(&old, mailbox()), Err(Refusal::Stale));
        }
        supervisor.wake(&id, mailbox()).unwrap();
        let attempt = timeout(Duration::from_secs(2), attempts.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(attempt.is_current());
        attempt.authorize(mailbox()).unwrap();
        match phase {
            Phase::Paused => supervisor.pause(),
            Phase::Cancelled => supervisor.cancel(),
            _ => supervisor.stop(),
        }
        assert!(!attempt.is_current());
        assert!(attempt.authorize(mailbox()).is_err());
        assert_eq!(supervisor.health().phase, phase);
        assert!(supervisor.health().may_have_sent);
        timeout(Duration::from_secs(2), drops.recv())
            .await
            .unwrap()
            .unwrap();
        previous = Some(id);
    }
    assert_eq!(
        supervisor.approve(room(), MAX_LIFETIME).err(),
        Some(Refusal::Shutdown)
    );
    supervisor.shutdown().await;
}

#[tokio::test]
async fn queued_cancellation_and_drop_are_fail_closed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut supervisor = Supervisor::new(&Handle::current(), move |_: Attempt| {
        count.fetch_add(1, Ordering::SeqCst);
        async { Outcome::Stop }
    });
    let mut events = supervisor.subscribe();
    let id = supervisor.approve(room(), MAX_LIFETIME).unwrap();
    supervisor.wake(&id, room()).unwrap();
    supervisor.cancel();
    tokio::task::yield_now().await;
    assert_eq!(supervisor.health().phase, Phase::Cancelled);
    drop(supervisor);
    until(&mut events, Phase::Shutdown).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
