use iarsee_native::{Event, Panel, Service, Snapshot};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Handle,
    time::{sleep, timeout},
};

async fn next(s: &mut Service) -> Event {
    timeout(Duration::from_secs(10), async {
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
    a.host("a", "127.0.0.1", &card).unwrap();
    let Event::Invitation(inv) = next(&mut a).await else {
        panic!("expected invitation")
    };
    assert!(other.join("wrong", &inv).is_err());
    b.join("b", &inv).unwrap();
    assert!(matches!(next(&mut a).await,Event::Connected(n) if n=="b"));
    assert!(matches!(next(&mut b).await,Event::Connected(n) if n=="a"));
    a.leave();
    assert!(matches!(next(&mut b).await, Event::Ended(reason) if reason.contains("left the room")));
    assert!(b.poll().is_none());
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
