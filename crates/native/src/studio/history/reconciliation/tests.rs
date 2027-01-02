use super::*;
use crate::studio::Edit;
use sha2::{Digest, Sha256};

const INC: Edit = Edit::Increment { control: 1 };

fn vote(option: usize) -> Edit {
    Edit::Vote { control: 2, option }
}

fn copies() -> (History, History) {
    let project = iarsee_studio::bundled_project();
    let a = History {
        local_pin: [1; 32],
        peer_pin: [2; 32],
        room: [3; 32],
        instance: [4; 16],
        digest: Sha256::digest(iarsee_studio::export(&project).unwrap()).into(),
        project,
        local_actor: 0,
        edits: [vec![INC, vote(1)], vec![vote(0)]],
    };
    let b = History {
        local_pin: a.peer_pin,
        peer_pin: a.local_pin,
        local_actor: 1,
        edits: [vec![INC], vec![vote(0), vote(1), INC]],
        ..a.clone()
    };
    (a, b)
}

#[test]
fn two_missing_suffixes_converge_without_repeating_counts_or_replacing_inputs() {
    let (a, b) = copies();
    let original = (a.clone(), b.clone());
    let left = a.reconcile(a.local_pin, Some(&b)).unwrap();
    let right = b.reconcile(b.local_pin, Some(&a)).unwrap();
    assert_eq!(left.authored_here.missing_on_peer(), Some(2..=2));
    assert_eq!(left.authored_by_peer.missing_locally(), Some(2..=3));
    assert_eq!(right.authored_by_peer.missing_locally(), Some(2..=2));
    assert_eq!(left.candidate(), right.candidate());
    let view = left.candidate().unwrap();
    assert_eq!(view.controls[1].value, "2");
    assert_eq!(view.controls[2].value, "Art: 0, Science: 2");
    assert_eq!(a.reconcile(a.local_pin, Some(&b)).unwrap(), left);
    assert_eq!((a, b), original);
}

#[test]
fn missing_copy_and_missing_author_edits_are_never_filled_by_a_replica() {
    let (a, mut b) = copies();
    let missing = a.reconcile(a.local_pin, None).unwrap();
    assert!(missing.peer_missing());
    assert!(missing.candidate().is_none());
    b.edits[1].clear();
    for (local, peer) in [(&a, &b), (&b, &a)] {
        let report = local.reconcile(local.local_pin, Some(peer)).unwrap();
        assert!(report.author_behind());
        assert!(!report.has_conflict() && !report.peer_missing());
        assert!(report.candidate().is_none());
    }
}

#[test]
fn superseded_conflict_blocks_even_an_identical_final_view() {
    let (mut a, mut b) = copies();
    a.edits = [vec![vote(0), vote(1)], vec![]];
    b.edits = [vec![vote(1), vote(1)], vec![]];
    assert_eq!(
        a.review(a.local_pin).unwrap(),
        b.review(b.local_pin).unwrap()
    );
    let report = a.reconcile(a.local_pin, Some(&b)).unwrap();
    assert!(report.has_conflict());
    assert_eq!(report.authored_here.first_conflict(), Some(1));
    assert!(report.candidate().is_none());
}

#[test]
fn both_logs_are_bounded_and_invalid_tails_fail_atomically() {
    let (mut a, mut b) = copies();
    a.edits = [vec![INC; 50], vec![]];
    b.edits = [vec![], vec![INC; 50]];
    let full = a.reconcile(a.local_pin, Some(&b)).unwrap();
    assert_eq!(full.candidate().unwrap().controls[1].value, "100");
    b.edits[1].push(INC);
    assert!(a.reconcile(a.local_pin, Some(&b)).is_err());
    b.edits[1].pop();
    b.edits[0] = vec![vote(1), vote(usize::MAX)];
    assert!(a.reconcile(a.local_pin, Some(&b)).is_err());
    a.local_actor = usize::MAX;
    assert!(a.reconcile(a.local_pin, None).is_err());
}

#[test]
fn exact_prior_pair_instance_actor_and_package_are_required() {
    let (a, mut b) = copies();
    assert!(a.reconcile(b.local_pin, Some(&b)).is_err());
    assert!(a.reconcile(a.local_pin, Some(&a)).is_err());
    for mismatch in [
        History {
            local_pin: [9; 32],
            ..b.clone()
        },
        History {
            peer_pin: [9; 32],
            ..b.clone()
        },
        History {
            room: [9; 32],
            ..b.clone()
        },
        History {
            instance: [9; 16],
            ..b.clone()
        },
        History {
            local_actor: 0,
            ..b.clone()
        },
        History {
            digest: [9; 32],
            ..b.clone()
        },
    ] {
        assert!(a.reconcile(a.local_pin, Some(&mismatch)).is_err());
    }
    b.project.title.push('!');
    assert!(a.reconcile(a.local_pin, Some(&b)).is_err());
}
