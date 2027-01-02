//! Deterministic, in-memory participants for one Studio project snapshot.
//! Slots are zero-based synthetic identities. All permissions are local to
//! this run. There is no clock: delayed deliveries wait for an explicit flush.
//!
//! ```
//! use iarsee_studio::{bundled_project, simulation::{Delivery, Permissions, Simulation}};
//! let mut sim = Simulation::new(&bundled_project())?;
//! sim.connect(0)?;
//! sim.set_permissions(0, Permissions::ALL)?;
//! sim.vote(0, "poll", 1, Delivery::Delayed)?;
//! sim.increment(0, "counter", Delivery::Duplicate)?;
//! assert_eq!(sim.flush()?, 1);
//! assert_eq!(sim.diagnostics().applied, 2);
//! # Ok::<(), String>(())
//! ```

use crate::{Action, Control, Project, Session, View, MAX_ACTIONS};
use std::collections::VecDeque;

pub const MAX_PARTICIPANTS: usize = 8;
pub const MAX_PENDING: usize = 32;
/// Accepted events per run, including events later cancelled.
pub const MAX_EVENTS: usize = MAX_ACTIONS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub vote: bool,
    pub increment: bool,
}

impl Permissions {
    pub const NONE: Self = Self {
        vote: false,
        increment: false,
    };
    pub const ALL: Self = Self {
        vote: true,
        increment: true,
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Participant {
    pub connected: bool,
    pub permissions: Permissions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Immediate,
    Delayed,
    /// Deliver the same event twice, with one shared event ID.
    Duplicate,
    /// Queue two copies atomically.
    DelayedDuplicate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    pub submitted: usize,
    pub applied: usize,
    /// Failed action submissions, excluding participant management errors.
    pub rejected: usize,
    /// Queue depth and cancellation counts include duplicate copies.
    pub pending: usize,
    pub discarded: usize,
    /// Repeat deliveries suppressed at application time.
    pub duplicates: usize,
}

#[derive(Clone)]
struct Event {
    id: usize,
    slot: usize,
    action: Action,
}

pub struct Simulation {
    session: Session,
    participants: [Participant; MAX_PARTICIPANTS],
    pending: VecDeque<Event>,
    delivered: [bool; MAX_EVENTS],
    submitted: usize,
    rejected: usize,
    discarded: usize,
    duplicates: usize,
}

impl Simulation {
    pub fn new(project: &Project) -> Result<Self, String> {
        Ok(Self {
            session: Session::new(project)?,
            participants: [Participant::default(); MAX_PARTICIPANTS],
            pending: VecDeque::new(),
            delivered: [false; MAX_EVENTS],
            submitted: 0,
            rejected: 0,
            discarded: 0,
            duplicates: 0,
        })
    }

    pub fn project(&self) -> &Project {
        &self.session.project
    }

    pub fn view(&self) -> View {
        self.session.view()
    }

    pub fn participants(&self) -> &[Participant] {
        &self.participants
    }

    pub fn diagnostics(&self) -> Diagnostics {
        Diagnostics {
            submitted: self.submitted,
            applied: self.session.actions,
            rejected: self.rejected,
            pending: self.pending.len(),
            discarded: self.discarded,
            duplicates: self.duplicates,
        }
    }

    /// Reset state, connections, grants, queue and diagnostics.
    pub fn restart(&mut self) -> Result<(), String> {
        *self = Self::new(self.project())?;
        Ok(())
    }

    /// Always start a fresh run, even for the same ID and revision.
    /// A validation failure leaves the original snapshot and run intact.
    pub fn replace_project(&mut self, project: &Project) -> Result<(), String> {
        *self = Self::new(project)?;
        Ok(())
    }

    fn participant(&mut self, slot: usize) -> Result<&mut Participant, String> {
        self.participants
            .get_mut(slot)
            .ok_or_else(|| "unknown synthetic participant".into())
    }

    /// Connecting is idempotent. A newly connected slot has no grants.
    pub fn connect(&mut self, slot: usize) -> Result<(), String> {
        self.participant(slot)?.connected = true;
        Ok(())
    }

    pub fn disconnect(&mut self, slot: usize) -> Result<(), String> {
        *self.participant(slot)? = Participant::default();
        self.cancel_pending(slot);
        Ok(())
    }

    /// Any change cancels all outstanding deliveries for this participant,
    /// including actions still permitted under the new grants.
    pub fn set_permissions(&mut self, slot: usize, permissions: Permissions) -> Result<(), String> {
        let participant = self.participant(slot)?;
        if !participant.connected {
            return Err("participant disconnected".into());
        }
        if participant.permissions != permissions {
            participant.permissions = permissions;
            self.cancel_pending(slot);
        }
        Ok(())
    }

    pub fn revoke(&mut self, slot: usize) -> Result<(), String> {
        self.set_permissions(slot, Permissions::NONE)
    }

    // The queue owns every outstanding copy; nothing can reinsert an old
    // event after a revoke/regrant or disconnect/reconnect cycle.
    fn cancel_pending(&mut self, slot: usize) {
        let before = self.pending.len();
        self.pending.retain(|event| event.slot != slot);
        self.discarded += before - self.pending.len();
    }

    pub fn increment(
        &mut self,
        slot: usize,
        control: &str,
        delivery: Delivery,
    ) -> Result<(), String> {
        self.submit(slot, control, None, delivery)
    }

    /// Options start at zero. The last delivered vote for a slot wins.
    pub fn vote(
        &mut self,
        slot: usize,
        control: &str,
        option: usize,
        delivery: Delivery,
    ) -> Result<(), String> {
        self.submit(slot, control, Some(option), delivery)
    }

    fn submit(
        &mut self,
        slot: usize,
        control: &str,
        option: Option<usize>,
        delivery: Delivery,
    ) -> Result<(), String> {
        let delayed = matches!(delivery, Delivery::Delayed | Delivery::DelayedDuplicate);
        let duplicate = matches!(delivery, Delivery::Duplicate | Delivery::DelayedDuplicate);
        let queue_space = if delayed {
            1 + usize::from(duplicate)
        } else {
            0
        };
        let action = self.prepare(slot, control, option, queue_space);
        let action = action.map_err(|reason| {
            self.rejected = self.rejected.saturating_add(1);
            reason.to_owned()
        })?;
        let event = Event {
            id: self.submitted,
            slot,
            action,
        };
        self.submitted += 1;
        if duplicate {
            self.dispatch(event.clone(), delayed)?;
        }
        self.dispatch(event, delayed)
    }

    fn dispatch(&mut self, event: Event, delayed: bool) -> Result<(), String> {
        if delayed {
            self.pending.push_back(event);
            Ok(())
        } else {
            self.deliver(event)
        }
    }

    // Only clone validated project IDs into the queue. The caller cannot
    // supply the participant field of an Action::Vote.
    fn prepare(
        &self,
        slot: usize,
        control: &str,
        option: Option<usize>,
        queue_space: usize,
    ) -> Result<Action, &'static str> {
        let participant = self
            .participants
            .get(slot)
            .ok_or("unknown synthetic participant")?;
        if !participant.connected {
            return Err("participant disconnected");
        }
        if self.submitted == MAX_EVENTS {
            return Err("simulation event limit reached");
        }
        if self.pending.len() + queue_space > MAX_PENDING {
            return Err("simulation queue full");
        }
        let target = self.project().controls.iter().find(|c| c.id() == control);
        match (option, target) {
            (None, _) if !participant.permissions.increment => Err("increment permission denied"),
            (Some(_), _) if !participant.permissions.vote => Err("vote permission denied"),
            (None, Some(Control::Counter { id, .. })) => Ok(Action::Increment {
                control: id.clone(),
            }),
            (Some(option), Some(Control::Poll { id, options, .. })) if option < options.len() => {
                Ok(Action::Vote {
                    control: id.clone(),
                    participant: format!("synthetic-{slot}"),
                    option,
                })
            }
            (None, _) => Err("counter not found"),
            (Some(_), _) => Err("poll or option not found"),
        }
    }

    fn deliver(&mut self, event: Event) -> Result<(), String> {
        if self.delivered[event.id] {
            self.duplicates += 1;
        } else {
            self.session.apply(event.action)?;
            self.delivered[event.id] = true;
        }
        Ok(())
    }

    /// Deliver in queue order and return the number of newly applied actions.
    pub fn flush(&mut self) -> Result<usize, String> {
        let before = self.session.actions;
        while let Some(event) = self.pending.pop_front() {
            self.deliver(event)?;
        }
        Ok(self.session.actions - before)
    }
}

#[cfg(test)]
mod tests {
    use super::Delivery::*;
    use super::*;
    use crate::bundled_project;

