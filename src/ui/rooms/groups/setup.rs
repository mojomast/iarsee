//! Local planning and host-backed assignment review. Direct fingerprints are
//! comparison pins. A provisioner must authenticate the binding to each MLS
//! key, check current identity, policy and recovery, then obtain separate
//! approval for the exact MLS roster before any creation or invitation.
use super::{Click, Fingerprint, Model, Op, Private, Projection, Refusal, Role};
use iarsee_workspaces::BundledTemplate;

#[path = "setup/assignments.rs"]
mod assignments;
#[cfg(test)]
use assignments::{Assignment, ReviewedPlan};
pub use assignments::{AssignmentReview, VerifiedAssignments};
#[path = "setup/view.rs"]
mod view;

const LIMIT: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Privacy {
    FixedRoster,
    AdminInvites,
}

impl Privacy {
    pub fn label(self) -> &'static str {
        match self {
            Self::FixedRoster => "Closed · no later invitations",
            Self::AdminInvites => "Private · administrators may invite later",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Participant {
    pub card: Private,
    pub direct_pin: Fingerprint,
    pub role: Role,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Plan {
    pub local_direct: Option<Fingerprint>,
    pub local_mls: Option<Fingerprint>,
    pub name: Private,
    pub description: Private,
    pub creator_role: Role,
    pub participants: Vec<Participant>,
    pub privacy: Privacy,
    pub workspace: BundledTemplate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Description,
    Card,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Group name · 80 bytes",
            Self::Description => "Optional description · 512 bytes",
            Self::Card => "Participant’s direct device card",
        }
    }
}

pub enum Step {
    Details,
    Edit(Field),
    Compare(Participant),
    Review,
    Staged,
    Assignments(Box<AssignmentReview>),
}

pub struct Draft {
    pub plan: Plan,
    pub step: Step,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Edit(Field),
    Add,
    Remove(usize),
    TogglePrivacy,
    NextWorkspace,
    Review,
    Stage,
    ConfirmAssignments,
    Back,
    Discard,
}

impl Draft {
    pub fn editor(&self) -> Option<(Field, &str)> {
        let Step::Edit(field) = self.step else {
            return None;
        };
        Some((
            field,
            match field {
                Field::Name => &self.plan.name,
                Field::Description => &self.plan.description,
                Field::Card => "",
            },
        ))
    }

    pub(super) fn controls(&self, add: &mut impl FnMut(&'static str, Click)) {
        use Action::*;
        use Click::Setup;
        match self.step {
            Step::Edit(field) => {
                add(
                    if field == Field::Card {
                        "Check card"
                    } else {
                        "Keep text"
                    },
                    Click::Submit,
                );
                add("Edit field", Click::Focus);
                add("Cancel edit", Setup(Back));
            }
            Step::Compare(_) => {
                add("Reject card", Setup(Back));
                add("Fingerprint matches · Add", Setup(Add));
            }
            Step::Details => {
                add("Group name", Setup(Edit(Field::Name)));
                add("Description", Setup(Edit(Field::Description)));
                let n = self.plan.participants.len();
                if n < LIMIT {
                    add("Add participant", Setup(Edit(Field::Card)));
                }
                for (i, label) in [
                    "Remove 1", "Remove 2", "Remove 3", "Remove 4", "Remove 5", "Remove 6",
                    "Remove 7", "Remove 8",
                ]
                .into_iter()
                .take(n)
                .enumerate()
                {
                    add(label, Setup(Remove(i)));
                }
                add("Change privacy", Setup(TogglePrivacy));
                add("Next workspace", Setup(NextWorkspace));
                if !self.plan.name.is_empty() && n > 0 {
                    add("Review group", Setup(Review));
                }
                add("Discard draft", Setup(Discard));
            }
            Step::Review => {
                add("Edit setup", Setup(Back));
                add("Approve local draft", Setup(Stage));
            }
            Step::Staged => {
                add("Revise draft", Setup(Back));
                add("Discard plan", Setup(Discard));
            }
            Step::Assignments(_) => {
                add("Reject and revise", Setup(Back));
                add("I checked every assignment", Setup(ConfirmAssignments));
            }
        }
    }

    fn save(&mut self, input: Private) -> Result<(), &'static str> {
        use iarsee_room_core::printable;
        let plan = &mut self.plan;
        match self.step {
            Step::Edit(Field::Name) if printable(&input, 80) => plan.name = input,
            Step::Edit(Field::Description) if input.is_empty() || printable(&input, 512) => {
                plan.description = input
            }
            Step::Edit(Field::Card) => {
                let pin = iarsee_direct::fingerprint(&input)
                    .map_err(|_| "Invalid direct device card. Ask for a fresh card.")?;
                return self.compare(input, pin);
            }
            _ => return Err("Use a single line within the limit. A group name is required."),
        }
        self.step = Step::Details;
        Ok(())
    }

