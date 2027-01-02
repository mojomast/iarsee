//! Synthetic custody and injected transport. No real vault, listener or dial.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    cell::Cell,
    time::{SystemTime, UNIX_EPOCH},
};

struct Custody {
    revision: u64,
    reads: Cell<usize>,
    drift: bool,
}

impl Host for Custody {
    fn retained(&self, _: &Profile) -> Option<u64> {
        let read = self.reads.get() + 1;
        self.reads.set(read);
        Some(self.revision + u64::from(self.drift && read >= 2))
    }
    fn advance(&mut self, _: &Profile, _: u64, _: u64) -> bool {
        panic!("empty peek cannot advance custody")
    }
    fn take_invitation(&mut self, _: Call) -> Option<handoff::Invitation> {
        panic!("must consume only the reviewed invitation")
    }
    fn take_package(&mut self) -> Option<(u64, Vec<u8>)> {
        panic!()
    }
    fn save_package(&mut self, _: Vec<u8>) -> bool {
        panic!()
    }
}

fn key() -> Pin {
    let mut output = [0; 32];
    SystemRandom::new().fill(&mut output).unwrap();
    output
}

fn fixture(drift: bool) -> (tempfile::TempDir, Worker, Snapshot, handoff::Invitation) {
    let dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let peer_dir = tempfile::tempdir_in(dir.path()).unwrap();
    let peer = Store::create(
        peer_dir.path(),
        &key(),
        &key(),
        Role::Sender,
        "fixture-sender",
    )
    .unwrap()
    .binding()
    .clone();
    let keys = Keys {
        identity: Zeroizing::new(key()),
        state: Zeroizing::new(key()),
    };
    let mut ep = Store::create(
        dir.path(),
        &keys.identity,
        &keys.state,
        Role::Recipient,
        "fixture-recipient",
    )
    .unwrap();
    let local = ep.binding().clone();
    let service = iarsee_direct::Device::generate().unwrap().card();
    ep.review(peer.clone(), &service)
        .unwrap()
        .confirm()
        .unwrap();
    ep.publish().unwrap();
    let revision = ep.revision();
    let route = handoff::route(key(), &local, &peer, &service).unwrap();
    let nonce = key();
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 60;
    let body = serde_json::json!({
        "version":1,"address":"127.0.0.1:9","guest":route.recipient_tls,
        "cert":service,"nonce":nonce,"expires":expires
    });
    let text = Text::new(format!(
        "iarsee-room-v1.{}",
        URL_SAFE_NO_PAD.encode(body.to_string())
    ));
    let invite = handoff::Invitation::parse(text, route).unwrap();
    let mut worker = Worker {
        profile: Profile {
            directory: dir.path().to_owned(),
            route,
            local,
            peer,
            service,
        },
        keys,
        host: Box::new(Custody {
            revision,
            reads: Cell::new(0),
            drift,
        }),
        revision: Some(revision),
        current: None,
        blocked: false,
        used: vec![],
    };
    let snapshot = worker
        .snapshot(&mut ep, Outgoing::Uncertain, None)
        .ok()
        .unwrap();
    worker.current = Some(Grant::Manage(snapshot.scope));
    (dir, worker, snapshot, invite)
}

fn queued(rx: &Receiver<Message>) -> ReceiveJob {
    let Message::Receive(job) = rx.try_recv().unwrap() else {
        panic!("expected receive")
    };
    *job
}

