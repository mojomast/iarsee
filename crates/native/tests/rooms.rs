use iarsee_direct::{Channel, Device, fingerprint, join};
use iarsee_native::{
    EndReason, Event, Panel, Service, SessionBinding, Snapshot, display_pin, inspect_card,
};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    runtime::Handle,
    time::{sleep, timeout},
};

async fn next(s: &mut Service) -> Event {
    next_before(s, Duration::from_secs(10)).await
}

async fn next_before(s: &mut Service, deadline: Duration) -> Event {
    timeout(deadline, async {
        loop {
            if let Some(e) = s.poll() {
                return e;
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("room event deadline")
}

#[tokio::test]
async fn cancel_then_pair_reject_wrong_recipient_and_end() {
    let rt = Handle::current();
    let (mut a, mut b, mut other) = (Service::new(&rt), Service::new(&rt), Service::new(&rt));
    assert!(a.poll().is_none());
    assert!(a.send("offline").is_err());
    let card = b.card().unwrap();
    assert!(a.host("bad\nname", "127.0.0.1", &card).is_err());
    a.host("a", "127.0.0.1", &card).unwrap();
    a.leave();
    assert!(a.session_binding().is_none());
    a.host("a", "127.0.0.1", &card).unwrap();
    let Event::Invitation(inv) = next(&mut a).await else {
        panic!("expected invitation")
    };
    assert!(other.join("wrong", &inv).is_err());
    assert!(other.session_binding().is_none());
    b.join("b", &inv).unwrap();
    assert!(matches!(next(&mut a).await,Event::Connected(n) if n=="b"));
    assert!(matches!(next(&mut b).await,Event::Connected(n) if n=="a"));
    a.leave();
    assert!(a.poll().is_none());
    assert!(matches!(
        next(&mut b).await,
        Event::Ended(EndReason::PeerLeft)
    ));
    assert!(b.poll().is_none());
}

#[tokio::test]
async fn setup_failure_preserves_the_direct_diagnostic() {
    let mut host = Service::new(&Handle::current());
    let guest = Device::generate().unwrap();
    host.host("host", "192.0.2.1", &guest.card()).unwrap();
    let Event::Ended(reason) = next(&mut host).await else {
        panic!("expected setup failure");
    };
    let detail = "address must be private IPv4 or loopback";
    assert_eq!(reason, EndReason::Setup(detail.into()));
    assert_eq!(reason.to_string(), detail);
    assert!(host.session_binding().is_none());
    assert!(host.poll().is_none());
}

// Use a direct guest so dropping the stream cannot send a room Leave.
async fn direct_guest() -> (Service, Channel) {
    let mut host = Service::new(&Handle::current());
    let guest = Device::generate().unwrap();
    host.host("host", "127.0.0.1", &guest.card()).unwrap();
    let Event::Invitation(invite) = next(&mut host).await else {
        panic!("expected invitation");
    };
    let mut channel = join(&guest, &invite).await.unwrap();
    let mut hello = Sha256::digest(invite.as_bytes())[..16].to_vec();
    hello.extend_from_slice(b"guest");
    channel.write_u32(hello.len() as u32).await.unwrap();
    channel.write_all(&hello).await.unwrap();
    channel.flush().await.unwrap();
    assert!(matches!(next(&mut host).await, Event::Connected(_)));
    (host, channel)
}

#[tokio::test]
#[ignore = "wall-clock loopback check: allow 25 seconds for a stalled frame"]
async fn stalled_partial_frame_preserves_the_interrupted_pair() {
    let (mut host, mut guest) = direct_guest().await;
    let original = host.session_binding().unwrap();
    let start = Instant::now();
    guest.write_u32(32).await.unwrap();
    guest.write_all(&[1, 2]).await.unwrap();
    guest.flush().await.unwrap();
    let end = next_before(&mut host, Duration::from_secs(35)).await;
    let elapsed = start.elapsed();
    assert!(matches!(end, Event::Ended(EndReason::Interrupted)));
    assert!(elapsed >= Duration::from_secs(23));
    assert!(host.interrupted_binding() == Some(original));
    assert_eq!(host.retry_attempts_left(), 5);
    assert!(host.session_binding().is_none() && host.poll().is_none());
    eprintln!("stalled frame to interruption: {elapsed:?}");
    drop(guest);
}

#[tokio::test]
#[ignore = "wall-clock loopback check: allow four heartbeat intervals"]
async fn missing_receipt_times_out_even_with_peer_heartbeats() {
    let (mut host, mut guest) = direct_guest().await;
    let original = host.session_binding().unwrap();
    let start = Instant::now();
    let id = host.send("unconfirmed").unwrap();
    assert!(matches!(next(&mut host).await, Event::Submitted(i) if i == id));
    let pulse = async {
        loop {
            guest.write_u32(0).await.unwrap();
            guest.flush().await.unwrap();
            sleep(Duration::from_secs(3)).await;
        }
    };
    let end = tokio::select! {
        event = next_before(&mut host, Duration::from_secs(30)) => event,
        _ = pulse => unreachable!(),
    };
    let elapsed = start.elapsed();
    assert!(matches!(end, Event::Ended(EndReason::Interrupted)));
    assert!(elapsed >= Duration::from_secs(18));
    assert!(host.interrupted_binding() == Some(original));
    assert!(host.poll().is_none());
    eprintln!("missing receipt to interruption: {elapsed:?}");
}

#[tokio::test]
async fn peer_disappears_after_submission_without_acknowledging() {
    let (mut host, guest) = direct_guest().await;
    let id = host.send("unconfirmed").unwrap();
    assert!(matches!(next(&mut host).await, Event::Submitted(i) if i == id));
    drop(guest);
    assert!(matches!(
        next(&mut host).await,
        Event::Ended(EndReason::Interrupted)
    ));
    assert!(host.session_binding().is_none());
    assert!(host.send("offline").is_err());
    assert!(host.poll().is_none());
}

#[tokio::test]
async fn invalid_room_frame_ends_with_a_fixed_protocol_message() {
    let (mut host, mut guest) = direct_guest().await;
    let data = b"private invalid frame";
    guest.write_u32(data.len() as u32).await.unwrap();
    guest.write_all(data).await.unwrap();
    guest.flush().await.unwrap();
    let Event::Ended(reason) = next(&mut host).await else {
        panic!("expected protocol failure");
    };
    assert_eq!(reason, EndReason::Protocol);
    assert_eq!(
        reason.to_string(),
        "Room data was invalid or incompatible. Session closed."
    );
}

#[tokio::test]
async fn full_event_queue_preserves_the_terminal_limit_reason() {
    let rt = Handle::current();
    let (mut host, mut guest) = (Service::new(&rt), Service::new(&rt));
    host.host("host", "127.0.0.1", &guest.card().unwrap())
        .unwrap();
    let Event::Invitation(invite) = next(&mut host).await else {
        panic!("expected invitation");
    };
    guest.join("guest", &invite).unwrap();
    assert!(matches!(next(&mut host).await, Event::Connected(_)));
    assert!(matches!(next(&mut guest).await, Event::Connected(_)));

    // Keep the guest's event queue full until the host observes the disconnect.
    for _ in 0..128 {
        let id = host.send("queued").unwrap();
        assert!(matches!(next(&mut host).await, Event::Submitted(i) if i == id));
        assert!(matches!(next(&mut host).await, Event::Acknowledged(i) if i == id));
    }
    host.send("overflow").unwrap();
    assert!(matches!(next(&mut host).await, Event::Submitted(_)));
    assert!(matches!(
        next(&mut host).await,
        Event::Ended(EndReason::Interrupted)
    ));
    for _ in 0..128 {
        assert!(matches!(next(&mut guest).await, Event::Text(_)));
    }
    assert!(matches!(
        next(&mut guest).await,
        Event::Ended(EndReason::Limit)
    ));
    assert!(guest.poll().is_none());
}

#[tokio::test]
async fn device_pin_tracks_manual_restore_without_starting_a_session() {
    let rt = Handle::current();
    let original = Service::new(&rt);
    let saved = original.save_device().unwrap();
    let pin = fingerprint(&original.card().unwrap()).unwrap();
    let mut service = Service::new(&rt);
    let temporary = service.device_pin().unwrap();
    assert!(temporary != pin);
    assert!(display_pin(temporary) == service.fingerprint());
    service.restore_device(&saved).unwrap();
    assert!(service.device_pin() == Some(pin));
    assert!(display_pin(pin) == service.fingerprint());
    assert!(display_pin(pin) == inspect_card(&service.card().unwrap()).unwrap());
    assert!(service.session_binding().is_none());
    assert!(service.poll().is_none());
}

#[tokio::test]
async fn binding_follows_polled_connection_and_changes_with_each_invitation() {
    let rt = Handle::current();
    let initial_tasks = rt.metrics().num_alive_tasks();
    let (mut host, mut guest) = (Service::new(&rt), Service::new(&rt));
    for service in [&mut host, &mut guest] {
        assert!(service.session_binding().is_none());
        assert!(service.poll().is_none());
    }
    assert_eq!(rt.metrics().num_alive_tasks(), initial_tasks);
    let card = guest.card().unwrap();
    let host_pin = fingerprint(&host.card().unwrap()).unwrap();
    let guest_pin = fingerprint(&card).unwrap();
    let mut previous = None;
    for host_leaves in [true, false] {
        host.host("host", "127.0.0.1", &card).unwrap();
        let Event::Invitation(invite) = next(&mut host).await else {
            panic!("missing invitation");
        };
        assert!(host.session_binding().is_none());
        guest.join("guest", &invite).unwrap();
        assert!(guest.session_binding().is_none());
        let room: [u8; 32] = Sha256::digest(invite.as_bytes()).into();
        assert!(previous != Some(room));
        previous = Some(room);

        assert!(matches!(next(&mut host).await, Event::Connected(_)));
        let expected = SessionBinding {
            room,
            local_pin: host_pin,
            peer_pin: guest_pin,
        };
        assert!(host.session_binding() == Some(expected));

        // A receipt proves the guest worker has queued Connected before we poll it.
        let id = host.send("hello").unwrap();
        assert!(matches!(next(&mut host).await, Event::Submitted(i) if i == id));
        assert!(matches!(next(&mut host).await, Event::Acknowledged(i) if i == id));
        assert!(guest.session_binding().is_none());
        assert!(matches!(next(&mut guest).await, Event::Connected(_)));
        let reversed = SessionBinding {
            room,
            local_pin: guest_pin,
            peer_pin: host_pin,
        };
        assert!(guest.session_binding() == Some(reversed));
        assert!(matches!(next(&mut guest).await, Event::Text(t) if t == "hello"));
        let (leaving, remaining) = if host_leaves {
            (&mut host, &mut guest)
        } else {
            (&mut guest, &mut host)
        };
        leaving.leave();
        assert!(leaving.session_binding().is_none());
        assert!(matches!(
            next(remaining).await,
            Event::Ended(EndReason::PeerLeft)
        ));
        assert!(remaining.session_binding().is_none());
    }
}

// Only the test binaries exchange synthetic public setup data via private
// pipes. No card, invite, name or message is put on the command line.
#[tokio::test]
async fn child_guest() {
    if std::env::var_os("IARSEE_ROOM_CHILD").is_none() {
        return;
    }
    let mut guest = Service::new(&Handle::current());
    println!("CARD:{}", guest.card().unwrap());
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    guest.join("guest", line.trim()).unwrap();
    assert!(matches!(next(&mut guest).await,Event::Connected(n) if n=="host"));
    assert!(matches!(next(&mut guest).await,Event::Text(t) if t=="/join #literal"));
    let id = guest.send("reply").unwrap();
    assert!(matches!(next(&mut guest).await,Event::Submitted(i) if i==id));
    assert!(matches!(next(&mut guest).await,Event::Acknowledged(i) if i==id));
}

#[tokio::test]
async fn two_process_room() {
    let mut guest = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_guest", "--nocapture"])
        .env("IARSEE_ROOM_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(guest.stdout.take().unwrap());
    let card = (&mut output)
        .lines()
        .map_while(Result::ok)
        .find_map(|s| s.split_once("CARD:").map(|(_, card)| card.to_owned()))
        .unwrap();
    let mut host = Service::new(&Handle::current());
    let start = Instant::now();
    host.host("host", "127.0.0.1", &card).unwrap();
    let Event::Invitation(inv) = next(&mut host).await else {
        panic!("missing invitation")
    };
    writeln!(guest.stdin.take().unwrap(), "{inv}").unwrap();
    assert!(matches!(next(&mut host).await,Event::Connected(n) if n=="guest"));
    let connected = start.elapsed();
    let sent = Instant::now();
    let id = host.send("/join #literal").unwrap();
    assert!(matches!(next(&mut host).await,Event::Submitted(i) if i==id));
    assert!(matches!(next(&mut host).await,Event::Acknowledged(i) if i==id));
    eprintln!(
        "two processes: setup {connected:?}; acknowledgement {:?}",
        sent.elapsed()
    );
    assert!(matches!(next(&mut host).await,Event::Text(t) if t=="reply"));
    assert!(matches!(next(&mut host).await, Event::Ended(_)));
    assert!(guest.wait().unwrap().success());
}

async fn snapshot(s: &mut Service) -> Box<Snapshot> {
    match next(s).await {
        Event::Apps(snapshot) => snapshot,
        Event::Ended(reason) => panic!("unexpected end: {reason}"),
        _ => panic!("expected app state"),
    }
}

#[tokio::test]
async fn encrypted_apps_require_both_grants_and_clear_on_revoke() {
    let rt = Handle::current();
    let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
    let saved = a.save_device().unwrap();
    let original = a.card().unwrap();
    a = Service::new(&rt);
    a.restore_device(&saved).unwrap();
    assert_eq!(original, a.card().unwrap());
    a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
    let Event::Invitation(inv) = next(&mut a).await else {
        panic!("missing invitation")
    };
    b.join("b", &inv).unwrap();
    assert!(matches!(next(&mut a).await, Event::Connected(_)));
    assert!(matches!(next(&mut b).await, Event::Connected(_)));
    assert!(a.restore_device(&saved).is_err());
    assert!(a.paint(1, 2, 3).is_err());
    a.allow(Panel::Board, true).unwrap();
    assert!(snapshot(&mut a).await.board.is_none());
    assert!(!snapshot(&mut b).await.board_allowed);
    b.allow(Panel::Board, true).unwrap();
    for device in [&mut a, &mut b] {
        assert!(snapshot(device).await.board.is_some());
        assert!(device.item(0, "denied", false).is_err());
    }
    let start = Instant::now();
    a.paint(0, 0, 7).unwrap();
    b.paint(0, 0, 9).unwrap();
    let mut states = Vec::new();
    for device in [&mut a, &mut b] {
        snapshot(device).await;
        states.push(snapshot(device).await.board.unwrap());
    }
    assert_eq!(states[0], states[1]);
    assert!(matches!(states[0][0], 7 | 9));
    eprintln!("concurrent pixel convergence {:?}", start.elapsed());
    b.allow(Panel::Board, false).unwrap();
    for device in [&mut a, &mut b] {
        assert!(snapshot(device).await.board.is_none());
        assert!(device.paint(0, 0, 8).is_err());
    }
    a.allow(Panel::List, true).unwrap();
    snapshot(&mut a).await;
    snapshot(&mut b).await;
    b.allow(Panel::List, true).unwrap();
    snapshot(&mut a).await;
    snapshot(&mut b).await;
    a.item(0, "first", true).unwrap();
    assert_eq!(
        snapshot(&mut b).await.list.unwrap()[0],
        Some(("first".into(), true))
    );
    snapshot(&mut a).await;
    a.add_item("host A").unwrap();
    a.add_item("host B").unwrap();
    b.add_item("guest A").unwrap();
    b.add_item("guest B").unwrap();
    for device in [&mut a, &mut b] {
        for _ in 0..3 {
            snapshot(device).await;
        }
        let list = snapshot(device).await.list.unwrap();
        let labels: Vec<_> = list.iter().flatten().map(|(s, _)| s.as_str()).collect();
        assert_eq!(labels, ["first", "guest A", "host A", "guest B", "host B"]);
    }
}

#[tokio::test]
async fn queued_peer_revoke_survives_unrelated_allow_then_cancel() {
    let rt = Handle::current();
    let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
    a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
    let Event::Invitation(inv) = next(&mut a).await else {
        panic!("missing invitation")
    };
    b.join("b", &inv).unwrap();
    for device in [&mut a, &mut b] {
        assert!(matches!(next(device).await, Event::Connected(_)));
    }
    a.allow(Panel::Board, true).unwrap();
    snapshot(&mut a).await;
    snapshot(&mut b).await;
    b.allow(Panel::Board, true).unwrap();
    for device in [&mut a, &mut b] {
        assert!(snapshot(device).await.board.is_some());
    }

    // The receipt proves the preceding revoke is in A's event queue.
    // Leave it there while changing the unrelated Checklist gate twice.
    b.allow(Panel::Board, false).unwrap();
    assert!(snapshot(&mut b).await.board.is_none());
    let id = b.send("barrier").unwrap();
    assert!(matches!(next(&mut b).await, Event::Submitted(n) if n == id));
    assert!(matches!(next(&mut b).await, Event::Acknowledged(n) if n == id));
    a.allow(Panel::List, true).unwrap();
    a.allow(Panel::List, false).unwrap();
    let revoked = snapshot(&mut a).await;
    assert!(revoked.pending(Panel::List));
    assert!(!revoked.board_allowed && revoked.board.is_none());
    assert!(revoked.instance_id(Panel::Board).is_none());
    assert!(a.paint(1, 2, 3).is_err());
    assert!(matches!(next(&mut a).await, Event::Text(t) if t == "barrier"));
    let stale = snapshot(&mut a).await;
    assert!(stale.pending(Panel::List) && !stale.list_allowed);
    assert!(a.allow(Panel::List, true).is_err());
    let current = snapshot(&mut a).await;
    assert!(!current.pending(Panel::List) && !current.list_allowed);
    a.allow(Panel::List, true).unwrap();
    assert!(snapshot(&mut a).await.list_allowed);
}

#[tokio::test]
async fn revoke_outranks_a_full_edit_queue_and_regrant_starts_blank() {
    let rt = Handle::current();
    let (mut a, mut b) = (Service::new(&rt), Service::new(&rt));
    a.host("a", "127.0.0.1", &b.card().unwrap()).unwrap();
    let Event::Invitation(inv) = next(&mut a).await else {
        panic!()
    };
    b.join("b", &inv).unwrap();
    for device in [&mut a, &mut b] {
        assert!(matches!(next(device).await, Event::Connected(_)));
    }
    for turn in 0..2 {
        a.allow(Panel::Board, true).unwrap();
        snapshot(&mut a).await;
        snapshot(&mut b).await;
        b.allow(Panel::Board, true).unwrap();
        for device in [&mut a, &mut b] {
            assert_eq!(snapshot(device).await.board, Some([0; 256]));
        }
        if turn == 0 {
            // This test runtime has one thread: no worker can drain the queue
            // until the next await.
            for _ in 0..32 {
                a.paint(0, 0, 4).unwrap();
            }
            assert!(a.paint(0, 0, 5).is_err());
            a.allow(Panel::Board, false).unwrap();
            assert!(a.paint(0, 0, 6).is_err());
            assert!(a.allow(Panel::Board, true).is_err());
            assert!(snapshot(&mut b).await.board.is_none());
            assert!(snapshot(&mut a).await.board.is_none());
        }
    }
}
