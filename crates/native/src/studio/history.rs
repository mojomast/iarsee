//! Inactive, device-private copies. The host must authenticate storage and
//! compare the entire reviewed record and revision before staging a retry.
use super::*;
use crate::{Interrupted, Service, SessionBinding};

mod comparison;
mod reconciliation;
pub use comparison::{EditComparison, EditRelation};
pub use reconciliation::Reconciliation;

#[cfg(test)]
mod tests;

/// Only inert project data and ordered actor logs. No invitation, device key,
/// approval, sync decision, retry budget or writable session is exported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct History {
    pub local_pin: [u8; 32],
    pub peer_pin: [u8; 32],
    pub room: [u8; 32],
    pub instance: [u8; 16],
    pub digest: [u8; 32],
    pub project: Project,
    pub local_actor: usize,
    pub edits: [Vec<Edit>; 2],
}

impl History {
    pub fn binding(&self) -> SessionBinding {
        SessionBinding {
            room: self.room,
            local_pin: self.local_pin,
            peer_pin: self.peer_pin,
        }
    }

    fn rebuild(&self, owner: [u8; 32]) -> Result<Live, String> {
        if self.local_pin != owner
            || self.local_pin == self.peer_pin
            || [owner, self.peer_pin, self.room].contains(&[0; 32])
            || self.instance == [0; 16]
            || self.local_actor > 1
            || self.edits.iter().any(|edits| edits.len() > HISTORY_LIMIT)
        {
            return Err(INVALID.into());
        }
        let package = zeroize::Zeroizing::new(iarsee_studio::export(&self.project)?);
        let digest: [u8; 32] = Sha256::digest(&*package).into();
        if self.digest != digest {
            return Err(INVALID.into());
        }
        check_size(&self.project)?;
        let mut live = Live::new(&self.project)?;
        for (actor, edits) in self.edits.iter().enumerate() {
            for (index, edit) in edits.iter().enumerate() {
                live.apply(actor, index as u64 + 1, edit.clone())?;
            }
        }
        Ok(live)
    }

    /// Validate all edits, including superseded votes, before exposing a view.
    pub fn review(&self, owner: [u8; 32]) -> Result<View, String> {
        Ok(self.rebuild(owner)?.view())
    }
}

// Private event payload. Enqueue with the corresponding snapshot, never in
// the transport or the public Event, so a later edit cannot race ahead of it.
pub(crate) struct Logs {
    room: RoomId,
    actor: usize,
    edits: [Vec<Edit>; 2],
}

impl Logs {
    fn new(room: RoomId, actor: usize, live: &Live) -> Option<Self> {
        Some(Self {
            room,
            actor,
            edits: [live.history(0)?.to_vec(), live.history(1)?.to_vec()],
        })
    }

    fn history(
        self,
        binding: SessionBinding,
        instance: [u8; 16],
        digest: [u8; 32],
        project: &Project,
    ) -> Option<History> {
        if self.room.0 != binding.room[..16] {
            return None;
        }
        Some(History {
            local_pin: binding.local_pin,
            peer_pin: binding.peer_pin,
            room: binding.room,
            instance,
            digest,
            project: project.clone(),
            local_actor: self.actor,
            edits: self.edits,
        })
    }

    pub(crate) fn attach(self, binding: SessionBinding, snapshot: &Snapshot) -> Option<History> {
        if snapshot.phase != Phase::Active
            || snapshot.view.is_none()
            || self.edits.each_ref().map(|v| v.len() as u64) != snapshot.progress
        {
            return None;
        }
        self.history(
            binding,
            snapshot.instance,
            snapshot.digest,
            &snapshot.project,
        )
    }
}

impl Studio {
    pub(crate) fn active_logs(&self) -> Option<Box<Logs>> {
        let State::Live(live, Step::Active) = &self.current.as_ref()?.state else {
            return None;
        };
        Logs::new(self.room, usize::from(!self.creator), live).map(Box::new)
    }
}

impl Service {
    /// Return the last displayed active state or an authenticated interruption.
    /// A pending decision, edit, stop or retry cannot be captured as current.
    pub fn studio_history(&self) -> Option<History> {
        let owner = self.device_pin()?;
        if let Some(s) = self.session.as_ref() {
            let binding = self.session_binding()?;
            let h = s.studio_history.as_deref()?;
            if owner != binding.local_pin
                || binding != h.binding()
                || s.studio != Some((h.instance, Phase::Active))
                || s.retired == Some(h.instance)
                || s.studio_pending != 0
                || s.studio_edits != 0
                || s.events.is_closed()
                || !s.events.is_empty()
            {
                return None;
            }
            return Some(h.clone());
        }
        let binding = self.interrupted_binding()?;
        let saved = self.interrupted.as_ref()?.studio.as_ref()?.get()?;
        let h = Logs::new(saved.room, saved.actor, &saved.live)?.history(
            binding,
            saved.instance,
            saved.digest,
            &saved.project,
        )?;
        h.review(owner).ok()?;
        Some(h)
    }

    /// Stage the exact, independently re-read protected copy. This starts no
    /// worker. The ordinary retry flow checks both pins and a fresh invitation;
    /// its authenticated hello must match the previous room and instance.
    pub fn stage_studio_history(
        &mut self,
        reviewed: &History,
        current: History,
    ) -> Result<(), String> {
        if self.session.is_some() || self.interrupted.is_some() || reviewed != &current {
            return Err(STALE.into());
        }
        let live = current.rebuild(self.device_pin().ok_or(STALE)?)?;
        let mut prior = Interrupted::new(current.binding()).ok_or(STALE)?;
        let recovery = Recovery {
            room: RoomId(current.room[..16].try_into().map_err(|_| INVALID)?),
            instance: current.instance,
            actor: current.local_actor,
            project: current.project,
            digest: current.digest,
            live: Box::new(live),
        };
        prior.studio = Some(Arc::new(OnceLock::from(recovery)));
        self.interrupted = Some(prior);
        Ok(())
    }
}
