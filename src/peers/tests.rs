use super::*;
use std::{fs, path::PathBuf};
use tailcat_rust::{Node, Region};

#[path = "../../sdk/beacon/src/relay.rs"]
mod relay;
#[path = "../../sdk/beacon/src/wire.rs"]
mod wire;

pub(crate) async fn next_event(events: &mut PeerEvents) -> PeerEvent {
    timeout(Duration::from_secs(12), events.recv())
        .await
        .expect("timed out waiting for a contact event")
        .expect("contact event queue closed")
}

async fn next(events: &mut PeerEvents) -> PeerEvent {
    loop {
        let event = next_event(events).await;
        if !matches!(event, PeerEvent::FileProgress { .. }) {
            return event;
        }
    }
}

async fn invite(host: &PeerService, guest: &PeerService, events: &mut PeerEvents) -> Invitation {
    host.invite(&guest.public_key()).unwrap();
    match next(events).await {
        PeerEvent::InvitationReady(invitation) => invitation,
        PeerEvent::Ended { reason } => panic!("invitation ended: {reason}"),
        _ => panic!("expected a ready invitation"),
    }
}

async fn connected(events: &mut PeerEvents, expected: &str) {
    match next(events).await {
        PeerEvent::Connected { peer_key } => assert_eq!(peer_key, expected),
        PeerEvent::Ended { reason } => panic!("pairing ended: {reason}"),
        _ => panic!("expected a verified contact"),
    }
}

fn with_relay(region: &Region) -> (PeerService, PeerEvents) {
    let (mut service, events) = PeerService::new(&Handle::current());
    // Classic Tailcat invitations omit region labels and node names when the
    // hostname is present. Compare against their canonical round-trip values.
    let mut region = region.clone();
    region.region_code = region.region_id.to_string();
    region.region_name.clear();
    for node in &mut region.nodes {
        node.name.clone_from(&node.host_name);
    }
    service.relay = Relay::Local(region);
    (service, events)
}

pub(super) struct TestDirectory(pub(super) PathBuf);

pub(crate) async fn paired_contacts() -> (
    (PeerService, PeerEvents),
    (PeerService, PeerEvents),
    relay::LocalRelayGuard,
) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, guard) = relay::start_local_relay().await.unwrap();
    let (host, mut a) = with_relay(&region);
    let (guest, mut b) = with_relay(&region);
    let invitation = invite(&host, &guest, &mut a).await;
    guest.join(invitation.expose_secret()).unwrap();
    connected(&mut a, &guest.public_key()).await;
    connected(&mut b, &host.public_key()).await;
    ((host, a), (guest, b), guard)
}

impl TestDirectory {
    pub(super) fn new() -> Self {
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "peer-test-{}",
                URL_SAFE_NO_PAD.encode(random_bytes().unwrap())
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn loopback_verified_contacts_chat_and_transfer_with_consent() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, _relay) = relay::start_local_relay().await.unwrap();
    let (host, mut host_events) = with_relay(&region);
    let (guest, mut guest_events) = with_relay(&region);
    let (wrong, _) = with_relay(&region);
    let invitation = invite(&host, &guest, &mut host_events).await;
    assert_eq!(format!("{invitation:?}"), "Invitation([redacted])");
    assert_eq!(
        invitation_peer(invitation.expose_secret()),
        Err(PeerError::InvalidInvitation)
    );
    assert_eq!(
        wrong.join(invitation.expose_secret()),
        Err(PeerError::WrongRecipient)
    );
    let mut expired: Vec<_> = invitation.expose_secret().split('.').collect();
    expired[1] = "0";
    assert_eq!(
        guest.join(&expired.join(".")),
        Err(PeerError::ExpiredInvitation)
    );
    assert_eq!(host.invite(&guest.public_key()), Err(PeerError::Busy));
    let old_version = invitation.expose_secret().strip_suffix(".v2").unwrap();
    assert_eq!(guest.join(old_version), Err(PeerError::InvalidInvitation));

    // Bypass the host application's recipient check with a real Tailcat client
    // using the wrong identity. The listener's admission must still deny it.
    let parsed = JoinInvitation::parse_contact(invitation.expose_secret(), &host.relay).unwrap();
    let mut wrong_config = ClientConfig::new(parsed.address).approve_embedded();
    wrong_config.identity = wrong.identity.clone();
    wrong_config.udp = UdpMode::Disabled;
    let rejected = timeout(Duration::from_secs(2), async {
        let client = Client::connect(wrong_config).await?;
        client.dial(VIRTUAL_PORT).await
    })
    .await;
    assert!(!matches!(rejected, Ok(Ok(_))));

