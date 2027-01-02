use super::studio::{Phase, Request};
use super::{EndReason, Event, Panel, Service};
use std::time::Duration;
use tokio::{runtime::Handle, time::sleep};

async fn next(service: &mut Service) -> Event {
    loop {
        if let Some(event) = service.poll() {
            return event;
        }
        sleep(Duration::from_millis(2)).await;
    }
}

async fn approve_blank_board(a: &mut Service, b: &mut Service) {
    a.allow(Panel::Board, true).unwrap();
    for device in [&mut *a, &mut *b] {
        assert!(matches!(next(device).await, Event::Apps(s) if s.board.is_none()));
        assert!(device.paint(0, 0, 1).is_err());
    }
    b.allow(Panel::Board, true).unwrap();
    for device in [a, b] {
        assert!(matches!(next(device).await, Event::Apps(s) if s.board == Some([0; 256])));
    }
}

#[tokio::test]
async fn interrupted_peers_can_swap_roles_without_replaying_text_or_grants() {
    tokio::time::timeout(Duration::from_secs(15), swap_roles())
        .await
        .expect("loopback reconnect deadline");
}

async fn swap_roles() {
    let rt = Handle::current();
    let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
    a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
    let Event::Invitation(original) = next(&mut a).await else {
        panic!("missing original invitation")
    };
    b.join("b", &original).unwrap();
    for device in [&mut a, &mut b] {
        assert!(matches!(next(device).await, Event::Connected(_)));
    }
    let prior = a.session_binding().unwrap();
    approve_blank_board(&mut a, &mut b).await;
    a.paint(0, 0, 3).unwrap();
    for device in [&mut a, &mut b] {
        assert!(matches!(next(device).await, Event::Apps(s) if s.board.unwrap()[0] == 3));
    }
    // On this single-thread runtime neither queued command can run before
    // cancellation. Aborting only this worker also interrupts the remote end.
    assert_eq!(a.send("old").unwrap(), 1);
    a.paint(1, 0, 4).unwrap();
    a.session.as_ref().unwrap().task.abort();
    for device in [&mut a, &mut b] {
        assert!(matches!(
            next(device).await,
            Event::Ended(EndReason::Interrupted)
        ));
        assert!(device.interrupted_binding().unwrap().room == prior.room);
    }
    let card = a.card().unwrap();
    b.review_retry_card(&card).unwrap();
    b.retry_host("new host", "127.0.0.1", &card).unwrap();
    let Event::Invitation(fresh) = next(&mut b).await else {
        panic!("missing reconnect invitation")
    };
    a.review_retry_invite(&fresh).unwrap();
    a.retry_join("new guest", &fresh).unwrap();
    for device in [&mut a, &mut b] {
        assert!(matches!(next(device).await, Event::Connected(_)));
        assert!(device.interrupted_binding().is_none());
        assert!(device.paint(0, 0, 1).is_err());
    }
    let current = a.session_binding().unwrap();
    assert!(current.room != prior.room && current.room == b.session_binding().unwrap().room);
    assert!(current.local_pin == prior.local_pin && current.peer_pin == prior.peer_pin);
    assert_eq!(a.send("fresh").unwrap(), 1);
    assert!(matches!(next(&mut b).await, Event::Text(t) if t == "fresh"));
    assert!(matches!(next(&mut a).await, Event::Submitted(1)));
    assert!(matches!(next(&mut a).await, Event::Acknowledged(1)));
    approve_blank_board(&mut a, &mut b).await;
    b.leave();
    assert!(matches!(
        next(&mut a).await,
        Event::Ended(EndReason::PeerLeft)
    ));
    assert!(a.interrupted_binding().is_none());
}

#[tokio::test]
async fn interrupted_stop_prevents_one_sided_recovery() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let rt = Handle::current();
        let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
        a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
        let Event::Invitation(invite) = next(&mut a).await else { panic!() };
        b.join("b", &invite).unwrap();
        for peer in [&mut a, &mut b] {
            assert!(matches!(next(peer).await, Event::Connected(_)));
        }
        let share = || Request::Share(iarsee_studio::bundled_project());
        a.studio(None, share()).unwrap();
        assert!(a.studio(None, share()).is_err());
        let Event::Studio(Some(offer)) = next(&mut a).await else { panic!() };
        let id = Some(offer.instance);
        assert!(matches!(next(&mut b).await, Event::Studio(Some(s)) if s.phase == Phase::Review));
        b.studio(id, Request::Approve).unwrap();
        assert!(b.studio(id, Request::Approve).is_err());
        for peer in [&mut a, &mut b] {
            assert!(matches!(next(peer).await, Event::Studio(Some(s)) if s.phase == Phase::Active));
        }
        // Abort before the queued Stop reaches the peer.
        a.studio(id, Request::Stop).unwrap();
        assert!(a.studio_pending());
        assert!(a.studio(None, share()).is_err());
        a.session.as_ref().unwrap().task.abort();
        for peer in [&mut a, &mut b] {
            assert!(matches!(next(peer).await, Event::Ended(EndReason::Interrupted)));
        }
        b.retry_host("b", "127.0.0.1", &a.card().unwrap()).unwrap();
        let Event::Invitation(invite) = next(&mut b).await else { panic!() };
        a.retry_join("a", &invite).unwrap();
        for peer in [&mut a, &mut b] {
            assert!(matches!(next(peer).await, Event::Connected(_)));
            assert!(matches!(next(peer).await, Event::StudioError(e) if e.contains("did not match")));
            assert!(peer.studio(id, Request::Approve).is_err());
        }
        a.studio(None, share()).unwrap();
        assert!(matches!(next(&mut b).await, Event::Studio(Some(s)) if s.phase == Phase::Review && Some(s.instance) != id));
        let Event::Studio(Some(fresh)) = next(&mut a).await else { panic!() };
        assert!(!a.studio_pending());
        // Stop overtakes the queued approval. Neither its own result nor
        // a crossed peer update may release the outstanding approval.
        let fresh_id = Some(fresh.instance);
        b.studio(fresh_id, Request::Approve).unwrap();
        b.studio(fresh_id, Request::Stop).unwrap();
        assert!(matches!(next(&mut b).await, Event::Studio(None)));
        assert!(b.studio_pending());
        assert!(b.studio(None, share()).is_err());
        assert!(matches!(next(&mut b).await, Event::StudioError(_)));
        assert!(!b.studio_pending());
    }).await.expect("interrupted Stop deadline");
}
