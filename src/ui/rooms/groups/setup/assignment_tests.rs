use super::*;
use std::time::{Duration, Instant};

fn staged() -> (Model, VerifiedAssignments) {
    let mut m = review();
    press(&mut m, Setup(Stage), "");
    let verified = VerifiedAssignments {
        plan_generation: m.staged(LOCAL).unwrap().0,
        revision: 11,
        expires_at: Instant::now() + Duration::from_secs(60),
        group: [7; 32],
        operator: [8; 32],
        members: vec![
            Assignment {
                direct: LOCAL.unwrap(),
                identity: vec![0, 255, 1],
                signing_key: [3; 32],
                role: Role::Admin,
                name: "Same name".into(),
            },
            Assignment {
                direct: PEER,
                identity: vec![0, 255, 2],
                signing_key: [4; 32],
                role: Role::Member,
                name: "Same name".into(),
            },
        ],
    };
    (m, verified)
}

#[test]
fn explicit_confirmation_returns_the_exact_displayed_mapping_once() {
    let (mut m, host) = staged();
    let stale = op(&m, Setup(Back));
    assert!(m.review_assignments(LOCAL, host.clone()));
    assert!(m.staged(LOCAL).is_none() && !m.waiting());
    assert!(matches!(
        m.controls().as_slice(),
        [
            Control(_, Op::Act(_, Setup(Back))),
            Control(_, Op::Act(_, Setup(ConfirmAssignments)))
        ]
    ));
    assert!(m.take_reviewed(stale, LOCAL, Some(&host)).is_none());
    let confirm = op(&m, Setup(ConfirmAssignments));
    let decision: ReviewedPlan = m.take_reviewed(confirm, LOCAL, Some(&host)).unwrap();
    let (plan, exact) = decision.into_parts();
    assert!(exact == host && plan.name.as_str() == "Study");
    assert!(m.take_reviewed(confirm, LOCAL, Some(&host)).is_none());
    assert!(m.setup.is_none() && m.projection.is_none());
}

#[test]
fn malformed_wrong_or_late_host_offers_never_enable_confirmation() {
    let (mut m, host) = staged();
    let changes: &[fn(&mut VerifiedAssignments)] = &[
        |a| a.plan_generation += 1,
        |a| a.revision = 0,
        |a| a.expires_at = Instant::now(),
        |a| a.group = [0; 32],
        |a| a.operator = PEER,
        |a| a.members.clear(),
        |a| a.members[0].direct = [9; 32],
        |a| a.members[1].direct = [9; 32],
        |a| a.members[1].role = Role::Admin,
        |a| a.members[1].identity = a.members[0].identity.clone(),
        |a| a.members[1].identity = vec![0; 256],
        |a| a.members[1].signing_key = a.members[0].signing_key,
        |a| a.members[1].name = "spoof\nAdmin".into(),
    ];
    for change in changes {
        let mut bad = host.clone();
        change(&mut bad);
        assert!(!m.review_assignments(LOCAL, bad));
        assert!(!m.allows(Op::Act(host.plan_generation, Setup(ConfirmAssignments))));
    }
    m.setup.as_mut().unwrap().plan.local_mls = Some([6; 32]);
    assert!(!m.review_assignments(LOCAL, host.clone()));
    press(&mut m, Setup(Back), "");
    press(&mut m, Setup(Review), "");
    press(&mut m, Setup(Stage), "");
    assert!(!m.review_assignments(LOCAL, host));
}

#[test]
fn every_host_change_invalidates_even_when_labels_or_revision_stay_the_same() {
    let changes: &[fn(&mut VerifiedAssignments)] = &[
        |a| a.revision += 1,
        |a| a.expires_at += Duration::from_secs(1),
        |a| a.operator = [9; 32],
        |a| a.group = [9; 32],
        |a| a.members[1].identity.push(3),
        |a| a.members[1].direct = [9; 32],
        |a| a.members[1].signing_key = [9; 32],
        |a| a.members[1].role = Role::Admin,
        |a| a.members[1].name = "New label".into(),
    ];
    for change in changes {
        let (mut m, mut host) = staged();
        assert!(m.review_assignments(LOCAL, host.clone()));
        let confirm = op(&m, Setup(ConfirmAssignments));
        change(&mut host);
        assert!(m.take_reviewed(confirm, LOCAL, Some(&host)).is_none());
        assert!(!m.allows(confirm) && m.notice.is_some());
    }
}

#[test]
fn reject_lost_lease_plan_change_and_ordinary_dispatch_cannot_approve() {
    for case in 0..6 {
        let (mut m, host) = staged();
        assert!(m.review_assignments(LOCAL, host.clone()));
        let confirm = op(&m, Setup(ConfirmAssignments));
        match case {
            0 => press(&mut m, Setup(Back), ""),
            1 => assert!(m.refresh_assignments(LOCAL, None)),
            2 => m.setup.as_mut().unwrap().plan.description.clear(),
            3 => press(&mut m, Setup(ConfirmAssignments), ""),
            4 => assert!(m.refresh_assignments(None, Some(&host))),
            _ => m.close(),
        }
        assert!(m.take_reviewed(confirm, LOCAL, Some(&host)).is_none());
        assert!(!m.allows(confirm));
    }
}

#[test]
fn three_devices_preserve_package_order_and_larger_drafts_stay_local() {
    let (mut m, mut host) = staged();
    let plan = &mut m.setup.as_mut().unwrap().plan;
    let mut second = plan.participants[0].clone();
    second.direct_pin = [5; 32];
    plan.participants.push(second);
    host.members.push(Assignment {
        direct: [5; 32],
        identity: vec![5],
        signing_key: [6; 32],
        role: Role::Member,
        name: "Third".into(),
    });
    host.members.swap(1, 2);
    assert!(!m.review_assignments(LOCAL, host.clone()));
    host.members.swap(1, 2);
    assert!(m.review_assignments(LOCAL, host.clone()));
    press(&mut m, Setup(Back), "");
    let mut third = m.setup.as_ref().unwrap().plan.participants[0].clone();
    third.direct_pin = [10; 32];
    m.setup.as_mut().unwrap().plan.participants.push(third);
    press(&mut m, Setup(Review), "");
    press(&mut m, Setup(Stage), "");
    host.plan_generation = m.staged(LOCAL).unwrap().0;
    host.members.push(Assignment {
        direct: [10; 32],
        identity: vec![10],
        signing_key: [11; 32],
        role: Role::Member,
        name: "Fourth".into(),
    });
    assert!(!m.review_assignments(LOCAL, host));
}
