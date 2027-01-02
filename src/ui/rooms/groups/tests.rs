use super::*;
use GroupStatus::*;
use iarsee_room_core::group_status::Connection::{Offline, Online};

const LOCAL: Fingerprint = [1; 32];
const PEER: Fingerprint = [2; 32];
const PIN: Pin = Pin {
    group: [3; 32],
    epoch: 7,
    revision: 11,
    local: LOCAL,
};

#[derive(Default)]
struct Recorder(Option<Request>);

impl Backend for Recorder {
    fn submit(&mut self, request: Request) -> Result<(), Refusal> {
        assert!(self.0.replace(request).is_none());
        Ok(())
    }
}

fn entry() -> Entry {
    Entry {
        name: "Workroom".into(),
        pin: PIN,
    }
}
fn private(text: &str) -> Private {
    Zeroizing::new(text.to_owned())
}
fn index() -> Projection {
    Projection::Index {
        local: LOCAL,
        card: Some(private("card")),
        allow_setup: true,
        saved: vec![entry()],
    }
}
fn member(device: Fingerprint) -> Member {
    Member {
        device,
        identity: device.to_vec(),
        role: Role::Member,
        name: "Same label".into(),
        change_role: true,
        remove: true,
    }
}
fn room(status: GroupStatus) -> Projection {
    Projection::Room(Room {
        entry: entry(),
        status,
        members: vec![member(LOCAL), member(PEER)],
        invite: true,
        leave: true,
        write: true,
        mailbox: None,
        recent: vec![],
        truncated: false,
    })
}
fn review(direction: Direction) -> Projection {
    Projection::Review(Review {
        entry: entry(),
        peer: member(PEER),
        direction,
        token: [9; 32],
        offered: Role::Member,
    })
}

impl Model {
    fn click(&mut self, click: Click) -> Option<Request> {
        let op = Op::Act(self.generation, click);
        assert!(self.allows(op));
        let mut backend = Recorder::default();
        self.act(op, private("sample"), Some(&mut backend));
        backend.0
    }
    fn reply(&mut self, req: Request, view: Projection) {
        assert!(self.waiting() && self.controls().is_empty());
        assert!(self.receive(Event {
            ticket: req.ticket,
            result: Ok(view)
        }));
        assert!(self.notice.is_none());
    }
    fn loaded() -> Self {
        let mut m = Self::default();
        let mut backend = Recorder::default();
        m.act(Op::Open, private(""), Some(&mut backend));
        m.reply(backend.0.unwrap(), index());
        m
    }
    fn resumed(status: GroupStatus) -> Self {
        let mut m = Self::loaded();
        let request = m.click(Click::Resume).unwrap();
        assert!(request.ticket.pin == Some(PIN) && matches!(request.intent, Intent::Resume));
        m.reply(request, room(status));
        m
    }
}

#[test]
fn absent_service_never_exposes_a_session() {
    let mut m = Model::default();
    m.act(Op::Open, private(""), None);
    assert!(m.visible() && m.projection.is_none() && !m.waiting());
    assert_eq!(m.notice, Some(Refusal::Unavailable.message()));
    assert!(matches!(
        &m.controls()[..],
        [
            Control(_, Op::Act(_, Click::Setup(setup::Action::Start))),
            Control(_, Op::Act(_, Click::Load))
        ]
    ));
}

#[test]
fn both_directions_require_separate_pinned_comparison() {
    for direction in [Direction::Join, Direction::Invite] {
        let (mut m, form) = match direction {
            Direction::Join => (Model::loaded(), Form::Join),
            Direction::Invite => (Model::resumed(Current(Online)), Form::Invite),
        };
        assert!(m.click(Click::Edit(form)).is_none());
        let req = m.click(Click::Submit).unwrap();
        assert!(matches!(
            (&req.intent, direction),
            (
                Intent::InspectInvitation { local: LOCAL, .. },
                Direction::Join
            ) | (Intent::InspectCard(_), Direction::Invite)
        ));
        m.reply(req, review(direction));
        let old = Op::Act(m.generation, Click::ConfirmReview);
        let confirm = m.click(Click::ConfirmReview).unwrap();
        assert!(!m.allows(old));
        assert!(confirm.ticket.pin == Some(PIN));
        assert!(
            matches!(&confirm.intent, Intent::Confirm { direction: d, peer: PEER, token, .. } if *d == direction && *token == [9;32])
        );
        match direction {
            Direction::Join => m.reply(confirm, room(AwaitingConfirmation)),
            Direction::Invite => {
                m.reply(
                    confirm,
                    Projection::Invitation {
                        entry: entry(),
                        recipient: PEER,
                        code: private("private invitation"),
                    },
                );
                let op = Op::Act(m.generation, Click::Copy);
                assert_eq!(
                    m.act(op, private(""), None).as_deref(),
                    Some("private invitation")
                );
            }
        }
        assert!(!m.allows(old));
    }
}

