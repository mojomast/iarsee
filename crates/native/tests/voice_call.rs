//! In-process synthetic peers. Every listener uses the IPv4 loopback address.
use iarsee_native::voice::{Endpoint, Error, Invitation, Phase, Snapshot};
use std::{
    thread,
    time::{Duration, Instant},
};

fn wait(endpoint: &Endpoint, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = endpoint.snapshot();
        if ready(&s) {
            return s;
        }
        assert!(
            s.phase != Phase::Ended && Instant::now() < deadline,
            "unexpected voice state {:?}, error {:?}, sent {}, played {}",
            s.phase,
            s.error,
            s.sent,
            s.played,
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn invitation(endpoint: &Endpoint) -> Invitation {
    wait(endpoint, |s| s.invitation.is_some())
        .invitation
        .unwrap()
}

#[test]
fn pinned_opus_round_trip_requires_consent_and_fresh_presses() {
    let mut a = Endpoint::new().unwrap();
    let mut b = Endpoint::new().unwrap();
    let mut other = Endpoint::new().unwrap();
    assert_eq!(a.host(&a.card()), Err(Error::Identity));
    a.host(&b.card()).unwrap();
    let invite = invitation(&a);
    assert_eq!(other.answer(&invite, &a.card()), Err(Error::Identity));
    assert_eq!(b.answer(&invite, &other.card()), Err(Error::Identity));
    assert_eq!(b.snapshot().phase, Phase::Idle);
    assert_eq!(a.snapshot().sent, 0);
    a.push_to_talk(true);
    b.answer(&invite, &a.card()).unwrap();
    for endpoint in [&a, &b] {
        let active = wait(endpoint, |s| s.phase == Phase::Active);
        assert!(active.muted && !active.transmitting);
        assert!(active.invitation.is_none());
        assert_eq!((active.sent, active.played), (0, 0));
    }

    a.set_muted(false);
    a.push_to_talk(true);
    assert!(!a.snapshot().transmitting);
    a.push_to_talk(false);
    a.push_to_talk(true);
    wait(&b, |s| s.played >= 3 && s.peak > 100);
    assert_eq!(b.snapshot().sent, 0);
    a.set_muted(true);
    wait(&b, |s| s.peak == 0);
    let sent = a.snapshot().sent;
    a.set_muted(false);
    a.push_to_talk(true);
    assert!(!a.snapshot().transmitting);

    b.set_muted(false);
    b.push_to_talk(true);
    wait(&a, |s| s.played >= 3 && s.peak > 100);
    assert_eq!(a.snapshot().sent, sent);
    a.hold().unwrap();
    let held = a.snapshot();
    assert_eq!(held.peak, 0);
    let before = b.snapshot().sent;
    wait(&b, |s| s.sent >= before + 3);
    assert_eq!(a.snapshot().played, held.played);
    a.set_focused(false);
    assert_eq!(a.resume(), Err(Error::State));
    a.set_focused(true);
    a.resume().unwrap();
    wait(&a, |s| s.played > held.played);
    b.set_focused(false);
    b.set_focused(true);
    b.push_to_talk(true);
    assert!(!b.snapshot().transmitting);
    a.set_deafened(true);
    assert_eq!(a.snapshot().peak, 0);
    a.hang_up();
    assert_eq!(a.snapshot().phase, Phase::Ended);
    assert_eq!(a.host(&b.card()), Err(Error::State));
    let ended = wait(&b, |s| s.phase == Phase::Ended);
    assert_eq!(ended.error, None);
    assert!(!ended.transmitting);
    assert_eq!(ended.peak, 0);
}

#[test]
fn muted_pair_can_finish_by_tls_closure_without_media() {
    let mut a = Endpoint::new().unwrap();
    let mut b = Endpoint::new().unwrap();
    a.host(&b.card()).unwrap();
    let offer = invitation(&a);
    b.answer(&offer, &a.card()).unwrap();
    wait(&a, |s| s.phase == Phase::Active);
    wait(&b, |s| s.phase == Phase::Active);
    assert_eq!(b.answer(&offer, &a.card()), Err(Error::Invitation));
    b.hang_up();
    let ended = wait(&a, |s| s.phase == Phase::Ended);
    assert_eq!(ended.error, None);
    assert_eq!((ended.sent, ended.played), (0, 0));
}

#[test]
fn cancel_pending_offer_disables_late_controls() {
    let mut a = Endpoint::new().unwrap();
    let mut b = Endpoint::new().unwrap();
    a.host(&b.card()).unwrap();
    let offer = invitation(&a);
    a.hang_up();
    assert_eq!(b.answer(&offer, &a.card()), Err(Error::Invitation));
    a.set_muted(false);
    a.push_to_talk(true);
    let s = a.snapshot();
    assert_eq!(s.phase, Phase::Ended);
    assert!(s.invitation.is_none() && !s.transmitting);
    assert_eq!(s.sent, 0);
}