#[tokio::test]
async fn original_invitation_and_pending_result_cross_the_leased_boundary_once() {
    let (_dir, mut worker, snapshot, invite) = fixture(false);
    let original = hash(invite.text.as_bytes());
    let (tx, rx) = mpsc::sync_channel(1);
    let mut endpoint = Bridge::new(tx);
    let mut pending =
        Pending::supervised_receive(&mut endpoint, &snapshot, invite, Handle::current());
    let mut job = queued(&rx);
    assert!(matches!(pending.step, Step::Load(scope) if scope == snapshot.scope));
    assert!(pending.check(snapshot.scope.route.desktop, None).is_none());
    let event = worker
        .receive_once(
            job.scope,
            job.invitation,
            &job.runtime,
            &mut job.stop,
            job.deadline,
            async |_: &mut Store, input: &handoff::Invitation| {
                assert!(hash(input.text.as_bytes()) == original);
                Ok(Delivery::Empty)
            },
        )
        .await
        .ok()
        .unwrap();
    assert!(worker.used == [original]);
    assert!(job.reply.try_send(event).is_ok());
    let Some(Event::Loaded(next)) = pending.check(snapshot.scope.route.desktop, None) else {
        panic!()
    };
    assert!(matches!(next.contents, Contents::Inbox(_, Receive::NoHead)));
    assert!(next.scope != snapshot.scope);
    assert!(worker.current == Some(Grant::Manage(next.scope)));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn reset_revokes_queued_receive_even_when_reset_message_cannot_fit() {
    let (_dir, _, snapshot, invite) = fixture(false);
    let (tx, rx) = mpsc::sync_channel(1);
    let mut endpoint = Bridge::new(tx);
    let mut pending =
        Pending::supervised_receive(&mut endpoint, &snapshot, invite, Handle::current());
    endpoint.reset();
    let job = queued(&rx);
    assert!(*job.stop.borrow());
    assert!(job.reply.try_send(Event::Unavailable).is_ok());
    assert!(matches!(
        pending.check(snapshot.scope.route.desktop, None),
        Some(Event::Changed)
    ));
    let mut rejected =
        Pending::supervised_receive(&mut endpoint, &snapshot, job.invitation, Handle::current());
    assert!(matches!(
        rejected.check(snapshot.scope.route.desktop, None),
        Some(Event::Changed)
    ));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn stale_scope_or_changed_custody_cannot_reach_the_effect() {
    let (_dir, mut worker, snapshot, invite) = fixture(true);
    let runtime = Handle::current();
    let (_tx, mut stop) = watch::channel(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stale = snapshot.scope;
    stale.version[31] ^= 1;
    let copy = handoff::Invitation {
        address: invite.address,
        text: invite.text.clone(),
    };
    let refused = worker
        .receive_once(stale, copy, &runtime, &mut stop, deadline, async |_, _| {
            panic!("stale review reached transport")
        })
        .await;
    assert!(matches!(refused, Err(Event::Changed)));
    let refused = worker
        .receive_once(
            snapshot.scope,
            invite,
            &runtime,
            &mut stop,
            deadline,
            async |_, _| panic!("revision changed during authorization"),
        )
        .await;
    assert!(matches!(refused, Err(Event::Reconcile)));
}

#[tokio::test]
async fn reset_interrupts_in_flight_receive_and_pending_drop_is_scoped() {
    let (_dir, mut worker, snapshot, invite) = fixture(false);
    let (tx, rx) = mpsc::sync_channel(1);
    let mut endpoint = Bridge::new(tx);
    let copy = handoff::Invitation {
        address: invite.address,
        text: invite.text.clone(),
    };
    let first = Pending::supervised_receive(&mut endpoint, &snapshot, copy, Handle::current());
    let old = queued(&rx);
    let mut pending =
        Pending::supervised_receive(&mut endpoint, &snapshot, invite, Handle::current());
    let mut job = queued(&rx);
    drop(first);
    assert!(*old.stop.borrow());
    assert!(!*job.stop.borrow());
    let result = worker
        .receive_once(
            job.scope,
            job.invitation,
            &job.runtime,
            &mut job.stop,
            job.deadline,
            async |_, _| {
                endpoint.reset();
                std::future::pending::<Result<Delivery, Error>>().await
            },
        )
        .await;
    assert!(matches!(result, Err(Event::Uncertain)));
    assert!(matches!(
        pending.check(snapshot.scope.route.desktop, None),
        Some(Event::Changed)
    ));
    assert!(worker.current.is_none());
}
