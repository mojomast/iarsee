//! Receiver-side checks for an already selected Commit. Only the receiving
//! host has the MLS state needed to verify the sender and the update path.

use super::*;
use crate::active::verified_roster;
use openmls::prelude::{
    BasicCredential, MlsGroup, OpenMlsProvider, ProcessedMessageContent, Sender,
};

impl View {
    /// Apply one peer self-update from a freshly authenticated ordered suffix.
    /// `self` must be the installed cursor. This does not establish freshness
    /// by itself. Serialize through installation; processing can mutate MLS
    /// state even on failure. Stop the session on any error.
    pub fn apply_self_update(
        &self,
        step: &Transition,
        policy: &mut Membership,
        (group, provider): (&mut MlsGroup, &impl OpenMlsProvider),
        local: &Pin,
        now: u64,
    ) -> Result<Self, Error> {
        if step.action() != Action::SelfUpdated || step.actor() == local {
            return Err(Error::Invalid);
        }
        let next = self.successor(step)?;
        let base = policy.head();
        let source = verified_roster(group, local).map_err(|_| Error::Invalid)?;
        policy.check_roster(&source).map_err(|_| Error::Conflict)?;
        if !self.matches_public_head(&base)
            || self.members.len() != group.members().count()
            || self
                .members
                .iter()
                .any(|(id, role, _)| policy.role(&id.0) != Some(*role))
        {
            return Err(Error::Conflict);
        }

        let message = step.change.message()?;
        let processed = group
            .process_message(provider, message)
            .map_err(|_| Error::Invalid)?;
        let Sender::Member(index) = processed.sender() else {
            return Err(Error::WrongDevice);
        };
        let sender = group.member_at(*index).ok_or(Error::WrongDevice)?;
        let basic =
            BasicCredential::try_from(sender.credential.clone()).map_err(|_| Error::WrongDevice)?;
        if processed.credential() != &sender.credential
            || basic.identity() != step.actor().identity()
            || sender.signature_key.as_slice() != step.actor().signing_key()
        {
            return Err(Error::WrongDevice);
        }
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            return Err(Error::Invalid);
        };
        if staged.queued_proposals().next().is_some() {
            return Err(Error::Invalid);
        }
        let path = staged.update_path_leaf_node().ok_or(Error::Invalid)?;
        if path.credential() != &sender.credential
            || path.signature_key().as_slice() != step.actor().signing_key()
        {
            return Err(Error::WrongDevice);
        }
        let selected = Zeroizing::new(
            staged
                .epoch_authenticator()
                .ok_or(Error::Invalid)?
                .as_slice()
                .to_vec(),
        );
        group
            .merge_staged_commit(provider, *staged)
            .map_err(|_| Error::Invalid)?;
        if group.epoch_authenticator().as_slice() != selected.as_slice() {
            return Err(Error::Conflict);
        }
        let roster = verified_roster(group, local).map_err(|_| Error::Invalid)?;
        policy
            .advance_epoch(&base, step.actor(), roster, now)
            .map_err(|_| Error::Conflict)?;
        Ok(next)
    }
}
