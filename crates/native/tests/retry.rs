use iarsee_direct::{Channel, Device, Host};
use iarsee_native::{EndReason, Event, Service, SessionBinding};
use sha2::{Digest, Sha256};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Handle,
    time::{sleep, timeout},
};

const LOCAL: &str = "127.0.0.1";
const DEADLINE: Duration = Duration::from_secs(10);

async fn next(service: &mut Service) -> Event {
    timeout(DEADLINE, async {
        loop {
            if let Some(event) = service.poll() {
                return event;
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("room event deadline")
}

async fn invitation(service: &mut Service) -> String {
    let Event::Invitation(invite) = next(service).await else {
        panic!("expected invitation");
    };
    invite
}

fn service_for(device: &Device) -> Service {
    let mut service = Service::new(&Handle::current());
    service.restore_device(&device.export()).unwrap();
    service
}

async fn listen(host: &Device, card: &str) -> Host {
    Host::bind(host, Ipv4Addr::LOCALHOST, card).await.unwrap()
}

// A direct host lets us interrupt the original room without sending Leave.
async fn connect(guest: &mut Service, host: &Device) -> (String, Channel) {
    let listener = listen(host, &guest.card().unwrap()).await;
    let invite = listener.invitation();
    guest.join("guest", &invite).unwrap();
    let mut channel = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    let mut hello = Sha256::digest(invite.as_bytes())[..16].to_vec();
    hello.extend_from_slice(b"host");
    channel.write_u32(hello.len() as u32).await.unwrap();
    channel.write_all(&hello).await.unwrap();
    channel.flush().await.unwrap();
    assert!(matches!(next(guest).await, Event::Connected(_)));
    assert!(guest.interrupted_binding().is_none());
    (invite, channel)
}

async fn interrupt(guest: &mut Service, host: &Device) -> (String, SessionBinding) {
    let (invite, channel) = connect(guest, host).await;
    let original = guest.session_binding().unwrap();
    drop(channel);
    assert!(matches!(
        next(guest).await,
        Event::Ended(EndReason::Interrupted)
    ));
    assert!(guest.session_binding().is_none());
    assert!(guest.interrupted_binding() == Some(original));
    (invite, original)
}

#[tokio::test]
async fn retry_requires_a_fresh_invitation_for_the_original_devices() {
    let mut guest = Service::new(&Handle::current());
    let host = Device::generate().unwrap();
    let other = Device::generate().unwrap();
    let (stale, original) = interrupt(&mut guest, &host).await;
    assert!(iarsee_direct::inspect(&stale).is_ok());

    assert!(guest.review_retry_card(&other.card()).is_err());
    assert!(guest.retry_host("guest", LOCAL, &other.card()).is_err());
    let wrong_host = listen(&other, &guest.card().unwrap()).await;
    let wrong_guest = listen(&host, &other.card()).await;
    for invite in [stale, wrong_host.invitation(), wrong_guest.invitation()] {
        assert!(guest.review_retry_invite(&invite).is_err());
        assert!(guest.retry_join("guest", &invite).is_err());
        assert!(guest.interrupted_binding() == Some(original));
    }

    let listener = listen(&host, &guest.card().unwrap()).await;
    let fresh = listener.invitation();
    assert!(guest.review_retry_invite(&fresh).is_ok());
    guest.retry_join("guest", &fresh).unwrap();
    // On the current-thread runtime the worker cannot run before cancellation.
    guest.cancel_retry();
    assert!(guest.poll().is_none());
    assert!(guest.interrupted_binding() == Some(original));
}

#[tokio::test]
async fn cancelling_as_the_new_host_retains_retry_until_offline_leave() {
    let mut guest = Service::new(&Handle::current());
    let host = Device::generate().unwrap();
    let (stale, original) = interrupt(&mut guest, &host).await;
    let card = host.card();
    assert!(guest.review_retry_card(&card).is_ok());
    guest.retry_host("guest", LOCAL, &card).unwrap();
    assert!(invitation(&mut guest).await != stale);
    guest.cancel_retry();
    assert!(guest.session_binding().is_none());
    assert!(guest.interrupted_binding() == Some(original));
    assert!(guest.review_retry_card(&card).is_ok());

    guest.leave();
    assert!(guest.interrupted_binding().is_none());
    assert!(guest.review_retry_card(&card).is_err());
    assert!(guest.retry_host("guest", LOCAL, &card).is_err());
    let fresh = listen(&host, &guest.card().unwrap()).await.invitation();
    assert!(guest.review_retry_invite(&fresh).is_err());
    assert!(guest.retry_join("guest", &fresh).is_err());
    assert!(guest.poll().is_none());
}

async fn assert_rejected(host: &mut Service, guest: &mut Service) {
    for service in [host, guest] {
        // Neither side may report even a transient Connected before ending.
        assert!(matches!(next(service).await, Event::Ended(_)));
        assert!(service.session_binding().is_none());
    }
}

#[tokio::test]
async fn ordinary_join_with_the_right_device_cannot_complete_a_retry() {
    let mut retrying = Service::new(&Handle::current());
    let peer = Device::generate().unwrap();
    interrupt(&mut retrying, &peer).await;
    let mut ordinary = service_for(&peer);
    retrying.retry_host("guest", LOCAL, &peer.card()).unwrap();
    let invite = invitation(&mut retrying).await;
    ordinary.join("host", &invite).unwrap();
    assert_rejected(&mut retrying, &mut ordinary).await;
    assert!(ordinary.interrupted_binding().is_none());
}

#[tokio::test]
async fn matching_devices_cannot_retry_different_interrupted_rooms() {
    let a = Device::generate().unwrap();
    let b = Device::generate().unwrap();
    let mut host = service_for(&a);
    let mut guest = service_for(&b);
    let (_, first) = interrupt(&mut host, &b).await;
    let (_, second) = interrupt(&mut guest, &a).await;
    assert!(first.room != second.room);
    assert!(first.local_pin == second.peer_pin && first.peer_pin == second.local_pin);

    host.retry_host("a", LOCAL, &b.card()).unwrap();
    let invite = invitation(&mut host).await;
    guest.retry_join("b", &invite).unwrap();
    assert_rejected(&mut host, &mut guest).await;
}

#[tokio::test]
async fn setup_failure_or_interruption_before_connected_does_not_enable_retry() {
    let mut guest = Service::new(&Handle::current());
    let host = Device::generate().unwrap();
    guest.host("guest", "192.0.2.1", &host.card()).unwrap();
    assert!(matches!(
        next(&mut guest).await,
        Event::Ended(EndReason::Setup(_))
    ));
    assert!(guest.interrupted_binding().is_none());

    let listener = listen(&host, &guest.card().unwrap()).await;
    guest.join("guest", &listener.invitation()).unwrap();
    let mut channel = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    // Wait for the guest to finish TLS and start its hello, but never answer.
    timeout(DEADLINE, channel.read_u32())
        .await
        .unwrap()
        .unwrap();
    drop(channel);
    assert!(matches!(
        next(&mut guest).await,
        Event::Ended(EndReason::Interrupted)
    ));
    assert!(guest.interrupted_binding().is_none());
    assert!(guest.review_retry_card(&host.card()).is_err());
}

#[tokio::test]
async fn protocol_failure_and_peer_leave_are_final() {
    let mut guest = Service::new(&Handle::current());
    let host = Device::generate().unwrap();
    let (_, mut channel) = connect(&mut guest, &host).await;
    channel.write_u32(u32::MAX).await.unwrap();
    channel.flush().await.unwrap();
    assert!(matches!(
        next(&mut guest).await,
        Event::Ended(EndReason::Protocol)
    ));
    assert!(guest.interrupted_binding().is_none());

    let mut peer = service_for(&host);
    peer.host("host", LOCAL, &guest.card().unwrap()).unwrap();
    guest.join("guest", &invitation(&mut peer).await).unwrap();
    assert!(matches!(next(&mut peer).await, Event::Connected(_)));
    assert!(matches!(next(&mut guest).await, Event::Connected(_)));
    peer.leave();
    assert!(matches!(
        next(&mut guest).await,
        Event::Ended(EndReason::PeerLeft)
    ));
    assert!(guest.interrupted_binding().is_none());
    assert!(peer.interrupted_binding().is_none());
}