    fn compare(&mut self, card: Private, pin: Fingerprint) -> Result<(), &'static str> {
        if Some(pin) == self.plan.local_direct
            || self.plan.participants.iter().any(|p| p.direct_pin == pin)
        {
            return Err("This device is already included.");
        }
        self.step = Step::Compare(Participant {
            card,
            direct_pin: pin,
            role: Role::Member,
        });
        Ok(())
    }
}

impl Model {
    /// The generation is valid only in this open panel. Recheck immediately
    /// before presenting the provisioner's separate MLS review; never replay.
    pub fn staged(&self, device: Option<Fingerprint>) -> Option<(u64, &Plan)> {
        let draft = self.setup.as_ref()?;
        (draft.plan.local_direct == device && matches!(draft.step, Step::Staged))
            .then_some((self.generation, &draft.plan))
    }

    pub fn setup_action(&mut self, op: Op, input: Private, device: Option<Fingerprint>) {
        use Action::*;
        use Click::Setup;
        let Op::Act(_, click) = op else { return };
        if !self.allows(op) || click == Click::Focus {
            return;
        }
        self.generation += 1;
        self.notice = None;
        if click == Setup(Start) {
            self.setup = Some(Draft {
                plan: Plan {
                    local_direct: device,
                    local_mls: match self.projection {
                        Some(Projection::Index { local, .. }) => Some(local),
                        _ => None,
                    },
                    name: Private::default(),
                    description: Private::default(),
                    creator_role: Role::Admin,
                    participants: vec![],
                    privacy: Privacy::FixedRoster,
                    workspace: BundledTemplate::Classic,
                },
                step: Step::Details,
            });
            return;
        }
        let Some(draft) = &mut self.setup else { return };
        if device != draft.plan.local_direct {
            self.invalidate(Refusal::Changed);
            return;
        }
        let plan = &mut draft.plan;
        match click {
            Setup(Edit(field)) => draft.step = Step::Edit(field),
            Click::Submit => self.notice = draft.save(input).err(),
            Setup(Add) => {
                if let Step::Compare(p) = std::mem::replace(&mut draft.step, Step::Details) {
                    plan.participants.push(p);
                }
            }
            Setup(Remove(i)) => {
                plan.participants.remove(i);
            }
            Setup(TogglePrivacy) => {
                plan.privacy = match plan.privacy {
                    Privacy::FixedRoster => Privacy::AdminInvites,
                    Privacy::AdminInvites => Privacy::FixedRoster,
                }
            }
            Setup(NextWorkspace) => {
                use BundledTemplate::*;
                plan.workspace = match plan.workspace {
                    Classic => Friends,
                    Friends => CreativeStudio,
                    CreativeStudio => Developer,
                    Developer => Classic,
                };
            }
            Setup(Review) => draft.step = Step::Review,
            Setup(Stage) => draft.step = Step::Staged,
            // Only take_reviewed may consume this action with live host facts.
            Setup(ConfirmAssignments) => {
                draft.step = Step::Review;
                self.notice = Some(Refusal::Changed.message());
            }
            Setup(Back) => draft.step = Step::Details,
            Setup(Discard) => self.setup = None,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Control;
    use super::{Action::*, Click::Setup, *};

    mod assignment_tests {
        include!("setup/assignment_tests.rs");
    }

    const LOCAL: Option<Fingerprint> = Some([1; 32]);
    const PEER: Fingerprint = [2; 32];

    fn op(m: &Model, click: Click) -> Op {
        let target = Op::Act(m.generation, click);
        assert!(m.allows(target));
        target
    }

    fn press(m: &mut Model, click: Click, text: &str) {
        m.setup_action(op(m, click), Private::new(text.into()), LOCAL);
    }

    fn start() -> Model {
        let mut m = Model::default();
        m.act(Op::Open, Private::default(), None);
        press(&mut m, Setup(Start), "");
        m
    }

    // Supply only the parser output for comparison; no device keys required.
    fn compare(m: &mut Model) {
        press(m, Setup(Edit(Field::Card)), "");
        m.setup
            .as_mut()
            .unwrap()
            .compare(Private::new("public card".into()), PEER)
            .unwrap();
    }

    fn review() -> Model {
        let mut m = start();
        press(&mut m, Setup(Edit(Field::Name)), "");
        press(&mut m, Click::Submit, "Study");
        press(&mut m, Setup(Edit(Field::Description)), "");
        press(&mut m, Click::Submit, "Reading list");
        press(&mut m, Setup(TogglePrivacy), "");
        press(&mut m, Setup(NextWorkspace), "");
        compare(&mut m);
        press(&mut m, Setup(Add), "");
        press(&mut m, Setup(Review), "");
        m
    }

    #[test]
    fn local_approval_exposes_only_the_reviewed_plan() {
        let mut m = review();
        assert!(m.staged(LOCAL).is_none());
        press(&mut m, Setup(Stage), "");
        assert!(m.projection.is_none() && !m.waiting());
        let (generation, plan) = m.staged(LOCAL).unwrap();
        assert!(plan.local_mls.is_none() && plan.creator_role == Role::Admin);
        assert_eq!(plan.name.as_str(), "Study");
        assert_eq!(plan.description.as_str(), "Reading list");
        assert!(
            plan.privacy == Privacy::AdminInvites
                && matches!(plan.workspace, BundledTemplate::Friends)
        );
        assert_eq!(plan.participants.len(), 1);
        let p = &plan.participants[0];
        assert!(p.direct_pin == PEER && p.role == Role::Member && p.card.as_str() == "public card");
        assert!(m.staged(None).is_none());
        press(&mut m, Setup(Back), "");
        assert!(m.staged(LOCAL).is_none());
        press(&mut m, Setup(Review), "");
        press(&mut m, Setup(Stage), "");
        assert_ne!(m.staged(LOCAL).unwrap().0, generation);
        m.close();
        assert!(m.setup.is_none());
    }

    #[test]
    fn rejected_cards_self_duplicates_and_stale_confirmation_cannot_add() {
        let mut m = start();
        press(&mut m, Setup(Edit(Field::Card)), "");
        press(&mut m, Click::Submit, "iarsee-device-v1.invalid");
        assert!(m.notice.is_some());
        assert!(
            m.setup
                .as_mut()
                .unwrap()
                .compare(Private::default(), LOCAL.unwrap())
                .is_err()
        );
        press(&mut m, Setup(Back), "");
        compare(&mut m);
        let stale = op(&m, Setup(Add));
        press(&mut m, Setup(Back), "");
        compare(&mut m);
        m.setup_action(stale, Private::default(), LOCAL);
        assert!(m.setup.as_ref().unwrap().plan.participants.is_empty());
        press(&mut m, Setup(Add), "");
        press(&mut m, Setup(Edit(Field::Card)), "");
        assert!(
            m.setup
                .as_mut()
                .unwrap()
                .compare(Private::default(), PEER)
                .is_err()
        );
    }

    #[test]
    fn revisions_device_change_and_host_invalidation_revoke_review() {
        let mut m = review();
        let stale = op(&m, Setup(Stage));
        press(&mut m, Setup(Back), "");
        press(&mut m, Setup(TogglePrivacy), "");
        press(&mut m, Setup(Review), "");
        m.setup_action(stale, Private::default(), LOCAL);
        assert!(m.staged(LOCAL).is_none());
        m.setup_action(op(&m, Setup(Stage)), Private::default(), None);
        assert!(m.setup.is_none());
        let mut m = review();
        press(&mut m, Setup(Stage), "");
        m.invalidate(Refusal::Changed);
        assert!(m.staged(LOCAL).is_none());
    }

    #[test]
    fn fields_limits_and_keyboard_controls_follow_current_step() {
        let mut m = start();
        for (field, limit) in [(Field::Name, 80), (Field::Description, 512)] {
            press(&mut m, Setup(Edit(field)), "");
            assert!(matches!(
                m.controls().as_slice(),
                [
                    Control(_, Op::Act(_, Click::Submit)),
                    Control(_, Op::Act(_, Click::Focus)),
                    Control(_, Op::Act(_, Setup(Back)))
                ]
            ));
            for bad in ["  ", "bad\nline", "\u{202e}bad", &"a".repeat(limit + 1)] {
                press(&mut m, Click::Submit, bad);
                assert!(m.notice.is_some());
            }
            press(&mut m, Click::Submit, &"a".repeat(limit));
            assert!(m.notice.is_none());
        }
        assert!(!m.allows(Op::Act(m.generation, Setup(Review))));
        compare(&mut m);
        press(&mut m, Setup(Add), "");
        press(&mut m, Setup(Remove(0)), "");
        assert!(!m.allows(Op::Act(m.generation, Setup(Review))));
        press(&mut m, Setup(Discard), "");
        assert!(m.setup.is_none());
    }
}
