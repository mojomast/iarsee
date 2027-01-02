use super::*;
use crate::{EndReason, Event};
use tokio::{
    runtime::Handle,
    time::{Duration, timeout},
};

async fn next(service: &mut Service) -> Event {
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(event) = service.poll() {
                return event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("missing native room event")
}

async fn snapshot(service: &mut Service, phase: Phase) -> Box<Snapshot> {
    let Event::Studio(Some(s)) = next(service).await else {
        panic!("missing Studio state")
    };
    assert_eq!(s.phase, phase);
    s
}

async fn connected() -> (Service, Service, String) {
    let rt = Handle::current();
    let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
    a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
    let Event::Invitation(invite) = next(&mut a).await else {
        panic!()
    };
    b.join("b", &invite).unwrap();
    for peer in [&mut a, &mut b] {
        assert!(matches!(next(peer).await, Event::Connected(_)));
    }
    (a, b, invite)
}

async fn share(a: &mut Service, b: &mut Service, project: Project) -> [u8; 16] {
    a.studio(None, Request::Share(project)).unwrap();
    let offer = snapshot(a, Phase::Offered).await;
    let pending = snapshot(b, Phase::Review).await;
    assert_eq!(offer.instance, pending.instance);
    assert!(a.studio_history().is_none() && b.studio_history().is_none());
    b.studio(Some(pending.instance), Request::Approve).unwrap();
    for peer in [a, b] {
        assert_eq!(snapshot(peer, Phase::Active).await.instance, offer.instance);
    }
    offer.instance
}

async fn interrupt(a: &mut Service, b: &mut Service) {
    a.session.as_ref().unwrap().task.abort();
    for peer in [a, b] {
        assert!(matches!(
            next(peer).await,
            Event::Ended(EndReason::Interrupted)
        ));
    }
}

fn restart(old: Service, history: &History) -> Service {
    let credentials = old.save_device().unwrap();
    drop(old);
    let mut fresh = Service::new(&Handle::current());
    assert!(
        fresh
            .stage_studio_history(history, history.clone())
            .is_err()
    );
    fresh.restore_device(&credentials).unwrap();
    assert!(fresh.studio_history().is_none());
    fresh
        .stage_studio_history(history, history.clone())
        .unwrap();
    assert!(fresh.session_binding().is_none() && fresh.poll().is_none());
    assert_eq!(fresh.studio_history().as_ref(), Some(history));
    assert!(
        fresh
            .stage_studio_history(history, history.clone())
            .is_err()
    );
    assert!(
        fresh
            .studio(Some(history.instance), Request::Approve)
            .is_err()
    );
    fresh
}

async fn pair_again(host: &mut Service, guest: &mut Service) {
    let card = guest.card().unwrap();
    host.review_retry_card(&card).unwrap();
    host.retry_host("host", "127.0.0.1", &card).unwrap();
    let Event::Invitation(invite) = next(host).await else {
        panic!()
    };
    guest.review_retry_invite(&invite).unwrap();
    guest.retry_join("guest", &invite).unwrap();
    for peer in [host, guest] {
        assert!(matches!(next(peer).await, Event::Connected(_)));
        assert!(peer.studio_history().is_none());
        assert!(peer.paint(0, 0, 3).is_err());
    }
}

#[tokio::test]
async fn independent_restarts_swap_roles_renew_sync_revoke_and_reverse_share() {
    let (mut a, mut b, original) = connected().await;
    let old = share(&mut a, &mut b, iarsee_studio::bundled_project()).await;
    let increment = || Request::Edit(Edit::Increment { control: 1 });
    a.studio(Some(old), increment()).unwrap();
    assert!(a.studio_history().is_none()); // queued edit
    for peer in [&mut a, &mut b] {
        snapshot(peer, Phase::Active).await;
    }
    // A explicitly saved before B's two votes. Only B can send that suffix.
    let left = a.studio_history().unwrap();
    for option in [0, 1] {
        b.studio(Some(old), Request::Edit(Edit::Vote { control: 2, option }))
            .unwrap();
        for peer in [&mut a, &mut b] {
            snapshot(peer, Phase::Active).await;
        }
    }
    interrupt(&mut a, &mut b).await;
    let right = b.studio_history().unwrap();
    assert_eq!(right.edits[1].len(), 2);
    let mut a = restart(a, &left);
    let mut b = restart(b, &right);
    let attempts = a.retry_attempts_left();
    let preview = a.review_studio_reconciliation(&left, Some(&right)).unwrap();
    assert_eq!(preview.authored_by_peer.missing_locally(), Some(1..=2));
    assert_eq!(
        preview.candidate(),
        b.review_studio_reconciliation(&right, Some(&left))
            .unwrap()
            .candidate()
    );
    let mut stale = left.clone();
    stale.edits[0].clear();
    assert!(
        a.review_studio_reconciliation(&stale, Some(&right))
            .is_err()
    );
    assert_eq!(a.retry_attempts_left(), attempts);
    assert_eq!(a.studio_history().as_ref(), Some(&left));
    assert_eq!(b.studio_history().as_ref(), Some(&right));
    assert!(a.session_binding().is_none() && b.session_binding().is_none());
    assert!(b.review_retry_invite(&original).is_err());
    assert!(b.retry_join("b", &original).is_err());
    let other = Service::new(&Handle::current());
    assert!(a.review_retry_card(&other.card().unwrap()).is_err());
    assert!(
        a.retry_host("a", "127.0.0.1", &other.card().unwrap())
            .is_err()
    );
    pair_again(&mut b, &mut a).await;
    assert!(a.review_studio_reconciliation(&left, Some(&right)).is_err());
    let review = snapshot(&mut a, Phase::Recovery).await;
    let new = Some(review.instance);
    assert_ne!(new, Some(old));
    assert_eq!(review, snapshot(&mut b, Phase::Recovery).await);
    assert_eq!(review.digest, left.digest);
    assert!(review.view.is_none());
    for peer in [&mut a, &mut b] {
        assert_ne!(peer.session_binding().unwrap().room, left.room);
        assert!(peer.studio(Some(old), Request::Approve).is_err());
        assert!(peer.studio(new, Request::Sync).is_err());
        assert!(peer.studio(new, increment()).is_err());
    }
    a.studio(new, Request::Approve).unwrap();
    snapshot(&mut a, Phase::Waiting).await;
    snapshot(&mut b, Phase::Recovery).await;
    assert!(a.studio(new, Request::Sync).is_err());
    b.studio(new, Request::Approve).unwrap();
    for peer in [&mut a, &mut b] {
        snapshot(peer, Phase::Sync).await;
        assert!(peer.studio(new, increment()).is_err());
        assert!(peer.studio_history().is_none());
    }
    a.studio(new, Request::Sync).unwrap();
    snapshot(&mut a, Phase::Receiving).await;
    snapshot(&mut b, Phase::Sync).await;
    b.studio(new, Request::Sync).unwrap();
    let active = snapshot(&mut a, Phase::Active).await;
    assert_eq!(active, snapshot(&mut b, Phase::Active).await);
    assert_eq!(active.progress, [2, 1]);
    assert_eq!(preview.candidate(), active.view.as_ref());
    assert_eq!(a.studio_history().unwrap().edits[0], right.edits[1]);
    assert_eq!(b.studio_history().unwrap().local_actor, 0);
    a.studio(new, Request::Stop).unwrap();
    assert!(a.studio_history().is_none());
    for peer in [&mut a, &mut b] {
        assert!(matches!(next(peer).await, Event::Studio(None)));
        assert!(peer.studio_history().is_none());
        assert!(peer.studio(new, increment()).is_err());
    }
    let mut remix =
        iarsee_studio::Editor::remix(&right.project, "B", "bundled:community-poll-v1", "CC0-1.0")
            .unwrap();
    remix.set_appearance("Independent poll", "#007766").unwrap();
    let returned = share(&mut b, &mut a, remix.project().clone()).await;
    assert_ne!(Some(returned), new);
    let copy = a.studio_history().unwrap();
    assert_eq!(&copy.project, remix.project());
    assert!(copy.edits.iter().all(Vec::is_empty));
    assert_ne!(copy.digest, right.digest);
}

#[tokio::test]
async fn interrupted_renewal_retains_edits_but_drops_each_decision() {
    let (mut a, mut b, _) = connected().await;
    let id = share(&mut a, &mut b, iarsee_studio::bundled_project()).await;
    b.studio(Some(id), Request::Edit(Edit::Increment { control: 1 }))
        .unwrap();
    for peer in [&mut a, &mut b] {
        snapshot(peer, Phase::Active).await;
    }
    interrupt(&mut a, &mut b).await;
    pair_again(&mut a, &mut b).await;
    let first = snapshot(&mut a, Phase::Recovery).await;
    snapshot(&mut b, Phase::Recovery).await;
    a.studio(Some(first.instance), Request::Approve).unwrap();
    snapshot(&mut a, Phase::Waiting).await;
    snapshot(&mut b, Phase::Recovery).await;
    interrupt(&mut a, &mut b).await;
    let (left, right) = (a.studio_history().unwrap(), b.studio_history().unwrap());
    assert_eq!(left.instance, first.instance);
    assert_eq!(left.edits[1].len(), 1);
    let mut a = restart(a, &left);
    let mut b = restart(b, &right);
    pair_again(&mut a, &mut b).await;
    for peer in [&mut a, &mut b] {
        let second = snapshot(peer, Phase::Recovery).await;
        assert_ne!(second.instance, first.instance);
        assert!(peer.studio(Some(first.instance), Request::Approve).is_err());
        assert!(peer.studio(Some(second.instance), Request::Sync).is_err());
    }
}

#[tokio::test]
async fn stale_records_and_different_instances_cannot_resume() {
    let (mut a, mut b, _) = connected().await;
    let old = share(&mut a, &mut b, iarsee_studio::bundled_project()).await;
    let left = a.studio_history().unwrap();
    a.studio(Some(old), Request::Stop).unwrap();
    for peer in [&mut a, &mut b] {
        assert!(matches!(next(peer).await, Event::Studio(None)));
    }
    let latest = share(&mut a, &mut b, left.project.clone()).await;
    interrupt(&mut a, &mut b).await;
    let right = b.studio_history().unwrap();
    assert_ne!(old, latest);
    let mut fresh = Service::new(&Handle::current());
    fresh.restore_device(&a.save_device().unwrap()).unwrap();
    for changed in [
        History {
            instance: latest,
            ..left.clone()
        },
        History {
            room: [8; 32],
            ..left.clone()
        },
        History {
            peer_pin: [7; 32],
            ..left.clone()
        },
        History {
            local_actor: 1,
            ..left.clone()
        },
    ] {
        assert!(fresh.stage_studio_history(&left, changed).is_err());
    }
    for malformed in [
        History {
            digest: [0; 32],
            ..left.clone()
        },
        History {
            edits: [vec![Edit::Increment { control: 2 }], vec![]],
            ..left.clone()
        },
    ] {
        assert!(
            fresh
                .stage_studio_history(&malformed, malformed.clone())
                .is_err()
        );
    }
    assert!(fresh.interrupted_binding().is_none());
    let mut a = restart(a, &left);
    let mut b = restart(b, &right);
    pair_again(&mut a, &mut b).await;
    for peer in [&mut a, &mut b] {
        assert!(matches!(next(peer).await, Event::StudioError(_)));
        assert!(peer.studio(Some(old), Request::Approve).is_err());
        assert!(peer.studio(Some(latest), Request::Approve).is_err());
        assert!(peer.studio_history().is_none());
    }
}
