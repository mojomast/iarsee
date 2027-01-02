use super::*;
use Choice::*;
mod journey;
use std::{
    sync::mpsc::{Receiver, SyncSender},
    sync::{Arc, Mutex},
};

type Work = (Intent, SyncSender<Event>, Receiver<()>);

#[derive(Default, Clone)]
struct Fixture(Arc<Mutex<Vec<Work>>>);

impl Endpoint for Fixture {
    fn start(&mut self, i: Intent, reply: SyncSender<Event>, cancel: Receiver<()>) {
        self.0.lock().unwrap().push((i, reply, cancel));
    }
}

impl Fixture {
    fn take(&self) -> Work {
        assert_eq!(self.0.lock().unwrap().len(), 1);
        self.0.lock().unwrap().pop().unwrap()
    }
    fn empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
}

fn scope(local: Role) -> Scope {
    Scope {
        route: Route {
            desktop: [7; 32],
            service: [1; 32],
            sender_tls: [2; 32],
            recipient_tls: [3; 32],
            sender_mls: [4; 32],
            recipient_mls: [5; 32],
            local,
        },
        version: [6; 32],
    }
}

fn click(p: &mut Panel, choice: Choice) {
    let op = Op::Choose(p.generation, choice);
    assert!(
        p.order()
            .contains(&keys::Target::Button(Action::Mailbox(op)))
    );
    p.act(op, p.owner, || None);
}

// Only the panel reducer is under test here. The test host consumes no
// invitations and cannot perform I/O.
fn preview(p: &mut Panel) {
    assert!(p.choices().contains(&PasteInvite));
    p.invitation = Some(Invitation {
        address: "127.0.0.1:9".parse().unwrap(),
        text: Text::new("fixture".into()),
    });
}

fn open(local: Role, contents: Contents) -> (Panel, Fixture) {
    let mut p = Panel::default();
    let host = Fixture::default();
    let s = scope(local);
    let pin = s.route.desktop;
    p.connect(Box::new(host.clone()));
    p.act(Op::Open, Some(pin), || None);
    assert!(host.empty());
    click(&mut p, Resume);
    let (i, send, _) = host.take();
    assert!(matches!(i,Intent::Inspect{owner,setup:false} if owner==pin));
    send.send(Event::Candidate(Box::new(s))).unwrap();
    click(&mut p, Check);
    assert!(host.empty());
    click(&mut p, Verify);
    let (i, send, _) = host.take();
    assert!(matches!(i,Intent::Reopen(expected) if expected==s));
    send.send(Event::Loaded(Box::new(Snapshot {
        scope: s,
        contents,
        floor: 4,
        published: false,
        transition: None,
    })))
    .unwrap();
    click(&mut p, Check);
    assert!(matches!(p.screen, Screen::Manage));
    (p, host)
}

#[test]
fn unavailable_has_only_close_and_no_clipboard_read() {
    let mut p = Panel::default();
    p.act(Op::Open, None, || panic!());
    assert_eq!(p.order().len(), 1);
    p.act(Op::Choose(p.generation, Paste), p.owner, || panic!());
    p.close();
    assert!(p.order().is_empty());
}

#[test]
fn selecting_a_role_requires_another_action_before_custody() {
    let mut p = Panel::default();
    p.act(Op::Open, Some([1; 32]), || panic!());
    for role in [Role::Sender, Role::Recipient] {
        click(&mut p, Select(role));
        assert!(matches!(p.screen, Screen::Create(actual) if actual==role));
        let stale = Op::Choose(p.generation, Create);
        click(&mut p, Back);
        p.act(stale, p.owner, || panic!());
        assert!(matches!(p.screen, Screen::Start));
        assert!(p.host.is_none());
    }
}

#[test]
fn request_needs_fresh_invite_and_close_drops_the_worker_and_preview() {
    let (mut p, host) = open(Role::Sender, Contents::Send(Some((9, Outgoing::Queued))));
    click(&mut p, Plan(Call::Put(9)));
    p.act(Op::Choose(p.generation, PasteInvite), p.owner, || {
        Some(Text::new("wrong".into()))
    });
    assert!(!p.choices().contains(&Run));
    preview(&mut p);
    click(&mut p, Back);
    click(&mut p, Plan(Call::Put(9)));
    assert!(!p.choices().contains(&Run));
    preview(&mut p);
    let stale = Op::Choose(p.generation, Run);
    p.close();
    p.act(stale, Some([7; 32]), || panic!());
    assert!(host.empty());
    assert!(p.host.is_none() && p.invitation.is_none() && p.snapshot.is_none());
}

#[test]
fn first_setup_rechecks_owner_before_provisioning() {
    for changed in [true, false] {
        let mut p = Panel::default();
        let host = Fixture::default();
        let expected = scope(Role::Sender);
        p.connect(Box::new(host.clone()));
        p.act(Op::Open, Some(expected.route.desktop), || None);
        click(&mut p, Setup);
        let (i, send, _) = host.take();
        assert!(matches!(i, Intent::Inspect { setup: true, .. }));
        send.send(Event::Candidate(Box::new(expected))).unwrap();
        click(&mut p, Check);
        assert!(host.empty());
        if changed {
            p.act(Op::Choose(p.generation, Verify), Some([9; 32]), || panic!());
            assert!(host.empty());
            assert!(p.choices().is_empty());
        } else {
            click(&mut p, Verify);
            assert!(matches!(host.take().0,Intent::Provision(s) if s==expected));
        }
    }
}