    fn pair() -> Simulation {
        let mut sim = Simulation::new(&bundled_project()).unwrap();
        for slot in 0..2 {
            sim.connect(slot).unwrap();
            sim.set_permissions(slot, Permissions::ALL).unwrap();
        }
        sim
    }

    #[test]
    fn independent_votes_and_fifo_delivery_suppress_only_repeated_events() {
        let mut sim = pair();
        sim.vote(0, "poll", 0, Immediate).unwrap();
        sim.vote(1, "poll", 1, Duplicate).unwrap();
        sim.vote(0, "poll", 0, Delayed).unwrap();
        sim.vote(0, "poll", 1, DelayedDuplicate).unwrap();
        sim.increment(1, "counter", DelayedDuplicate).unwrap();
        sim.increment(1, "counter", Duplicate).unwrap();
        assert_eq!(sim.view().controls[2].value, "Art: 1, Science: 1");
        assert_eq!(sim.view().controls[1].value, "1");
        assert_eq!(sim.diagnostics().pending, 5);
        assert_eq!(sim.flush().unwrap(), 3);
        assert_eq!(sim.flush().unwrap(), 0);
        assert_eq!(sim.view().controls[2].value, "Art: 0, Science: 2");
        assert_eq!(sim.view().controls[1].value, "2");
        assert_eq!(sim.diagnostics().duplicates, 4);
        assert_eq!(sim.diagnostics().applied, 6);
    }

