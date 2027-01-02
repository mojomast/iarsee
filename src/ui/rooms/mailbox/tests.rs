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
    p.stage_invitation(Invitation {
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
    click(&mut p, SetMode(Mode::Manual));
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
    click(&mut p, SetMode(Mode::LocalOnly));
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
        click(&mut p, SetMode(Mode::LocalOnly));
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
    assert!(p.workflow() == [Resume, Plan(Call::SendAck(2))]);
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
    assert!(p.workflow() == [Resume]);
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
    assert!(p.workflow() == [Resume]);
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
            assert!(p.workflow() == [Resume]);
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
    assert!(p.workflow() == [Resume]);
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
    assert!(p.workflow() == [Resume]);
}

#[test]
fn preferences_are_owner_scoped_and_never_start_work() {
    let mut p = Panel::default();
    let owner = [7; 32];
    p.act(Op::Open, Some(owner), || panic!());
    assert!(!p.choices().contains(&OpenLocal));
    click(&mut p, SetMode(Mode::ReceiveOnly));
    assert!(!p.choices().contains(&Select(Role::Sender)));
    click(&mut p, PageTo(Page::Retention));
    click(&mut p, ToggleReminder);
    click(&mut p, Pause);
    let prefs = p.preferences(owner);
    assert!(prefs.paused && prefs.warn_last_slot);
    assert!(p.preferences([1; 32]) == settings::Preferences::default());
    let stored = serde_json::to_string(&prefs).unwrap();
    p.restore_preferences(owner, serde_json::from_str(&stored).unwrap());
    p.act(Op::Open, Some(owner), || panic!());
    assert!(p.choices() == [Unpause, SetMode(Mode::Off), LoadPreferences]);
    click(&mut p, Unpause);
    assert!(p.host.is_none() && matches!(p.screen, Screen::Start));
    click(&mut p, PageTo(Page::Settings));
    click(&mut p, SetMode(Mode::Off));
    assert!(!p.status(owner).busy && !p.choices().contains(&OpenLocal));
}

#[test]
fn policy_filters_each_operation_before_review() {
    for mode in [Mode::Off, Mode::LocalOnly, Mode::ReceiveOnly, Mode::Manual] {
        for paused in [true, false] {
            let prefs = settings::Preferences {
                mode,
                paused,
                warn_last_slot: false,
            };
            for call in [Call::Put(1), Call::RetrySameWire(1)] {
                assert_eq!(
                    prefs.allows(Role::Sender, call),
                    !paused && mode == Mode::Manual
                );
                assert!(!prefs.allows(Role::Recipient, call));
            }
            for call in [Call::PeekAndAccept, Call::RecoverHead(1), Call::SendAck(1)] {
                assert_eq!(
                    prefs.allows(Role::Recipient, call),
                    !paused && matches!(mode, Mode::ReceiveOnly | Mode::Manual)
                );
                assert!(!prefs.allows(Role::Sender, call));
            }
        }
    }
}

#[test]
fn exact_private_destination_and_payload_require_one_separate_approval() {
    let (mut p, host) = open(Role::Sender, Contents::Send(Some((9, Outgoing::Queued))));
    let call = Call::Put(9);
    click(&mut p, Plan(call));
    let address = "192.168.20.4:1234".parse().unwrap();
    assert_eq!(settings::location(address), Some("Private LAN"));
    for denied in [
        "192.168.20.4:0",
        "203.0.113.1:9",
        "169.254.1.1:9",
        "[fd00::1]:9",
    ] {
        assert!(settings::location(denied.parse().unwrap()).is_none());
    }
    p.stage_invitation(Invitation {
        address,
        text: Text::new("original".into()),
    });
    assert!(host.empty() && !p.choices().contains(&PasteInvite));
    let run = Op::Choose(p.generation, Run);
    p.invitation.as_mut().unwrap().address.set_port(1235);
    p.act(run, p.owner, || panic!());
    p.invitation.as_mut().unwrap().address = address;
    p.invitation.as_mut().unwrap().text.push('!');
    p.act(run, p.owner, || panic!());
    assert!(host.empty());
    p.invitation.as_mut().unwrap().text.pop();
    p.act(run, p.owner, || {
        panic!("must never read clipboard on approval")
    });
    p.act(run, p.owner, || panic!());
    assert!(
        matches!(p.slot.take(),Some(Decision::Contact(c,i)) if c==call && i.address==address && i.text.as_str()=="original")
    );
    let (_, reply, cancel) = host.take();
    click(&mut p, Pause);
    assert!(cancel.try_recv().is_ok() && reply.send(Event::Full).is_err());
    assert!(p.snapshot.is_none() && p.invitation.is_none() && p.notice == Some(UNSURE));
}

#[test]
fn receive_only_refuses_sender_before_opening_private_records() {
    let mut p = Panel::default();
    let host = Fixture::default();
    let sender = scope(Role::Sender);
    p.connect(Box::new(host.clone()));
    p.act(Op::Open, Some(sender.route.desktop), || panic!());
    click(&mut p, SetMode(Mode::ReceiveOnly));
    click(&mut p, Resume);
    host.take()
        .1
        .send(Event::Candidate(Box::new(sender)))
        .unwrap();
    click(&mut p, Check);
    assert!(matches!(p.screen, Screen::Recover) && !p.choices().contains(&Verify));
    assert!(host.empty());
}

#[test]
fn inspection_is_passive_and_new_policy_revokes_preview() {
    let (mut p, host) = open(Role::Sender, Contents::Send(Some((9, Outgoing::Queued))));
    for page in [Page::Route, Page::Health, Page::Retention] {
        click(&mut p, PageTo(page));
        assert!(!p.choices().contains(&Plan(Call::Put(9))));
        click(&mut p, PageTo(Page::Main));
    }
    click(&mut p, Plan(Call::Put(9)));
    preview(&mut p);
    let stale = Op::Choose(p.generation, Run);
    click(&mut p, Pause);
    click(&mut p, Unpause);
    p.act(stale, p.owner, || panic!());
    assert!(host.empty() && p.host.is_none() && p.approval.is_none());
}
