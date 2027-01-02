//! Creator-side projection of provision::Assignments. The host authenticates
//! every binding and the operator before offering this snapshot. Copy group(),
//! operator() and members() in order; never join records by display name.
//! Keep the original Assignments under the host lease. Review::assignments
//! must independently recheck it and all consents at execution.
use super::{Action, Click, Fingerprint, Model, Op, Plan, Role, Step};
use std::time::Instant;

#[derive(Clone, PartialEq, Eq)]
pub struct Assignment {
    pub direct: Fingerprint,
    /// Exact BasicCredential bytes, including non-text identities.
    pub identity: Vec<u8>,
    pub signing_key: Fingerprint,
    pub role: Role,
    /// Presentation only. Equal labels are allowed.
    pub name: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedAssignments {
    /// From Model::staged at the start of the host request.
    pub plan_generation: u64,
    /// Host lease revision. Rotate on any evidence, consent or session change.
    pub revision: u64,
    pub expires_at: Instant,
    pub group: Fingerprint,
    pub operator: Fingerprint,
    /// Creator first, then recipients in staged card / KeyPackage order.
    pub members: Vec<Assignment>,
}

impl VerifiedAssignments {
    fn matches_plan(&self, plan: &Plan) -> bool {
        if self.revision == 0
            || self.group == [0; 32]
            || self.operator == [0; 32]
            || !(2..=3).contains(&self.members.len())
            || self.members.len() != plan.participants.len() + 1
            || plan.creator_role != Role::Admin
        {
            return false;
        }
        let creator = &self.members[0];
        if Some(creator.direct) != plan.local_direct
            || creator.role != plan.creator_role
            || plan.local_mls.is_some_and(|key| key != creator.signing_key)
        {
            return false;
        }
        for (i, member) in self.members.iter().enumerate() {
            if member.direct == [0; 32]
                || member.direct == self.operator
                || member.signing_key == [0; 32]
                || !(1..=255).contains(&member.identity.len())
                || !iarsee_room_core::printable(&member.name, 80)
                || self.members[..i].iter().any(|other| {
                    member.direct == other.direct
                        || member.identity == other.identity
                        || member.signing_key == other.signing_key
                })
            {
                return false;
            }
            if i > 0 {
                let participant = &plan.participants[i - 1];
                if participant.direct_pin != member.direct || participant.role != member.role {
                    return false;
                }
            }
        }
        true
    }
}

pub struct AssignmentReview {
    pub(super) plan: Plan,
    pub(super) verified: VerifiedAssignments,
}

/// Single-use UI decision, not operator approval, peer acceptance, or proof
/// of installation. The host must still validate the lease before use.
#[must_use]
pub struct ReviewedPlan(Box<AssignmentReview>);

impl ReviewedPlan {
    pub fn into_parts(self) -> (Plan, VerifiedAssignments) {
        (self.0.plan, self.0.verified)
    }
}

impl Model {
    /// Call on delivery from the trusted host, before rendering. Only a
    /// currently staged plan can open a new review. Ignore late responses.
    pub fn review_assignments(
        &mut self,
        device: Option<Fingerprint>,
        verified: VerifiedAssignments,
    ) -> bool {
        let Some((generation, plan)) = self.staged(device) else {
            return false;
        };
        if verified.plan_generation != generation
            || verified.expires_at <= Instant::now()
            || !verified.matches_plan(plan)
        {
            return false;
        }
        let review = AssignmentReview {
            plan: plan.clone(),
            verified,
        };
        self.generation += 1;
        self.notice = None;
        self.setup.as_mut().unwrap().step = Step::Assignments(Box::new(review));
        true
    }

    /// Poll on every tick and host change, passing None on loss of evidence.
    /// A changed lease, even with identical visible fields, requires restaging.
    pub fn refresh_assignments(
        &mut self,
        device: Option<Fingerprint>,
        current: Option<&VerifiedAssignments>,
    ) -> bool {
        let Some(draft) = &mut self.setup else {
            return false;
        };
        let Step::Assignments(review) = &draft.step else {
            return false;
        };
        if device != draft.plan.local_direct {
            self.invalidate(super::Refusal::Changed);
            return true;
        }
        if review.verified.expires_at > Instant::now()
            && current == Some(&review.verified)
            && draft.plan == review.plan
        {
            return false;
        }
        self.generation += 1;
        draft.step = Step::Review;
        self.notice = Some(
            "Assignment review expired or changed. Check the plan and obtain fresh assignments.",
        );
        true
    }

    /// Intercept ConfirmAssignments before setup_action. Pass a fresh host
    /// read, never a value recovered from the rendered controls. Consume the
    /// exact displayed snapshot once; no operation is sent by this method.
    pub fn take_reviewed(
        &mut self,
        op: Op,
        device: Option<Fingerprint>,
        current: Option<&VerifiedAssignments>,
    ) -> Option<ReviewedPlan> {
        if self.refresh_assignments(device, current)
            || !matches!(op, Op::Act(_, Click::Setup(Action::ConfirmAssignments)))
            || !self.allows(op)
        {
            return None;
        }
        let Step::Assignments(review) = self.setup.take()?.step else {
            return None;
        };
        self.generation += 1;
        self.notice = Some("Assignments reviewed. Group installation remains unconfirmed.");
        Some(ReviewedPlan(review))
    }
}