    guest.join(invitation.expose_secret()).unwrap();
    connected(&mut host_events, &guest.public_key()).await;
    connected(&mut guest_events, &host.public_key()).await;
    host.send_chat("Hi from the listener".into()).unwrap();
    guest.send_chat("Hi from the joiner".into()).unwrap();
    assert!(
        matches!(next(&mut host_events).await, PeerEvent::ChatReceived { text } if text == "Hi from the joiner")
    );
    assert!(
        matches!(next(&mut guest_events).await, PeerEvent::ChatReceived { text } if text == "Hi from the listener")
    );
    let app = vec![0xff; MAX_APP_BYTES];
    assert_eq!(
        host.send_app(vec![0; MAX_APP_BYTES + 1]),
        Err(PeerError::InvalidApp)
    );
    host.send_app(app.clone()).unwrap();
    guest.send_app(Vec::new()).unwrap();
    assert!(matches!(next(&mut guest_events).await, PeerEvent::App(bytes) if bytes == app));
    assert!(matches!(next(&mut host_events).await, PeerEvent::App(bytes) if bytes.is_empty()));

    let dir = TestDirectory::new();
    let source = dir.0.join("sample.bin");
    let content: Vec<u8> = (0..94_117).map(|value| (value % 251) as u8).collect();
    fs::write(&source, &content).unwrap();
    let offered = |event| match event {
        PeerEvent::FileOffered {
            id,
            name,
            bytes,
            resume_bytes: 0,
        } => {
            assert_eq!(name, "sample.bin");
            assert_eq!(bytes, content.len() as u64);
            id
        }
        _ => panic!("expected a file offer"),
    };

    host.offer_file(source.clone()).unwrap();
    guest
        .decline_file(offered(next(&mut guest_events).await))
        .unwrap();
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::Error(PeerError::TransferDeclined)
    ));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

    let destination = dir.0.join("user-chosen.bin");
    fs::write(&destination, b"existing").unwrap();
    host.offer_file(source.clone()).unwrap();
    guest
        .accept_file(offered(next(&mut guest_events).await), destination.clone())
        .unwrap();
    assert!(matches!(
        next(&mut guest_events).await,
        PeerEvent::Error(PeerError::DestinationExists)
    ));
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::Error(PeerError::TransferFailed)
    ));
    assert_eq!(fs::read(&destination).unwrap(), b"existing");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);

    fs::remove_file(&destination).unwrap();
    host.offer_file(source).unwrap();
    let id = offered(next(&mut guest_events).await);
    assert!(!destination.exists());
    guest.accept_file(id, destination.clone()).unwrap();
    assert!(
        matches!(next(&mut guest_events).await, PeerEvent::FileFinished { id: completed } if completed == id)
    );
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::FileFinished { .. }
    ));
    assert_eq!(fs::read(&destination).unwrap(), content);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);

    host.end().unwrap();
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::Ended {
            reason: EndReason::Local
        }
    ));
    guest.end().unwrap();
    assert!(matches!(
        next(&mut guest_events).await,
        PeerEvent::Ended { .. }
    ));

    let fresh = invite(&host, &guest, &mut host_events).await;
    let old_token = invitation.expose_secret().split('.').nth(3).unwrap();
    let mut fresh_fields: Vec<_> = fresh.expose_secret().split('.').collect();
    fresh_fields[3] = old_token;
    guest.join(&fresh_fields.join(".")).unwrap();
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::Ended {
            reason: EndReason::Failed(PeerError::Protocol)
        }
    ));
    guest.end().unwrap();
    assert!(matches!(
        next(&mut guest_events).await,
        PeerEvent::Ended { .. }
    ));

    let revoked = invite(&host, &guest, &mut host_events).await;
    host.end().unwrap();
    assert!(matches!(
        next(&mut host_events).await,
        PeerEvent::Ended {
            reason: EndReason::Local
        }
    ));
    let revoked = JoinInvitation::parse_contact(revoked.expose_secret(), &host.relay).unwrap();
    let mut config = ClientConfig::new(revoked.address).approve_embedded();
    config.identity = guest.identity.clone();
    config.udp = UdpMode::Disabled;
    let rejected = timeout(Duration::from_secs(2), async {
        let client = Client::connect(config).await?;
        client.dial(VIRTUAL_PORT).await
    })
    .await;
    assert!(!matches!(rejected, Ok(Ok(_))));
}