    #[test]
    fn bounds_and_permissions_are_checked_before_queueing() {
        let mut sim = Simulation::new(&bundled_project()).unwrap();
        assert!(sim.connect(MAX_PARTICIPANTS).is_err());
        assert!(sim.vote(usize::MAX, "poll", 0, Immediate).is_err());
        assert!(sim.set_permissions(0, Permissions::ALL).is_err());
        assert!(sim.increment(0, "counter", Delayed).is_err());
        sim.connect(0).unwrap();
        assert!(sim.vote(0, "poll", 0, Delayed).is_err());
        sim.set_permissions(
            0,
            Permissions {
                vote: true,
                increment: false,
            },
        )
        .unwrap();
        assert!(sim.increment(0, "counter", Immediate).is_err());
        assert!(sim.vote(0, "poll", usize::MAX, Delayed).is_err());
        assert!(sim.vote(0, "counter", 0, Delayed).is_err());
        sim.set_permissions(
            0,
            Permissions {
                vote: false,
                increment: true,
            },
        )
        .unwrap();
        assert!(sim.vote(0, "poll", 0, Immediate).is_err());
        assert!(sim.increment(0, "hello", Delayed).is_err());
        assert_eq!(
            sim.diagnostics(),
            Diagnostics {
                rejected: 8,
                ..Diagnostics::default()
            }
        );
    }

