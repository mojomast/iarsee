//! Actual panel actions, endpoint workers and loopback operator. Only the
//! saved-owner approval, independent revision and text handoff are synthetic.
use super::*;
use irc_mailbox::{
    Operator, Role as ListenerRole,
    persistent::{Binding, Endpoint as Store, State},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use tempfile::TempDir;
use zeroize::Zeroizing;

const LIMIT: Duration = Duration::from_secs(15);

fn key() -> Zeroizing<Pin> {
    let mut key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *key).unwrap();
    key
}

struct Device {
    directory: TempDir,
    identity: Zeroizing<Pin>,
    state: Zeroizing<Pin>,
    local: Binding,
    owner: Pin,
    revision: AtomicU64,
}

impl Device {
    fn create(root: &TempDir, role: Role) -> Arc<Self> {
        let directory = tempfile::tempdir_in(root.path()).unwrap();
        let (identity, state) = (key(), key());
        let local = Store::create(directory.path(), &identity, &state, role, "disposable")
            .unwrap()
            .binding()
            .clone();
        Arc::new(Self {
            directory,
            identity,
            state,
            local,
            owner: *key(),
            revision: AtomicU64::new(1),
        })
    }

    fn attach(self: &Arc<Self>, peer: &Device, service: &str) -> Session {
        let code = handoff::endpoint(&peer.local).unwrap();
        let imported = handoff::parse_endpoint(&code).unwrap();
        assert!(imported == peer.local);
        let route = handoff::route(self.owner, &self.local, &imported, service).unwrap();
        let (release, closed) = mpsc::sync_channel(1);
        let host = Approval {
            device: self.clone(),
            peer: peer.local.clone(),
            service: service.into(),
            release,
        };
        let profile = worker::Profile {
            directory: self.directory.path().to_owned(),
            route,
            local: self.local.clone(),
            peer: imported,
            service: service.into(),
        };
        let keys = worker::Keys {
            identity: self.identity.clone(),
            state: self.state.clone(),
        };
        let mut panel = Panel::persistent(profile, Some(keys), Box::new(host));
        panel.act(Op::Open, Some(self.owner), || panic!("unexpected input"));
        click(&mut panel, SetMode(Mode::Manual));
        Session {
            panel,
            route,
            closed,
        }
    }
}

struct Approval {
    device: Arc<Device>,
    peer: Binding,
    service: String,
    release: SyncSender<()>,
}

impl Drop for Approval {
    fn drop(&mut self) {
        let _ = self.release.try_send(());
    }
}

impl worker::Host for Approval {
    fn retained(&self, p: &worker::Profile) -> Option<u64> {
        let d = &self.device;
        (p.directory == d.directory.path()
            && p.local == d.local
            && p.peer == self.peer
            && p.service == self.service
            && p.route.desktop == d.owner
            && p.route.local == d.local.role)
            .then(|| d.revision.load(Ordering::Acquire))
    }