async fn raw_contact(
    host: &PeerService,
    guest: &PeerService,
    events: &mut PeerEvents,
) -> (Client, tailcat_rust::Stream) {
    let invite = invite(host, guest, events).await;
    let parsed = JoinInvitation::parse_contact(invite.expose_secret(), &host.relay).unwrap();
    let config = client_config(guest.identity.clone(), parsed.address, &guest.relay);
    let client = Client::connect(config).await.unwrap();
    let mut stream = client.dial(VIRTUAL_PORT).await.unwrap();
    session::contact_client_hello(&mut stream, parsed.token)
        .await
        .unwrap();
    connected(events, &guest.public_key()).await;
    (client, stream)
}

async fn raw_offer(stream: &mut tailcat_rust::Stream, wire: u32, contents: &[u8]) {
    let digest = ring::digest::digest(&ring::digest::SHA256, contents);
    let mut body = wire.to_be_bytes().to_vec();
    body.extend_from_slice(&(contents.len() as u64).to_be_bytes());
    body.extend_from_slice(digest.as_ref());
    body.extend_from_slice(b"sample.bin");
    session::write_frame(stream, transfer::OFFER, &body)
        .await
        .unwrap();
}

async fn raw_response(stream: &mut tailcat_rust::Stream, kind: u8, len: usize) -> Vec<u8> {
    loop {
        let frame = timeout(
            Duration::from_secs(12),
            session::read_bounded_frame(stream, |actual, length| {
                (actual == kind && length == len) || (actual == session::KEEPALIVE && length == 0)
            }),
        )
        .await
        .unwrap()
        .unwrap();
        if frame.kind == kind {
            return frame.body;
        }
    }
}

async fn raw_chunk(stream: &mut tailcat_rust::Stream, wire: u32, bytes: &[u8]) {
    let mut body = wire.to_be_bytes().to_vec();
    body.extend_from_slice(bytes);
    session::write_frame(stream, transfer::CHUNK_DATA, &body)
        .await
        .unwrap();
}

async fn offered_resume(events: &mut PeerEvents, expected_offset: u64) -> OfferId {
    let PeerEvent::FileOffered {
        id, resume_bytes, ..
    } = next(events).await
    else {
        panic!("expected a download offer");
    };
    assert_eq!(resume_bytes, expected_offset);
    id
}

