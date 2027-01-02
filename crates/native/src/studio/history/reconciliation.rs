//! Read-only preflight for independently recovered Studio copies. Never
//! stage the preview as history or relay another device's edits as our own.
use super::{EditComparison, EditRelation, History, INVALID, STALE, Service, View};

#[cfg(test)]
mod tests;

/// Counts are relative to the reviewing device, independent of which device
/// hosts the next room. No log, writable session, or permission is returned.
#[derive(Debug, Eq, PartialEq)]
pub struct Reconciliation {
    pub authored_here: EditComparison,
    pub authored_by_peer: EditComparison,
    candidate: Option<View>,
}

impl Reconciliation {
    /// Available only when both authors retain their entire known sequence
    /// and neither log conflicts. A view never authorizes sync or effects.
    pub fn candidate(&self) -> Option<&View> {
        self.candidate.as_ref()
    }

    pub fn peer_missing(&self) -> bool {
        self.authored_by_peer.peer_count.is_none()
    }

    pub fn has_conflict(&self) -> bool {
        self.authored_here.first_conflict().is_some()
            || self.authored_by_peer.first_conflict().is_some()
    }

    /// Only the original author may supply a suffix on the native sync path.
    /// If that author's copy is behind, neither device may fill in for them.
    pub fn author_behind(&self) -> bool {
        self.authored_here.relation == EditRelation::LocalPrefix
            || self.authored_by_peer.relation == EditRelation::PeerPrefix
    }
}

impl History {
    /// Compare authenticated, inactive copies of the *same prior instance*.
    /// The caller must authenticate the copies and recheck storage revisions.
    /// `None` means no peer evidence, distinct from a verified empty log.
    /// Do not send protected copies to obtain this comparison.
    pub fn reconcile(
        &self,
        owner: [u8; 32],
        peer: Option<&History>,
    ) -> Result<Reconciliation, String> {
        let mut preview = self.rebuild(owner)?;
        let here = self.local_actor;
        let other = 1 - here;
        if let Some(p) = peer {
            if p.local_pin != self.peer_pin
                || p.peer_pin != owner
                || p.room != self.room
                || p.instance != self.instance
                || p.digest != self.digest
                || p.local_actor != other
                || p.project != self.project
            {
                return Err(STALE.into());
            }
            // Validate the whole peer copy, even a conflicting or ignored tail.
            p.rebuild(self.peer_pin)?;
        }
        let compare = |actor: usize| {
            EditComparison::compare(&self.edits[actor], peer.map(|p| p.edits[actor].as_slice()))
        };
        let mut result = Reconciliation {
            authored_here: compare(here),
            authored_by_peer: compare(other),
            candidate: None,
        };
        if let Some(p) = peer
            && !result.has_conflict()
            && !result.author_behind()
        {
            // The local author's complete log is already present. Only append
            // the peer author's verified suffix to this disposable reducer.
            for (i, edit) in p.edits[other]
                .iter()
                .enumerate()
                .skip(self.edits[other].len())
            {
                if !preview.apply(other, i as u64 + 1, edit.clone())? {
                    return Err(INVALID.into());
                }
            }
            result.candidate = Some(preview.view());
        }
        Ok(result)
    }
}

impl Service {
    /// Recheck the staged interruption before displaying a comparison. No
    /// connection, retry, approval, sync or host state change occurs here.
    /// To resume, both participants still need a fresh invitation, renewal
    /// and explicit sync through the existing native flow.
    pub fn review_studio_reconciliation(
        &self,
        reviewed: &History,
        peer: Option<&History>,
    ) -> Result<Reconciliation, String> {
        if self.session.is_some()
            || self.interrupted_binding() != Some(reviewed.binding())
            || self.studio_history().as_ref() != Some(reviewed)
        {
            return Err(STALE.into());
        }
        reviewed.reconcile(self.device_pin().ok_or(STALE)?, peer)
    }
}