    fn advance(&mut self, p: &worker::Profile, expected: u64, committed: u64) -> bool {
        committed > expected
            && self.retained(p) == Some(expected)
            && self
                .device
                .revision
                .compare_exchange(expected, committed, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    fn take_invitation(&mut self, _: Call) -> Option<handoff::Invitation> {
        panic!("invitation must come from panel")
    }
    fn take_package(&mut self) -> Option<(u64, Vec<u8>)> {
        panic!("package must come from panel")
    }
    fn save_package(&mut self, _: Vec<u8>) -> bool {
        panic!("export must go to panel")
    }
}

struct Session {
    panel: Panel,
    route: Route,
    closed: Receiver<()>,
}

impl Session {
    // Wait for the real worker to relinquish the profile, even if it was
    // waiting for a second decision with a borrowed ACK capability.
    fn close(mut self) {
        self.panel.close();
        self.closed
            .recv_timeout(LIMIT)
            .expect("worker did not release profile");
    }

    fn input(&mut self, choice: Choice, value: String) {
        let p = &mut self.panel;
        assert!(p.choices().contains(&choice));
        p.act(Op::Choose(p.generation, choice), p.owner, || {
            Some(Text::new(value))
        });
    }

    async fn wait(&mut self) {
        let p = &mut self.panel;
        assert!(matches!(p.screen, Screen::Waiting(_)));
        tokio::time::timeout(LIMIT, async {
            loop {
                click(p, Check);
                if !matches!(p.screen, Screen::Waiting(_)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("worker reply timed out");
    }

    async fn act(&mut self, choice: Choice) {
        click(&mut self.panel, choice);
        self.wait().await;
    }

    async fn review(&mut self, setup: bool) {
        self.act(if setup { Setup } else { Resume }).await;
        assert!(matches!(self.panel.screen,Screen::Compare(scope,first)
            if scope.route==self.route && first==setup));
        assert!(self.panel.snapshot.is_none());
    }

    async fn open(&mut self, setup: bool) {
        self.review(setup).await;
        self.act(Verify).await;
        assert!(self.snapshot().scope.route == self.route);
    }

    fn snapshot(&self) -> &Snapshot {
        assert!(
            matches!(self.panel.screen, Screen::Manage),
            "unexpected result: {:?}",
            self.panel.notice
        );
        self.panel.snapshot.as_ref().unwrap()
    }

    fn outgoing(&self, id: u64, status: Outgoing) {
        assert!(
            matches!(self.snapshot().contents, Contents::Send(Some((n,s))) if n==id && s==status)
        );
    }

    fn inbox(&self, status: Receive, expected: &[(u64, &str)]) {
        let Contents::Inbox(rows, actual) = &self.snapshot().contents else {
            panic!("expected inbox")
        };
        assert!(*actual == status);
        assert!(
            rows.iter()
                .map(|r| (r.id, r.body.as_str()))
                .eq(expected.iter().copied())
        );
    }

    async fn contact(&mut self, op: &mut Operator, call: Call) {
        let role = match self.route.local {
            Role::Sender => ListenerRole::Sender,
            Role::Recipient => ListenerRole::Recipient,
        };
        let listener = op.listen(role).await.unwrap();
        let invite = listener.invitation();
        assert!(
            iarsee_direct::inspect(&invite)
                .unwrap()
                .0
                .ip()
                .is_loopback()
        );
        click(&mut self.panel, Plan(call));
        assert!(!self.panel.choices().contains(&Run));
        self.input(PasteInvite, invite);
        assert!(self.panel.choices().contains(&Run));
        let supervised = self.panel.runtime.is_some() && call == Call::PeekAndAccept;
        assert_eq!(self.panel.choices().contains(&Supervise), supervised);
        click(&mut self.panel, if supervised { Supervise } else { Run });
        assert!(self.panel.invitation.is_none());
        tokio::time::timeout(LIMIT, listener.serve())
            .await
            .expect("service timed out")
            .unwrap();
        self.wait().await;
        self.snapshot();
    }
}

#[tokio::test]
async fn reviewed_loopback_delivery_restart_and_second_receipt() {
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let sender = Device::create(&root, Role::Sender);
    let recipient = Device::create(&root, Role::Recipient);
    let directory = tempfile::tempdir_in(root.path()).unwrap();
    let (config, queue) = (key(), key());
    let registration = handoff::registration(&sender.local, &recipient.local).unwrap();
    let service =
        Operator::provision(directory.path(), &config, &queue, registration.as_bytes()).unwrap();
    let mut op = Operator::open_existing(
        directory.path(),
        &config,
        &queue,
        &service,
        registration.as_bytes(),
    )
    .unwrap();
    let mut a = sender.attach(&recipient, &service);
    let mut b = recipient.attach(&sender, &service);
    a.open(true).await;
    b.open(true).await;
    b.inbox(Receive::Unpublished, &[]);
    let mut expected = Vec::new();
    for (id, body) in [(1, "first"), (2, "second")] {
        b.act(Publish).await;
        click(&mut b.panel, CopyPackage);
        let code = b.panel.copy.take().unwrap();
        a.input(PastePackage, code);
        let imported = a.panel.package.as_ref().unwrap();
        assert_eq!(imported.id, id);
        assert!(imported.bytes == b.panel.package.as_ref().unwrap().bytes);
        a.input(Paste, body.into());
        assert!(matches!(&a.panel.screen,Screen::Draft(text) if text.as_str()==body));
        a.act(Queue).await;
        a.outgoing(id, Outgoing::Queued);
        assert_eq!(op.health().unwrap().pending, 0);
        a.contact(&mut op, Call::Put(id)).await;
        a.outgoing(id, Outgoing::Pending);
        assert!(!a.panel.choices().contains(&Plan(Call::RetrySameWire(id))));
        assert_eq!(op.health().unwrap().pending, 1);
        if id == 1 {
            a.close();
            a = sender.attach(&recipient, &service);
            a.open(false).await;
            a.outgoing(id, Outgoing::Uncertain);
            a.contact(&mut op, Call::RetrySameWire(id)).await;
            a.outgoing(id, Outgoing::Pending);
            assert_eq!(op.health().unwrap().pending, 1);
        }
        if id == 2 {
            b.panel.runtime = Some(tokio::runtime::Handle::current());
        }
        b.contact(&mut op, Call::PeekAndAccept).await;
        expected.push((id, body));
        b.inbox(Receive::AckUncertain(id), &expected);
        assert_eq!(op.health().unwrap().pending, 1);
        b.contact(&mut op, Call::RecoverHead(id)).await;
        b.inbox(Receive::AckPending(id), &expected);
        if id == 1 {
            b.close();
            b = recipient.attach(&sender, &service);
            b.open(false).await;
            b.inbox(Receive::AckUncertain(id), &expected);
            assert!(!b.panel.choices().contains(&Plan(Call::SendAck(id))));
            b.contact(&mut op, Call::RecoverHead(id)).await;
        }
        assert_eq!(op.health().unwrap().pending, 1);
        b.contact(&mut op, Call::SendAck(id)).await;
        b.inbox(Receive::Acknowledged, &expected);
        assert_eq!(op.health().unwrap().pending, 0);
        a.outgoing(id, Outgoing::Pending);
        if id == 1 {
            // The operator cannot approve rotation or sender retirement.
            let sent = a.snapshot().transition.unwrap();
            let received = b.snapshot().transition.unwrap();
            assert!(sent.change == Change::Retire && received.change == Change::Rotate);
            assert!(sent.delivery == received.delivery && sent.delivery.0 == id);
            for session in [&mut a, &mut b] {
                click(&mut session.panel, ReviewChange);
                session.act(ConfirmChange).await;
                assert_eq!(session.snapshot().floor, id);
            }
        }
    }
    b.act(Older(1)).await;
    assert!(matches!(&b.panel.screen,Screen::Removal(review)
        if review.selected.len()==1 && review.selected[0].id==1 && review.selected[0].body.as_str()=="first"));
    b.act(Remove).await;
    b.inbox(Receive::AckUncertain(2), &[(2, "second")]);
    assert_eq!(b.snapshot().floor, 2);
    a.close();
    b.close();
    assert_eq!(sender.revision.load(Ordering::Acquire), 5);
    assert_eq!(recipient.revision.load(Ordering::Acquire), 9);
}

#[tokio::test]
async fn stale_setup_approval_cannot_bind_or_advance() {
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let sender = Device::create(&root, Role::Sender);
    let recipient = Device::create(&root, Role::Recipient);
    let service = iarsee_direct::Device::generate().unwrap().card();
    let mut a = sender.attach(&recipient, &service);
    a.review(true).await;
    let stale = Op::Choose(a.panel.generation, Verify);
    click(&mut a.panel, Back);
    a.review(true).await;
    let generation = a.panel.generation;
    a.panel
        .act(stale, a.panel.owner, || panic!("unexpected input"));
    assert_eq!(a.panel.generation, generation);
    assert!(matches!(a.panel.screen, Screen::Compare(_, true)));
    // A current button cannot override an independently changed revision.
    sender.revision.store(2, Ordering::Release);
    a.act(Verify).await;
    assert!(matches!(a.panel.screen, Screen::Recover));
    assert!(a.panel.snapshot.is_none());
    a.close();
    let unchanged = Store::open_existing(
        sender.directory.path(),
        &sender.identity,
        &sender.state,
        Role::Sender,
        None,
        1,
    )
    .unwrap();
    assert_eq!(unchanged.state(), Ok(State::Unbound));
    assert_eq!(sender.revision.load(Ordering::Acquire), 2);
}