#[tokio::test]
async fn interrupted_download_requires_new_consent_from_same_peer_for_same_contents() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, _relay) = relay::start_local_relay().await.unwrap();
    let (host, mut events) = with_relay(&region);
    let (guest, _) = with_relay(&region);
    let (other, _) = with_relay(&region);
    let dir = TestDirectory::new();
    let original = dir.0.join("not-published.bin");
    let destination = dir.0.join("resumed.bin");
    let chunk = transfer::CHUNK;
    let data: Vec<u8> = (0..chunk + 137).map(|value| (value % 251) as u8).collect();

    let (client, mut stream) = raw_contact(&host, &guest, &mut events).await;
    raw_offer(&mut stream, 1, &data).await;
    let id = offered_resume(&mut events, 0).await;
    host.accept_file(id, original.clone()).unwrap();
    let accept = raw_response(&mut stream, transfer::ACCEPT, 12).await;
    assert_eq!(accept[4..], 0u64.to_be_bytes());
    raw_chunk(&mut stream, 1, &data[..chunk]).await;
    // The following ordered App frame confirms the service consumed the prefix.
    session::write_frame(&mut stream, session::APP, b"prefix sent")
        .await
        .unwrap();
    assert!(matches!(next(&mut events).await, PeerEvent::App(bytes) if bytes == b"prefix sent"));
    tokio::io::AsyncWriteExt::shutdown(&mut stream)
        .await
        .unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(30), events.recv())
            .await
            .unwrap(),
        Some(PeerEvent::Ended {
            reason: EndReason::Disconnected
        })
    ));
    drop(stream);
    client.close().await.unwrap();
    assert!(!original.exists());
    assert_eq!(host.interrupted_bytes(), Some(chunk));
    host.discard_interrupted(Some(&other.public_key()));
    assert_eq!(host.interrupted_bytes(), Some(chunk));

    let (client, mut stream) = raw_contact(&host, &other, &mut events).await;
    raw_offer(&mut stream, 1, &data).await;
    let id = offered_resume(&mut events, 0).await;
    host.resume_download(id, destination.clone()).unwrap();
    assert!(matches!(
        next(&mut events).await,
        PeerEvent::Error(PeerError::CannotResume)
    ));
    host.end().unwrap();
    drop(stream);
    client.close().await.unwrap();
    assert!(matches!(next(&mut events).await, PeerEvent::Ended { .. }));

    let (_client, mut stream) = raw_contact(&host, &guest, &mut events).await;
    let mut changed = data.clone();
    changed[chunk] ^= 1;
    raw_offer(&mut stream, 1, &changed).await;
    let id = offered_resume(&mut events, 0).await;
    host.resume_download(id, destination.clone()).unwrap();
    assert!(matches!(
        next(&mut events).await,
        PeerEvent::Error(PeerError::CannotResume)
    ));
    host.decline_file(id).unwrap();
    raw_response(&mut stream, transfer::DECLINE, 4).await;

    raw_offer(&mut stream, 2, &data).await;
    let id = offered_resume(&mut events, chunk as u64).await;
    assert!(!destination.exists());
    host.resume_download(id, destination.clone()).unwrap();
    let accept = raw_response(&mut stream, transfer::ACCEPT, 12).await;
    assert_eq!(accept[4..], (chunk as u64).to_be_bytes());
    raw_chunk(&mut stream, 2, &data[chunk..]).await;
    session::write_frame(&mut stream, transfer::FILE_END, &2u32.to_be_bytes())
        .await
        .unwrap();
    assert!(
        matches!(next(&mut events).await, PeerEvent::FileFinished { id: completed } if completed == id)
    );
    assert_eq!(
        raw_response(&mut stream, transfer::SAVED, 4).await,
        2u32.to_be_bytes()
    );
    assert_eq!(fs::read(&destination).unwrap(), data);
    assert_eq!(host.interrupted_bytes(), None);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[tokio::test]
async fn queued_files_are_bounded_and_cancelling_one_preserves_fifo() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, _relay) = relay::start_local_relay().await.unwrap();
    let (host, mut sender_events) = with_relay(&region);
    let (guest, mut receiver_events) = with_relay(&region);
    let invitation = invite(&host, &guest, &mut sender_events).await;
    guest.join(invitation.expose_secret()).unwrap();
    connected(&mut sender_events, &guest.public_key()).await;
    connected(&mut receiver_events, &host.public_key()).await;

    let dir = TestDirectory::new();
    let paths: Vec<_> = (0..MAX_QUEUED_FILES)
        .map(|index| dir.0.join(format!("file-{index}.bin")))
        .collect();
    let ids: Vec<_> = paths
        .iter()
        .map(|path| {
            fs::write(path, []).unwrap();
            host.queue_file(path.clone()).unwrap()
        })
        .collect();
    assert!(
        matches!(next(&mut receiver_events).await, PeerEvent::FileOffered { name, .. } if name == "file-0.bin")
    );
    assert_eq!(host.queue_file(paths[0].clone()), Err(PeerError::QueueFull));
    host.cancel_file(ids[1]).unwrap();
    host.cancel_file(ids[0]).unwrap();
    for expected in [ids[1], ids[0]] {
        loop {
            match next_event(&mut sender_events).await {
                PeerEvent::FileProgress {
                    id,
                    phase: FilePhase::Cancelled,
                    ..
                } => {
                    assert_eq!(id, expected);
                    break;
                }
                PeerEvent::FileProgress { .. } => {}
                _ => panic!("expected a transfer or cancellation update"),
            }
        }
    }
    assert!(
        matches!(next(&mut receiver_events).await, PeerEvent::FileOffered { name, .. } if name == "file-2.bin")
    );
    guest.send_chat("chat during transfer".into()).unwrap();
    assert!(
        matches!(next(&mut sender_events).await, PeerEvent::ChatReceived { text } if text == "chat during transfer")
    );
}

#[test]
fn invitation_parser_rejects_unbounded_and_invalid_input_offline() {
    assert_eq!(
        invitation_peer(&"x".repeat(4097)),
        Err(PeerError::InvalidInvitation)
    );
    assert_eq!(
        invitation_peer("iarsee-peer-v1"),
        Err(PeerError::InvalidInvitation)
    );
    assert_eq!(
        invitation_peer("tcanything"),
        Err(PeerError::InvalidInvitation)
    );
}

