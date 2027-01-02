//! Shared controls for one authorized instance. The native caller supplies
//! the authenticated actor slot (0 or 1) and enforces the instance lifetime.

use crate::{Action, Project, Session, View};

// Even if both actors spend every edit on the same maximum-step counter,
// 2 * 50 actions at 100 each fit the session's 10,000 count limit.
const EDITS_PER_ACTOR: u64 = 50;

/// Control and option indices are zero-based in the validated snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Increment { control: usize },
    Vote { control: usize, option: usize },
}

pub struct Live {
    session: Session,
    accepted: [Vec<Edit>; 2],
}

impl Live {
    pub fn new(project: &Project) -> Result<Self, String> {
        Ok(Self {
            session: Session::new(project)?,
            accepted: std::array::from_fn(|_| Vec::with_capacity(EDITS_PER_ACTOR as usize)),
        })
    }

    /// Replay this instance's private histories for local review after interruption.
    /// The host supplies the same participant's old and new authenticated slots
    /// and must obtain both participants' explicit reapproval before resuming.
    /// Neither a project match nor the rebuilt state proves identity or consent.
    pub fn rebuild(
        &self,
        project: &Project,
        local_actor: usize,
        next_local_actor: usize,
    ) -> Result<Self, String> {
        if local_actor > 1 || next_local_actor > 1 {
            return Err("invalid live actor".into());
        }
        if project != &self.session.project {
            return Err("live project changed".into());
        }
        if self.progress().into_iter().any(|n| n > EDITS_PER_ACTOR) {
            return Err("live history exceeds edit limit".into());
        }

        // Increments commute and votes replace only that actor's own choice.
        // Preserve each history's sequence order, including superseded votes.
        let slots = if local_actor == next_local_actor {
            [0, 1]
        } else {
            [1, 0]
        };
        let mut rebuilt = Self::new(project)?;
        for (actor, history) in slots.into_iter().zip(&self.accepted) {
            for (index, edit) in history.iter().enumerate() {
                rebuilt.apply(actor, index as u64 + 1, edit.clone())?;
            }
        }
        Ok(rebuilt)
    }

    /// Each actor starts at sequence 1. Only an exact replay returns `Ok(false)`.
    pub fn apply(&mut self, actor: usize, sequence: u64, edit: Edit) -> Result<bool, String> {
        let history = self.accepted.get_mut(actor).ok_or("invalid live actor")?;
        if !(1..=EDITS_PER_ACTOR).contains(&sequence) {
            return Err("live sequence out of range".into());
        }
        let index = (sequence - 1) as usize;
        if let Some(previous) = history.get(index) {
            return if previous == &edit {
                Ok(false)
            } else {
                Err("conflicting live edit".into())
            };
        }
        if index != history.len() {
            return Err("live sequence gap".into());
        }

        let control_id = |index: usize| {
            self.session
                .project
                .controls
                .get(index)
                .map(|control| control.id().to_owned())
                .ok_or("unknown live control")
        };
        let action = match edit {
            Edit::Increment { control } => Action::Increment {
                control: control_id(control)?,
            },
            Edit::Vote { control, option } => Action::Vote {
                control: control_id(control)?,
                participant: actor.to_string(),
                option,
            },
        };
        self.session.apply(action)?;
        history.push(edit);
        Ok(true)
    }

    pub fn view(&self) -> View {
        self.session.view()
    }

    /// Private, ordered actor history. Hosts must authorize retransmission separately.
    pub fn history(&self, actor: usize) -> Option<&[Edit]> {
        self.accepted.get(actor).map(Vec::as_slice)
    }