#[test]
fn ack_recovery_needs_separate_approval_for_the_same_saved_head() {
    let (mut p, host) = open(
        Role::Recipient,
        Contents::Inbox(records(2), Receive::AckUncertain(2)),
    );
    click(&mut p, Plan(Call::RecoverHead(2)));
    preview(&mut p);
    click(&mut p, Run);
    p.slot.take();
    let (i, send, _) = host.take();
    assert!(matches!(i, Intent::Once(_, Call::RecoverHead(2))));
    send.send(Event::Loaded(Box::new(Snapshot {
        scope: scope(Role::Recipient),
        contents: Contents::Inbox(records(2), Receive::AckPending(2)),
        floor: 2,
        published: false,
        transition: None,
    })))
    .unwrap();
    click(&mut p, Check);
    assert!(p.choices() == [Resume, Plan(Call::SendAck(2))]);
    click(&mut p, Plan(Call::SendAck(2)));
    assert!(host.empty());
    preview(&mut p);
    click(&mut p, Run);
    assert!(matches!(host.take().0, Intent::Once(_, Call::SendAck(2))));
}

#[test]
fn local_queue_requires_preview_and_pending_is_never_retryable() {
    let (mut p, host) = open(Role::Sender, Contents::Send(None));
    assert!(!p.choices().contains(&Paste));
    p.package = Some(Package {
        id: 7,
        bytes: vec![1],
    });
    p.act(Op::Choose(p.generation, Paste), p.owner, || {
        Some(Text::new("example".into()))
    });
    assert!(host.empty());
    click(&mut p, Queue);
    let (i, send, _) = host.take();
    assert!(matches!(i,Intent::SealLocally(_,body) if body.as_str()=="example"));
    send.send(Event::Loaded(Box::new(Snapshot {
        scope: scope(Role::Sender),
        contents: Contents::Send(Some((7, Outgoing::Queued))),
        floor: 7,
        published: false,
        transition: None,
    })))
    .unwrap();
    click(&mut p, Check);
    click(&mut p, Plan(Call::Put(7)));
    assert!(host.empty());
    preview(&mut p);
    click(&mut p, Run);
    let (i, send, _) = host.take();
    assert!(matches!(i, Intent::Once(_, Call::Put(7))));
    send.send(Event::Loaded(Box::new(Snapshot {
        scope: scope(Role::Sender),
        contents: Contents::Send(Some((7, Outgoing::Pending))),
        floor: 7,
        published: false,
        transition: None,
    })))
    .unwrap();
    click(&mut p, Check);
    assert!(p.choices() == [Resume]);
}

#[test]
fn cancel_retry_invalidates_approval_and_late_reply() {
    let (mut p, host) = open(Role::Sender, Contents::Send(Some((9, Outgoing::Uncertain))));
    let plan = Plan(Call::RetrySameWire(9));
    click(&mut p, plan);
    preview(&mut p);
    let stale = Op::Choose(p.generation, Run);
    click(&mut p, Back);
    click(&mut p, plan);
    preview(&mut p);
    p.act(stale, p.owner, || panic!());
    assert!(host.empty());
    click(&mut p, Run);
    let (i, send, stop) = host.take();
    assert!(matches!(i, Intent::Once(_, Call::RetrySameWire(9))));
    click(&mut p, Stop);
    assert!(stop.try_recv().is_ok());
    assert!(send.send(Event::Full).is_err());
    assert!(p.choices() == [Resume]);
}

fn records(count: u64) -> Vec<Record> {
    (1..=count)
        .map(|id| Record {
            id,
            body: Text::new(format!("body {id}")),
        })
        .collect()
}

#[test]
fn removal_requires_exact_prefix_and_keeps_latest() {
    let (mut p, host) = open(Role::Recipient, Contents::Inbox(records(4), Receive::Ready));
    assert!(!p.choices().contains(&Older(4)));
    assert!(!p.choices().contains(&Plan(Call::PeekAndAccept)));
    for changed in [false, true] {
        click(&mut p, Older(2));
        let (i, send, _) = host.take();
        let Intent::PrepareRemoval(scope, 2) = i else {
            panic!()
        };
        let mut selected = records(2);
        if changed {
            selected[1].body.push('!');
        }
        send.send(Event::Reviewed(Box::new(Review { scope, selected })))
            .unwrap();
        click(&mut p, Check);
        if changed {
            assert!(p.choices() == [Resume]);
        } else {
            assert!(p.choices().contains(&Remove));
            click(&mut p, Back);
        }
        assert!(host.empty());
    }
}

#[test]
fn interrupted_receive_blocks_removal_and_route_substitution() {
    let (mut p, host) = open(
        Role::Recipient,
        Contents::Inbox(records(2), Receive::Interrupted(3)),
    );
    assert!(p.choices() == [Resume]);
    click(&mut p, Resume);
    let (_, send, _) = host.take();
    send.send(Event::Candidate(Box::new(scope(Role::Recipient))))
        .unwrap();
    click(&mut p, Check);
    click(&mut p, Verify);
    let (_, send, _) = host.take();
    let mut other = scope(Role::Recipient);
    other.route.sender_mls = [8; 32];
    send.send(Event::Loaded(Box::new(Snapshot {
        scope: other,
        contents: Contents::Inbox(records(2), Receive::Ready),
        floor: 2,
        published: false,
        transition: None,
    })))
    .unwrap();
    click(&mut p, Check);
    assert!(p.snapshot.is_none());
    assert!(p.choices() == [Resume]);
}