async fn next_group(events: &mut group::GroupEvents) -> group::GroupEvent {
    timeout(Duration::from_secs(30), events.recv())
        .await
        .expect("timed out waiting for a room event")
        .expect("room event queue closed")
}

#[tokio::test]
async fn fixed_roster_waits_for_consent_relays_verified_senders_and_ends_on_departure() {
    use group::GroupEvent;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, _relay) = relay::start_local_relay().await.unwrap();
    let (host, _host_contact) = with_relay(&region);
    let (first, _first_contact) = with_relay(&region);
    let (second, _second_contact) = with_relay(&region);
    let (host_room, mut host_events) = host.group_service();
    let (first_room, mut first_events) = first.group_service();
    let (second_room, mut second_events) = second.group_service();
    let guests = [first.public_key(), second.public_key()];
    let roster = [host.public_key(), first.public_key(), second.public_key()];
    assert_eq!(
        host_room.host(&[guests[0].clone(), guests[0].clone()]),
        Err(PeerError::InvalidRoster)
    );
    host_room.host(&guests).unwrap();
    assert_eq!(host.invite(&guests[0]), Err(PeerError::Busy));
    let GroupEvent::Invitations(invites) = next_group(&mut host_events).await else {
        panic!("expected two room invitations");
    };
    assert_eq!(invites.len(), 2);
    assert_eq!(invites[0].0, guests[0]);
    assert_eq!(invites[1].0, guests[1]);
    assert!(matches!(
        second_room.inspect(invites[0].1.expose_secret()),
        Err(PeerError::WrongRecipient)
    ));
    assert_eq!(
        first.join(invites[0].1.expose_secret()),
        Err(PeerError::InvalidInvitation)
    );
    let first_invite = first_room.inspect(invites[0].1.expose_secret()).unwrap();
    let second_invite = second_room.inspect(invites[1].1.expose_secret()).unwrap();
    assert_eq!(first_invite.participants(), roster);
    assert_eq!(second_invite.participants(), roster);

    first_room.join(first_invite).unwrap();
    assert!(
        timeout(Duration::from_millis(350), first_events.recv())
            .await
            .is_err()
    );
    assert_eq!(
        first_room.send("Too early".into()),
        Err(PeerError::NotConnected)
    );
    assert_eq!(
        host_room.send("Too early".into()),
        Err(PeerError::NotConnected)
    );
    second_room.join(second_invite).unwrap();
    for events in [&mut host_events, &mut first_events, &mut second_events] {
        assert!(matches!(next_group(events).await, GroupEvent::Ready(keys) if keys == roster));
    }
    first_room.send("Hello room".into()).unwrap();
    for events in [&mut host_events, &mut first_events, &mut second_events] {
        assert!(matches!(next_group(events).await,
            GroupEvent::Message { sender, text } if sender == guests[0] && text == "Hello room"));
    }
    second_room.end();
    for events in [&mut second_events, &mut host_events, &mut first_events] {
        assert!(matches!(next_group(events).await, GroupEvent::Ended(_)));
    }
    assert_eq!(
        host_room.send("Room is over".into()),
        Err(PeerError::NotConnected)
    );
}

#[tokio::test]
async fn room_rejects_tampered_roster_before_chat() {
    use group::GroupEvent;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (region, _relay) = relay::start_local_relay().await.unwrap();
    let (host, _host_contact) = with_relay(&region);
    let (guest, _guest_contact) = with_relay(&region);
    let (second, _second_contact) = with_relay(&region);
    let (host_room, mut host_events) = host.group_service();
    let (guest_room, mut guest_events) = guest.group_service();
    host_room
        .host(&[guest.public_key(), second.public_key()])
        .unwrap();
    let GroupEvent::Invitations(invites) = next_group(&mut host_events).await else {
        panic!("expected two room invitations");
    };
    let secret = invites[0].1.expose_secret();
    let (before, _) = secret.rsplit_once('.').unwrap();
    let fake_guest = format_key(Identity::generate().public_key());
    let modified = guest_room
        .inspect(&format!("{before}.{fake_guest}"))
        .unwrap();
    guest_room.join(modified).unwrap();
    assert!(matches!(
        next_group(&mut guest_events).await,
        GroupEvent::Ended(EndReason::Failed(PeerError::Protocol))
    ));
    assert!(matches!(
        next_group(&mut host_events).await,
        GroupEvent::Ended(_)
    ));
}
