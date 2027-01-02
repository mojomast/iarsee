//! Local checklist → task widget. The editor rebuilds Selection on every click
//! under the workspace generation guard. Only aggregate counts reach the widget.
use super::{Application, Arc, Item, Launcher, Surface, Target};
use iarsee_sdk::{
    host::{Access, Budget, Host, TaskWidget, Ticket},
    shared::{
        Error, Grant, Replica, VERSION,
        checklist::{Checklist, Item as Task},
    },
    transfer::{Payload, Request},
};
use std::time::Instant;

pub(super) struct Selection<'a> {
    pub target: Target,
    pub session: &'a Arc<()>,
    pub rows: &'a [Item],
    /// Explicitly selected local slots. Zero never means "all".
    pub slots: u32,
}

impl Selection<'_> {
    /// Map only the selected subset of this copy and manifest revision. The
    /// ephemeral checklist log contains one operation per selected item.
    pub(super) fn mapping(&self, producer: Grant, consumer: Grant) -> Result<Request, Error> {
        if self.target.app != Application::Checklist || self.slots == 0 {
            return Err(Error::WrongScope);
        }
        let mut resource = [0; 32];
        resource[..16].copy_from_slice(&<[u8; 16]>::from(self.target.id));
        resource[16..20].copy_from_slice(&self.target.revision.get().to_be_bytes());
        resource[20..24].copy_from_slice(&self.slots.to_be_bytes());
        Ok(Request {
            producer,
            consumer,
            resource,
            revision: self.slots.count_ones().into(),
        })
    }

    pub(super) fn selected(
        &self,
        launcher: &mut Launcher,
        access: &Access,
    ) -> Result<Vec<(Arc<()>, bool)>, Error> {
        let current = access.mapped();
        if current != self.mapping(current.producer, current.consumer)? {
            return Err(Error::WrongScope);
        }
        let Some(Surface::Checklist(list)) = self.target.access(launcher) else {
            return Err(Error::Revoked);
        };
        (0..u32::BITS as usize)
            .filter(|slot| self.slots & (1u32 << slot) != 0)
            .map(|slot| {
                let row = self
                    .rows
                    .iter()
                    .find(|row| row.slot == slot)
                    .ok_or(Error::InvalidRevision)?;
                if list.item(slot) != Some((&*row.label, row.done)) {
                    return Err(Error::InvalidRevision);
                }
                Ok((row.identity.clone(), row.done))
            })
            .collect()
    }

    pub(super) fn review(
        &self,
        launcher: &mut Launcher,
        access: &Access,
        budget: Budget,
        expires: Instant,
    ) -> Result<TaskReview, Error> {
        let selected = self.selected(launcher, access)?;
        let mut binding = Request {
            revision: 0,
            ..access.mapped()
        };
        let mut host = Host::new(
            Replica::<Checklist>::open(VERSION, binding.producer, 0)?,
            binding,
            budget,
        )?;
        for (slot, (_, done)) in selected.iter().enumerate() {
            binding.revision = host.commit(
                binding,
                Task {
                    slot: slot as u8,
                    label: "Selected".into(),
                    done: *done,
                },
            )?;
        }
        let (ticket, request, preview) = host.review(access)?;
        if Instant::now() >= expires {
            return Err(Error::Unauthorized);
        }
        let Payload::TaskCounts { open, done } = preview else {
            return Err(Error::InvalidOperation);
        };
        Ok(TaskReview {
            session: self.session.clone(),
            selected,
            request: *request,
            expires,
            preview: TaskWidget {
                open: *open,
                done: *done,
            },
            host,
            ticket,
        })
    }
}

/// Drop on cancel, editor change or revocation. No local labels are retained.
pub(super) struct TaskReview {
    session: Arc<()>,
    selected: Vec<(Arc<()>, bool)>,
    request: Request,
    expires: Instant,
    preview: TaskWidget,
    host: Host<Checklist>,
    ticket: Ticket,
}

impl TaskReview {
    pub(super) fn preview(&self) -> (Request, TaskWidget) {
        (self.request, self.preview)
    }