#[test]
fn inspection_cannot_install_membership() {
    let mut m = Model::loaded();
    m.click(Click::Edit(Form::Join));
    let req = m.click(Click::Submit).unwrap();
    assert!(m.receive(Event {
        ticket: req.ticket,
        result: Ok(room(Current(Online)))
    }));
    assert!(m.projection.is_none() && m.notice.is_some());
}

#[test]
fn saved_room_reconnect_then_catch_up_before_compose() {
    let mut m = Model::resumed(IncompleteHistory(Offline));
    let reconnect = m.click(Click::Reconnect).unwrap();
    m.reply(reconnect, room(IncompleteHistory(Online)));
    assert!(!m.allows(Op::Act(m.generation, Click::Edit(Form::Compose))));
    let catch_up = m.click(Click::CatchUp).unwrap();
    assert!(catch_up.ticket.pin == Some(PIN));
    m.reply(catch_up, room(Current(Online)));
    m.click(Click::Edit(Form::Compose));
    let send = m.click(Click::Submit).unwrap();
    assert!(matches!(send.intent, Intent::Send(_)) && send.ticket.pin == Some(PIN));
    assert!(m.projection.is_none());
    m.receive(Event {
        ticket: send.ticket,
        result: Err(Refusal::UnknownOutcome),
    });
    assert!(m.notice.unwrap().contains("Do not repeat"));
    assert!(matches!(
        &m.controls()[..],
        [Control(_, Op::Act(_, Click::Load))]
    ));
}

#[test]
fn reopen_only_index_allows_local_setup_without_enabling_host_creation() {
    let mut m = Model::loaded();
    let Some(Projection::Index { allow_setup, .. }) = &mut m.projection else {
        unreachable!()
    };
    *allow_setup = false;
    assert!(!m.allows(Op::Act(m.generation, Click::Edit(Form::Create))));
    let device = Some([9; 32]);
    for action in [setup::Action::Start, setup::Action::Discard] {
        let op = Op::Act(m.generation, Click::Setup(action));
        assert!(m.allows(op));
        m.setup_action(op, private(""), device);
        assert!(!m.waiting());
        if action == setup::Action::Start {
            let plan = &m.setup.as_ref().unwrap().plan;
            assert!(plan.local_mls == Some(LOCAL) && plan.local_direct == device);
        }
    }
    assert!(m.setup.is_none() && m.allows(Op::Act(m.generation, Click::Resume)));
}

#[test]
fn recovery_mailbox_actions_are_explicit_pinned_and_invalidated() {
    for (inbox, click) in [
        (true, Click::Inbox),
        (false, Click::Receive),
        (true, Click::Retry(12)),
    ] {
        let mut m = Model::loaded();
        let req = m.click(Click::Resume).unwrap();
        let Projection::Room(mut snapshot) = room(Current(Online)) else {
            unreachable!()
        };
        snapshot.mailbox = Some(Mailbox {
            retry: Some(12),
            inbox,
            queued: true,
        });
        snapshot.write = false;
        m.reply(req, Projection::Room(snapshot));
        assert!(!m.allows(Op::Act(m.generation, Click::Retry(13))));
        assert!(!m.allows(Op::Act(m.generation, Click::Edit(Form::Compose))));
        let request = m.click(click).unwrap();
        assert!(request.ticket.pin == Some(PIN));
        assert!(matches!(
            (click, request.intent),
            (Click::Inbox, Intent::Inbox)
                | (Click::Receive, Intent::Receive)
                | (Click::Retry(12), Intent::Retry(12))
        ));
        m.invalidate(Refusal::Changed);
        assert!(!m.receive(Event {
            ticket: request.ticket,
            result: Ok(room(Current(Online)))
        }));
    }
}

#[test]
fn no_mutation_for_blocked_status_or_self() {
    for status in [
        MissingCredential,
        ChangedDevice,
        AwaitingConfirmation,
        ConflictedMembership,
        InterruptedSend,
        InterruptedReceive,
        IncompleteHistory(Online),
        Current(Offline),
    ] {
        let mut m = Model::resumed(status);
        assert!(m.controls().iter().all(|c| !matches!(
            c.1,
            Op::Act(_, Click::Edit(_) | Click::Show(Page::Confirm(_)))
        )));
        m.click(Click::Show(Page::Members(0)));
        m.click(Click::Show(Page::Members(1)));
        assert!(!m.allows(Op::Act(
            m.generation,
            Click::Show(Page::Confirm(Change::Remove(PEER)))
        )));
    }
    let mut m = Model::resumed(Current(Online));
    m.click(Click::Show(Page::Members(0)));
    assert!(!m.allows(Op::Act(
        m.generation,
        Click::Show(Page::Confirm(Change::Remove(LOCAL)))
    )));
}