    #[test]
    fn changing_permissions_invalidates_all_and_only_that_slots_pending_work() {
        let mut sim = pair();
        sim.increment(0, "counter", DelayedDuplicate).unwrap();
        sim.increment(1, "counter", Delayed).unwrap();
        sim.set_permissions(
            0,
            Permissions {
                vote: false,
                increment: true,
            },
        )
        .unwrap();
        sim.set_permissions(1, Permissions::ALL).unwrap();
        sim.set_permissions(0, Permissions::ALL).unwrap();
        sim.vote(0, "poll", 1, DelayedDuplicate).unwrap();
        sim.revoke(0).unwrap();
        assert!(sim.vote(0, "poll", 0, Immediate).is_err());
        sim.set_permissions(0, Permissions::ALL).unwrap();
        assert_eq!(sim.diagnostics().discarded, 4);
        assert_eq!(sim.flush().unwrap(), 1);
        assert_eq!(sim.view().controls[1].value, "1");
        assert_eq!(sim.view().controls[2].value, "Art: 0, Science: 0");
    }

    #[test]
    fn reconnect_keeps_the_voter_identity_but_drops_grants_and_delayed_actions() {
        let mut sim = pair();
        sim.vote(1, "poll", 0, Immediate).unwrap();
        sim.increment(1, "counter", Delayed).unwrap();
        sim.disconnect(1).unwrap();
        assert_eq!(sim.participants()[1], Participant::default());
        sim.connect(1).unwrap();
        assert!(sim.increment(1, "counter", Immediate).is_err());
        sim.set_permissions(1, Permissions::ALL).unwrap();
        sim.vote(1, "poll", 1, Immediate).unwrap();
        assert_eq!(sim.flush().unwrap(), 0);
        assert_eq!(sim.view().controls[2].value, "Art: 0, Science: 1");
    }

    #[test]
    fn replacing_a_snapshot_with_reused_ids_resets_the_entire_run() {
        let mut sim = pair();
        sim.vote(0, "poll", 1, Immediate).unwrap();
        sim.increment(1, "counter", DelayedDuplicate).unwrap();
        let mut next = bundled_project();
        next.controls[1] = Control::Counter {
            id: "counter".into(),
            label: "Seats".into(),
            step: 3,
        };
        sim.replace_project(&next).unwrap();
        assert_eq!(sim.project(), &next);
        assert_eq!(sim.diagnostics(), Diagnostics::default());
        assert!(sim
            .participants()
            .iter()
            .all(|p| *p == Participant::default()));
        assert_eq!(sim.view(), Session::new(&next).unwrap().view());
        sim.connect(1).unwrap();
        sim.set_permissions(1, Permissions::ALL).unwrap();
        assert_eq!(sim.flush().unwrap(), 0);
        sim.increment(1, "counter", Immediate).unwrap();
        assert_eq!(sim.view().controls[1].value, "3");
        next.controls.clear();
        assert!(sim.replace_project(&next).is_err());
        assert_eq!(sim.view().controls[1].value, "3");
    }

    #[test]
    fn queue_admission_is_atomic_and_restart_restores_event_budget() {
        let mut sim = pair();
        for _ in 1..MAX_PENDING {
            sim.increment(0, "counter", Delayed).unwrap();
        }
        assert!(sim.increment(0, "counter", DelayedDuplicate).is_err());
        assert_eq!(sim.diagnostics().pending, MAX_PENDING - 1);
        sim.increment(0, "counter", Delayed).unwrap();
        assert!(sim.increment(1, "counter", Delayed).is_err());
        for _ in MAX_PENDING..MAX_EVENTS {
            sim.increment(1, "counter", Duplicate).unwrap();
        }
        assert!(sim.increment(1, "counter", Immediate).is_err());
        assert_eq!(sim.flush().unwrap(), MAX_PENDING);
        assert_eq!(sim.view().controls[1].value, MAX_EVENTS.to_string());
        sim.restart().unwrap();
        assert_eq!(sim.diagnostics(), Diagnostics::default());
        assert_eq!(sim.view().controls[1].value, "0");
        assert!(sim.increment(1, "counter", Immediate).is_err());
        sim.connect(1).unwrap();
        sim.set_permissions(1, Permissions::ALL).unwrap();
        sim.increment(1, "counter", Delayed).unwrap();
        sim.restart().unwrap();
        assert_eq!(sim.flush().unwrap(), 0);
    }
}