    /// Last accepted sequence for each actor, or zero before their first edit.
    pub fn progress(&self) -> [u64; 2] {
        self.accepted.each_ref().map(|history| history.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::Edit::{Increment, Vote};
    use super::*;
    use crate::{bundled_project, Control};

    const INC: Edit = Increment { control: 1 };

    fn vote(option: usize) -> Edit {
        Vote { control: 2, option }
    }

    #[test]
    fn rebuild_preserves_sequences_and_vote_ownership_across_role_changes() {
        let project = bundled_project();
        let mut live = Live::new(&project).unwrap();
        assert_eq!(live.apply(0, 1, vote(0)), Ok(true));
        assert_eq!(live.apply(1, 1, vote(0)), Ok(true));
        assert_eq!(live.apply(0, 2, INC), Ok(true));
        assert_eq!(live.apply(0, 3, vote(1)), Ok(true));
        let before = live.view();

        let mut swapped = live.rebuild(&project, 0, 1).unwrap();
        assert_eq!(swapped.progress(), [1, 3]);
        assert_eq!(swapped.view(), before);
        assert_eq!(swapped.apply(1, 1, vote(0)), Ok(false));
        assert!(swapped.apply(1, 2, vote(1)).is_err());
        assert_eq!(swapped.apply(1, 2, INC), Ok(false));
        assert_eq!(swapped.apply(1, 4, vote(0)), Ok(true));
        assert_eq!(swapped.view().controls[2].value, "Art: 2, Science: 0");

        let same = swapped.rebuild(&project, 1, 1).unwrap();
        assert_eq!(same.accepted, swapped.accepted);
        let mut restored = same.rebuild(&project, 1, 0).unwrap();
        assert_eq!(restored.progress(), [4, 1]);
        assert_eq!(restored.view(), swapped.view());
        assert_eq!(restored.apply(1, 2, vote(1)), Ok(true));
        assert_eq!(restored.view(), before);
        assert_eq!(live.progress(), [3, 1]);
        assert_eq!(live.view(), before);
    }

    #[test]
    fn rebuild_requires_valid_slots_and_the_exact_project() {
        let project = bundled_project();
        let live = Live::new(&project).unwrap();
        for (old, new) in [(2, 0), (1, usize::MAX), (2, 2)] {
            assert!(live.rebuild(&project, old, new).is_err());
        }
        let mut changed = project.clone();
        changed.lineage[0].author.push('!');
        changed.validate().unwrap();
        assert!(live.rebuild(&changed, 0, 0).is_err());
        let mut reordered = project.clone();
        reordered.controls.swap(1, 2);
        reordered.validate().unwrap();
        assert!(live.rebuild(&reordered, 0, 1).is_err());
        let empty = live.rebuild(&project, 0, 0).unwrap();
        assert_eq!(empty.progress(), [0, 0]);
        assert_eq!(empty.view(), live.view());
    }

    #[test]
    fn rebuild_rechecks_private_histories_without_partial_replay() {
        let project = bundled_project();
        let mut live = Live::new(&project).unwrap();
        assert_eq!(live.apply(0, 1, INC), Ok(true));
        assert_eq!(live.apply(1, 1, vote(1)), Ok(true));
        let before = live.view();
        for invalid in [
            Increment {
                control: usize::MAX,
            },
            Increment { control: 2 },
            vote(usize::MAX),
        ] {
            live.accepted[1][0] = invalid;
            assert!(live.rebuild(&project, 0, 1).is_err());
            assert_eq!(live.view(), before);
        }
        live.accepted[1] = vec![INC; EDITS_PER_ACTOR as usize + 1];
        assert!(live.rebuild(&project, 1, 1).is_err());
        live.accepted[1] = vec![vote(1)];
        assert_eq!(live.rebuild(&project, 0, 1).unwrap().view(), before);
    }

    #[test]
    fn interleaved_and_grouped_edits_converge_after_revotes() {
        let edits = [[vote(0), INC, vote(1)], [INC, vote(0), INC]];
        let run = |order: [usize; 6]| {
            let mut live = Live::new(&bundled_project()).unwrap();
            for actor in order {
                let done = live.progress()[actor];
                let edit = edits[actor][done as usize].clone();
                assert_eq!(live.apply(actor, done + 1, edit), Ok(true));
            }
            assert_eq!(live.progress(), [3, 3]);
            live.view()
        };
        let view = run([0, 0, 0, 1, 1, 1]);
        assert_eq!(view, run([1, 0, 1, 0, 1, 0]));
        assert_eq!(view.controls[1].value, "3");
        assert_eq!(view.controls[2].value, "Art: 1, Science: 1");
    }

    #[test]
    fn gaps_can_be_retried_and_old_votes_cannot_overwrite_newer_ones() {
        let mut live = Live::new(&bundled_project()).unwrap();
        assert_eq!(live.apply(0, 1, vote(0)), Ok(true));
        let before = live.view();
        assert!(live.apply(0, 3, INC).is_err());
        assert_eq!(live.progress(), [1, 0]);
        assert_eq!(live.view(), before);
        assert_eq!(live.apply(0, 2, vote(1)), Ok(true));
        assert_eq!(live.apply(0, 3, INC), Ok(true));
        let after = live.view();
        assert_eq!(live.apply(0, 1, vote(0)), Ok(false));
        assert!(live.apply(0, 1, vote(1)).is_err());
        assert_eq!(live.apply(0, 3, INC), Ok(false));
        assert_eq!(live.progress(), [3, 0]);
        assert_eq!(live.view(), after);
    }

    #[test]
    fn invalid_inputs_leave_the_next_sequence_available() {
        let mut project = bundled_project();
        let mut live = Live::new(&project).unwrap();
        project.controls.clear();
        assert!(Live::new(&project).is_err());
        let initial = live.view();
        for (actor, sequence, edit) in [
            (2, 1, INC),
            (usize::MAX, 1, INC),
            (1, 0, INC),
            (1, u64::MAX, INC),
            (
                1,
                1,
                Increment {
                    control: usize::MAX,
                },
            ),
            (1, 1, Increment { control: 0 }),
            (
                1,
                1,
                Vote {
                    control: 1,
                    option: 0,
                },
            ),
            (1, 1, vote(2)),
            (1, 1, vote(usize::MAX)),
        ] {
            assert!(live.apply(actor, sequence, edit).is_err());
            assert_eq!(live.progress(), [0, 0]);
            assert_eq!(live.view(), initial);
        }
        assert_eq!(live.apply(1, 1, INC), Ok(true));
        assert_eq!(live.progress(), [0, 1]);
    }

    #[test]
    fn each_actor_can_exhaust_its_budget_in_either_order() {
        let mut project = bundled_project();
        if let Control::Counter { step, .. } = &mut project.controls[1] {
            *step = 100;
        }
        let run = |order: [usize; 2]| {
            let mut live = Live::new(&project).unwrap();
            for actor in order {
                for sequence in 1..=50 {
                    assert_eq!(live.apply(actor, sequence, INC), Ok(true));
                }
                assert!(live.apply(actor, 51, vote(0)).is_err());
                assert_eq!(live.apply(actor, 1, INC), Ok(false));
                assert!(live.apply(actor, 50, vote(1)).is_err());
            }
            assert_eq!(live.progress(), [50, 50]);
            let mut rebuilt = live.rebuild(&project, 0, 1).unwrap();
            assert_eq!(rebuilt.progress(), [50, 50]);
            assert_eq!(rebuilt.view(), live.view());
            for actor in order {
                assert_eq!(rebuilt.apply(actor, 50, INC), Ok(false));
                assert!(rebuilt.apply(actor, 51, INC).is_err());
            }
            rebuilt.view()
        };
        let view = run([0, 1]);
        assert_eq!(view, run([1, 0]));
        assert_eq!(view.controls[1].value, "10000");
    }
}