    pub(super) fn confirm(
        mut self,
        selection: Selection<'_>,
        launcher: &mut Launcher,
        access: &Access,
    ) -> Result<TaskWidget, Error> {
        if !Arc::ptr_eq(&self.session, selection.session) || self.request != access.mapped() {
            return Err(Error::StaleGrant);
        }
        let current = selection.selected(launcher, access)?;
        if current.len() != self.selected.len()
            || current
                .iter()
                .zip(&self.selected)
                .any(|((id, done), (previous, old))| !Arc::ptr_eq(id, previous) || done != old)
        {
            return Err(Error::InvalidRevision);
        }
        if Instant::now() >= self.expires {
            return Err(Error::Unauthorized);
        }
        self.host.confirm(self.ticket, access)?;
        self.host.widget(access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iarsee_sdk::{
        host::Consent,
        shared::{Participant, Permission, Scope, SharedApp},
        transfer::{Direction, TASK_WIDGET},
    };
    use iarsee_workspaces::{AppReview, BundledTemplate};

    #[test]
    fn selected_rows_only_and_same_copy_session_required() -> Result<(), Error> {
        let mut launcher = Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap();
        launcher
            .review(Application::Checklist, AppReview::Enabled)
            .unwrap();
        let target = Target::enabled(&launcher, Application::Checklist).unwrap();
        let Some(Surface::Checklist(list)) = target.access(&mut launcher) else {
            panic!()
        };
        list.set_item(0, "Excluded", false).unwrap();
        list.set_item(31, "Selected", true).unwrap();
        let rows = Item::read_all(list, &[]);
        let session = Arc::new(());
        let selected = || Selection {
            target,
            session: &session,
            rows: &rows,
            slots: 1 << 31,
        };
        let grant = |package, id| Grant {
            participant: Participant {
                scope: Scope {
                    room: [1; 32],
                    package,
                    instance: [id; 32],
                },
                pseudonym: [id + 10; 32],
            },
            permission: Permission::Write,
            generation: 1,
        };
        let request = selected().mapping(grant(Checklist::PACKAGE, 2), grant(TASK_WIDGET, 3))?;
        let export = Consent::issue(Direction::Export, request);
        let import = Consent::issue(Direction::Import, request);
        let access = Access::lookup(request, Some(&export), Some(&import));
        let budget = Budget::new(1, 2);
        let expires = Instant::now() + std::time::Duration::from_secs(60);
        let review =
            |launcher: &mut Launcher| selected().review(launcher, &access, budget.clone(), expires);
        // Bypass the UI timer to exercise the final deadline check. The one
        // delivery in this budget must still be available for the fresh ticket.
        let mut late = review(&mut launcher)?;
        late.expires = Instant::now();
        assert_eq!(
            late.confirm(selected(), &mut launcher, &access),
            Err(Error::Unauthorized)
        );
        let stale = review(&mut launcher)?;
        let other = Arc::new(());
        assert_eq!(
            stale.confirm(
                Selection {
                    session: &other,
                    ..selected()
                },
                &mut launcher,
                &access
            ),
            Err(Error::StaleGrant)
        );
        let stale = review(&mut launcher)?;
        let Some(Surface::Checklist(list)) = target.access(&mut launcher) else {
            panic!()
        };
        let replaced = Item::read_all(list, &[]);
        assert_eq!(
            stale.confirm(
                Selection {
                    rows: &replaced,
                    ..selected()
                },
                &mut launcher,
                &access
            ),
            Err(Error::InvalidRevision)
        );
        let revoked = review(&mut launcher)?;
        let ready = review(&mut launcher)?;
        let expected = TaskWidget { open: 0, done: 1 };
        assert_eq!(ready.preview(), (request, expected));
        assert_eq!(ready.confirm(selected(), &mut launcher, &access)?, expected);
        launcher
            .review(Application::Checklist, AppReview::Declined)
            .unwrap();
        assert_eq!(
            revoked.confirm(selected(), &mut launcher, &access),
            Err(Error::Revoked)
        );
        Ok(())
    }
}
