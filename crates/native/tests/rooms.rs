use iarsee_native::{Event, Service};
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
    assert!(matches!(next(&mut b).await, Event::Ended(_)));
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
    let card = BufReader::new(guest.stdout.take().unwrap())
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