#[test]
fn changes_pin_target_and_require_a_second_action() {
    for change in [
        Change::SetRole(PEER, Role::Admin),
        Change::Remove(PEER),
        Change::Leave,
    ] {
        let mut m = Model::resumed(Current(Online));
        if change != Change::Leave {
            m.click(Click::Show(Page::Members(0)));
            m.click(Click::Show(Page::Members(1)));
        }
        assert!(!m.allows(Op::Act(m.generation, Click::Apply(change))));
        assert!(m.click(Click::Show(Page::Confirm(change))).is_none());
        let req = m.click(Click::Apply(change)).unwrap();
        assert!(
            req.ticket.pin == Some(PIN) && matches!(req.intent, Intent::Change(c) if c == change)
        );
        if change == Change::Leave {
            m.reply(req, Projection::Departed(entry()));
            assert!(matches!(m.projection, Some(Projection::Departed(_))));
        } else {
            m.receive(Event {
                ticket: req.ticket,
                result: Err(Refusal::Denied),
            });
            assert_eq!(m.notice, Some(Refusal::Denied.message()));
        }
    }
}

#[test]
fn stale_confirmations_and_late_events_are_inert() {
    let mut m = Model::resumed(Current(Online));
    m.click(Click::Show(Page::Confirm(Change::Leave)));
    let stale = Op::Act(m.generation, Click::Apply(Change::Leave));
    m.invalidate(Refusal::Changed);
    assert!(!m.allows(stale));
    let req = m.click(Click::Load).unwrap();
    m.close();
    assert!(!m.receive(Event {
        ticket: req.ticket,
        result: Ok(index())
    }));
    assert!(!m.visible() && m.projection.is_none());
}

#[test]
fn creation_requires_valid_name_then_authoritative_room_and_distinct_paging_actions() {
    let mut m = Model::loaded();
    m.click(Click::Edit(Form::Create));
    for text in ["  ", "line\nbreak", &"x".repeat(81)] {
        let mut recorder = Recorder::default();
        m.act(
            Op::Act(m.generation, Click::Submit),
            private(text),
            Some(&mut recorder),
        );
        assert!(m.notice.is_some() && recorder.0.is_none());
    }
    let req = m.click(Click::Submit).unwrap();
    assert!(
        matches!(&req.intent, Intent::Create { local: LOCAL, name } if name.as_str() == "sample")
    );
    assert!(m.projection.is_none());
    let Projection::Room(mut r) = room(Current(Online)) else {
        unreachable!()
    };
    r.recent = (0..=2 * PAGE)
        .map(|_| Message {
            sender: PEER,
            sender_identity: PEER.to_vec(),
            name: "Same label".into(),
            body: private("message"),
            source: Source {
                recovered: true,
                unconfirmed: false,
            },
        })
        .collect();
    m.reply(req, Projection::Room(r));
    for page in [Page::History(1), Page::History(2), Page::Main] {
        m.click(Click::Show(page));
        let buttons = m.controls();
        for (i, c) in buttons.iter().enumerate() {
            assert!(
                buttons[..i]
                    .iter()
                    .all(|prev| prev.0 != c.0 && prev.1 != c.1)
            );
        }
    }
}

#[test]
fn wrong_group_device_or_rollback_drops_snapshot_and_removed_is_terminal() {
    for pin in [
        Pin {
            group: [5; 32],
            ..PIN
        },
        Pin { local: PEER, ..PIN },
        Pin { epoch: 6, ..PIN },
        Pin {
            revision: 10,
            ..PIN
        },
    ] {
        let mut m = Model::resumed(Current(Online));
        let req = m.click(Click::Refresh).unwrap();
        let Projection::Room(mut r) = room(Current(Online)) else {
            unreachable!()
        };
        r.entry.pin = pin;
        m.receive(Event {
            ticket: req.ticket,
            result: Ok(Projection::Room(r)),
        });
        assert!(m.projection.is_none() && m.notice.is_some());
    }
    let m = Model::resumed(Removed);
    assert!(matches!(m.projection, Some(Projection::Removed(_))));
    assert!(matches!(
        &m.controls()[..],
        [Control(_, Op::Act(_, Click::Load))]
    ));
}
