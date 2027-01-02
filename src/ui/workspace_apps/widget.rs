//! Editor-only projection. No launcher, template, settings or storage fields.
use super::host::{Selection, TaskReview};
use super::*;
use iarsee_sdk::{
    host::{Access, Budget, Consent, TaskWidget},
    shared::{
        Error, Grant, Participant, Permission, Scope, SharedApp,
        checklist::Checklist as SharedChecklist,
    },
    transfer::{Direction, Request, TASK_WIDGET},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::time::{Duration, Instant};

const UPDATES: usize = 32;
const PERMISSION_MINUTES: u64 = 5;

struct PermissionRecord {
    consent: Consent,
    expires: Instant,
}

impl PermissionRecord {
    fn live(&self, now: Instant) -> Option<&Consent> {
        (now < self.expires).then_some(&self.consent)
    }
}

pub(super) enum Action {
    Select(usize, Arc<()>),
    Allow(Direction, bool),
    Review,
    Confirm,
    Cancel,
    Clear,
}

pub(super) struct Widget {
    // One budget for all copies and editor incarnations in this window.
    budget: Budget,
    pub(super) epoch: Arc<()>,
    generation: Option<Arc<()>>,
    timer_running: bool,
    projection: Option<Projection>,
    warning: Option<&'static str>,
}

impl Default for Widget {
    fn default() -> Self {
        Self {
            budget: Budget::new(UPDATES, UPDATES * 2),
            epoch: Arc::new(()),
            generation: None,
            timer_running: false,
            projection: None,
            warning: None,
        }
    }
}

struct Projection {
    session: Arc<()>,
    slots: u32,
    rows: Vec<(Arc<()>, bool)>,
    request: Request,
    export: Option<PermissionRecord>,
    import: Option<PermissionRecord>,
    pending: Option<Box<TaskReview>>,
    totals: Option<TaskWidget>,
}

impl Projection {
    fn new(selection: &Selection<'_>, launcher: &mut Launcher) -> Result<Self, Error> {
        // Both participants are local to this copy. Fresh opaque instances
        // and pseudonyms on every selection change, even for an identical set.
        let rng = SystemRandom::new();
        let mut room = [0; 32];
        room[..16].copy_from_slice(&<[u8; 16]>::from(selection.target.id));
        let grant = |package: &'static str| -> Result<Grant, Error> {
            let mut instance = [0; 32];
            let mut pseudonym = [0; 32];
            rng.fill(&mut instance).map_err(|_| Error::Unauthorized)?;
            rng.fill(&mut pseudonym).map_err(|_| Error::Unauthorized)?;
            Ok(Grant {
                participant: Participant {
                    scope: Scope {
                        room,
                        package,
                        instance,
                    },
                    pseudonym,
                },
                generation: 1,
                permission: Permission::Write,
            })
        };
        let request = selection.mapping(grant(SharedChecklist::PACKAGE)?, grant(TASK_WIDGET)?)?;
        let rows = selection.selected(launcher, &Access::lookup(request, None, None))?;
        Ok(Self {
            session: selection.session.clone(),
            slots: selection.slots,
            rows,
            request,
            export: None,
            import: None,
            pending: None,
            totals: None,
        })
    }

    fn access(&self, selection: &Selection<'_>, launcher: &mut Launcher) -> Result<Access, Error> {
        if !Arc::ptr_eq(&self.session, selection.session) || self.slots != selection.slots {
            return Err(Error::StaleGrant);
        }
        let current = selection.mapping(self.request.producer, self.request.consumer)?;
        if current != self.request {
            return Err(Error::WrongScope);
        }
        let now = Instant::now();
        let access = Access::lookup(
            current,
            self.export.as_ref().and_then(|p| p.live(now)),
            self.import.as_ref().and_then(|p| p.live(now)),
        );
        let rows = selection.selected(launcher, &access)?;
        if rows.len() != self.rows.len()
            || rows
                .iter()
                .zip(&self.rows)
                .any(|((id, done), (old, previous))| !Arc::ptr_eq(id, old) || done != previous)
        {
            return Err(Error::InvalidRevision);
        }
        Ok(access)
    }

    fn permission(&mut self, side: Direction, enabled: bool) {
        self.pending = None;
        self.totals = None;
        let record = match side {
            Direction::Export => &mut self.export,
            Direction::Import => &mut self.import,
        };
        if let Some(mut old) = record.take() {
            old.consent.withdraw();
        }
        if enabled {
            *record = Some(PermissionRecord {
                consent: Consent::issue(side, self.request),
                expires: Instant::now() + Duration::from_secs(60 * PERMISSION_MINUTES),
            });
        }
    }

    fn deadline(&self) -> Option<Instant> {
        [self.export.as_ref(), self.import.as_ref()]
            .into_iter()
            .flatten()
            .map(|permission| permission.expires)
            .min()
    }
}

impl Widget {
    fn next_expiry(&self) -> Option<Instant> {
        self.projection.as_ref()?.deadline()
    }

    // Never infer authority from a timer firing on time. Each interaction
    // checks both deadlines, including when the host window was suspended.
    fn expire(&mut self, now: Instant) -> bool {
        let Some(p) = &mut self.projection else {
            return false;
        };
        let export = p
            .export
            .as_ref()
            .is_some_and(|record| record.expires <= now);
        let import = p
            .import
            .as_ref()
            .is_some_and(|record| record.expires <= now);
        self.warning = Some(match (export, import) {
            (true, true) => "Export and import expired. Allow both again to review.",
            (true, false) => "Checklist export expired. Allow export again to review.",
            (false, true) => "Widget import expired. Allow import again to review.",
            (false, false) => return false,
        });
        if export {
            p.permission(Direction::Export, false);
        }
        if import {
            p.permission(Direction::Import, false);
        }
        self.epoch = Arc::new(());
        true
    }

    pub(super) fn clear(&mut self) {
        self.epoch = Arc::new(());
        self.projection = None;
        self.generation = None;
        self.warning = None;
    }

    pub(super) fn new_editor_session(&mut self) -> Arc<()> {
        self.clear();
        Arc::new(())
    }

    pub(super) fn source_changed(&mut self, list: &Checklist, rows: &mut Vec<Item>) {
        // Even an identical-looking replacement must be selected again.
        self.clear();
        *rows = Item::read_all(list, rows);
    }

    fn current(&self, generation: &Arc<()>) -> bool {
        self.generation
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, generation))
    }

    pub(super) fn slots(&self, generation: &Arc<()>) -> u32 {
        self.projection
            .as_ref()
            .filter(|_| self.current(generation))
            .map_or(0, |p| p.slots)
    }

    pub(super) fn update(
        &mut self,
        action: &Action,
        epoch: &Arc<()>,
        generation: &Arc<()>,
        launcher: &mut Launcher,
        mut selection: Selection<'_>,
    ) {
        // Every rendered button is single-use. Old confirmations cannot act
        // on a new preview, even after consent withdrawal and renewal.
        if !Arc::ptr_eq(epoch, &self.epoch) {
            return;
        }
        self.epoch = Arc::new(());
        if !self.current(generation) {
            self.clear();
            self.generation = Some(generation.clone());
        }
        if self.expire(Instant::now()) && matches!(action, Action::Confirm | Action::Review) {
            return;
        }
        selection.slots = self.slots(generation);
        self.warning = None;
        if let Err(error) = self.apply(action, launcher, selection) {
            self.projection = None;
            self.warning = Some(match error {
                Error::Capacity => {
                    "Task widget limit reached for this window (32 updates, 64 bytes)."
                }
                Error::InvalidRevision => {
                    "The checklist changed. Select items again to review the new counts."
                }
                _ => "Task sharing stopped. Select items again and check both permissions.",
            });
        }
    }

    fn apply(
        &mut self,
        action: &Action,
        launcher: &mut Launcher,
        mut selection: Selection<'_>,
    ) -> Result<(), Error> {
        if matches!(action, Action::Clear) {
            self.clear();
            return Ok(());
        }
        if let Action::Select(slot, id) = action {
            if *slot >= u32::BITS as usize
                || !selection
                    .rows
                    .iter()
                    .any(|row| row.slot == *slot && Arc::ptr_eq(&row.identity, id))
            {
                return Err(Error::InvalidRevision);
            }
            if let Some(previous) = &self.projection {
                previous.access(&selection, launcher)?;
            }
            selection.slots ^= 1u32 << *slot;
            self.projection = if selection.slots == 0 {
                None
            } else {
                Some(Projection::new(&selection, launcher)?)
            };
            return Ok(());
        }
        let projection = self.projection.as_mut().ok_or(Error::Unauthorized)?;
        let access = projection.access(&selection, launcher)?;
        match action {
            Action::Allow(side, enabled) => projection.permission(*side, *enabled),
            Action::Review if projection.pending.is_none() => {
                projection.pending = Some(Box::new(selection.review(
                    launcher,
                    &access,
                    self.budget.clone(),
                    projection.deadline().ok_or(Error::Unauthorized)?,
                )?));
            }
            Action::Confirm => {
                let review = projection.pending.take().ok_or(Error::Unauthorized)?;
                projection.totals = Some(review.confirm(selection, launcher, &access)?);
            }
            Action::Cancel => projection.pending = None,
            _ => return Err(Error::InvalidOperation),
        }
        Ok(())
    }
}

impl Iarsee {
    // A single wake-up loop per window. It uses the current records on each
    // wake, so an old deadline cannot revoke a subsequently renewed permission.
    pub(super) fn arm_widget_expiry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let widget = &mut self.workspace_apps.widget;
        if widget.timer_running {
            return;
        }
        let Some(mut deadline) = widget.next_expiry() else {
            return;
        };
        widget.timer_running = true;
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let mut next = None;
                Self::update_host(&weak, cx, |this, _, cx| {
                    let widget = &mut this.workspace_apps.widget;
                    if widget.expire(Instant::now()) {
                        cx.notify();
                    }
                    next = widget.next_expiry();
                    widget.timer_running = next.is_some();
                });
                let Some(at) = next else { break };
                deadline = at;
            }
        })
        .detach();
    }

    pub(super) fn task_widget_panel(&self, target: Target, cx: &Context<Self>) -> Div {
        let widget = &self.workspace_apps.widget;
        let current = widget.current(&self.workspace_manager.generation());
        let t = &self.ws.theme;
        let mut panel = col()
            .flex_none()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(rgb(t.border))
            .child(tag("TASK WIDGET · LOCAL", t.accent));
        if current && let Some(message) = widget.warning {
            panel = panel.child(self.panel_note(message));
        }
        let Some(p) = widget.projection.as_ref().filter(|_| current) else {
            return panel.child(self.panel_note(
                "Select items to share open and done counts here. Names stay in the checklist.",
            ));
        };
        let slots = (0..u32::BITS)
            .filter(|&i| p.slots & (1u32 << i) != 0)
            .map(|i| format!("#{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let button = |id: &'static str, label: &'static str, action| {
            self.workspace_app_button(target, id, label, Control::Widget(action), cx)
        };
        let now = Instant::now();
        let export = p
            .export
            .as_ref()
            .and_then(|record| record.live(now))
            .is_some();
        let import = p
            .import
            .as_ref()
            .and_then(|record| record.live(now))
            .is_some();
        let permissions = row()
            .flex_wrap()
            .gap_1()
            .child(button(
                "task-export",
                if export {
                    "Revoke export"
                } else {
                    "Allow export"
                },
                Action::Allow(Direction::Export, !export),
            ))
            .child(button(
                "task-import",
                if import {
                    "Revoke import"
                } else {
                    "Allow import"
                },
                Action::Allow(Direction::Import, !import),
            ))
            .child(button("task-clear", "Clear selection", Action::Clear));
        panel = panel
            .child(self.panel_note(format!(
                "Checklist → Task widget · workspace revision {} · selected slots: {slots}",
                target.revision.get()
            )))
            .child(self.panel_note(
                "Only counts leave the checklist. Editing the list, changing the selection or closing the editor clears permissions and totals.",
            ))
            .child(self.panel_note(format!(
                "Each permission lasts {PERMISSION_MINUTES} minutes. Expiry or revocation clears the preview and totals."
            )))
            .child(permissions);
        if !export || !import {
            return panel.child(
                self.panel_note("Allow Checklist export and Task widget import to review."),
            );
        }
        if let Some(totals) = p.totals {
            panel = panel.child(tag(
                format!("Widget · {} open · {} done", totals.open, totals.done),
                t.text,
            ));
        }
        if let Some(review) = &p.pending {
            let (_, preview) = review.preview();
            panel
                .child(self.panel_note(format!(
                    "Send once: {} open, {} done · {} selected · 2 bytes. No automatic updates. Limit: {UPDATES} sends per window.",
                    preview.open, preview.done, p.slots.count_ones()
                )))
                .child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            button("task-confirm", "Send counts once", Action::Confirm)
                                .border_color(rgb(t.accent)),
                        )
                        .child(button("task-cancel", "Cancel", Action::Cancel)),
                )
        } else {
            panel.child(row().child(button("task-review", "Review counts", Action::Review)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Arc, Budget, Direction, Item, Launcher, Selection, Surface, Target, TaskWidget,
        Widget,
    };
    use iarsee_workspaces::{AppReview, Application, BundledTemplate};

    struct Editor {
        launcher: Launcher,
        session: Arc<()>,
        generation: Arc<()>,
        target: Target,
        rows: Vec<Item>,
        widget: Widget,
    }

    impl Editor {
        fn open() -> Self {
            let mut launcher = Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap();
            launcher
                .review(Application::Checklist, AppReview::Enabled)
                .unwrap();
            let target = Target::enabled(&launcher, Application::Checklist).unwrap();
            let Some(Surface::Checklist(list)) = target.access(&mut launcher) else {
                panic!()
            };
            list.set_item(0, "Excluded", false).unwrap();
            list.set_item(31, "Included", true).unwrap();
            let rows = Item::read_all(list, &[]);
            Self {
                launcher,
                session: Arc::new(()),
                generation: Arc::new(()),
                target,
                rows,
                widget: Widget::default(),
            }
        }

        fn click(&mut self, action: Action) {
            let epoch = self.widget.epoch.clone();
            self.dispatch(action, &epoch);
        }

        fn dispatch(&mut self, action: Action, epoch: &Arc<()>) {
            self.widget.update(
                &action,
                epoch,
                &self.generation,
                &mut self.launcher,
                Selection {
                    target: self.target,
                    session: &self.session,
                    rows: &self.rows,
                    slots: 0,
                },
            );
        }

        fn prepare(&mut self) {
            self.click(Action::Select(31, self.rows[1].identity.clone()));
            self.click(Action::Allow(Direction::Export, true));
            self.click(Action::Allow(Direction::Import, true));
            self.click(Action::Review);
        }

        fn reopen(&mut self) {
            self.session = self.widget.new_editor_session();
            let Some(Surface::Checklist(list)) = self.target.access(&mut self.launcher) else {
                panic!()
            };
            self.rows = Item::read_all(list, &[]);
        }

        fn preview(&self) -> TaskWidget {
            self.widget
                .projection
                .as_ref()
                .unwrap()
                .pending
                .as_ref()
                .unwrap()
                .preview()
                .1
        }
    }

    #[test]
    fn edited_checklist_revoke_reopen_and_duplicate_confirmation() {
        let mut editor = Editor::open();
        editor.widget.budget = Budget::new(2, 4);
        editor.prepare();
        assert_eq!(editor.preview(), TaskWidget { open: 0, done: 1 });
        let before_edit = editor.widget.epoch.clone();
        let Some(Surface::Checklist(list)) = editor.target.access(&mut editor.launcher) else {
            panic!()
        };
        assert!(editor.rows[1].change(list, &editor.rows, false));
        assert_eq!(list.item(31), Some(("Included", false)));
        editor.widget.source_changed(list, &mut editor.rows);
        assert!(editor.widget.projection.is_none());

        editor.prepare();
        let expected = TaskWidget { open: 1, done: 0 };
        assert_eq!(editor.preview(), expected);
        editor.dispatch(Action::Confirm, &before_edit);
        for side in [Direction::Import, Direction::Export] {
            let stale = editor.widget.epoch.clone();
            editor.click(Action::Allow(side, false));
            let p = editor.widget.projection.as_ref().unwrap();
            assert!(p.pending.is_none() && p.totals.is_none());
            assert_eq!(p.export.is_some(), side == Direction::Import);
            assert_eq!(p.import.is_some(), side == Direction::Export);
            editor.click(Action::Allow(side, true));
            editor.click(Action::Review);
            editor.dispatch(Action::Confirm, &stale);
            assert_eq!(editor.preview(), expected);
        }
        let send = editor.widget.epoch.clone();
        editor.dispatch(Action::Confirm, &send);
        editor.dispatch(Action::Confirm, &send);
        assert_eq!(
            editor.widget.projection.as_ref().unwrap().totals,
            Some(expected)
        );
        editor.click(Action::Review);
        let before_close = editor.widget.epoch.clone();
        editor.reopen();
        assert!(editor.widget.projection.is_none());
        editor.prepare();
        editor.dispatch(Action::Confirm, &before_close);
        assert_eq!(editor.preview(), expected);
        assert!(editor.widget.projection.as_ref().unwrap().totals.is_none());
        editor.click(Action::Confirm);
        assert_eq!(
            editor.widget.projection.as_ref().unwrap().totals,
            Some(expected)
        );
        editor.click(Action::Review);
        assert!(editor.widget.warning.unwrap().contains("limit"));
    }

    #[test]
    fn launcher_edit_before_editor_refresh_invalidates_review_even_if_counts_match() {
        let mut editor = Editor::open();
        editor.prepare();
        let Some(Surface::Checklist(list)) = editor.target.access(&mut editor.launcher) else {
            panic!()
        };
        list.set_item(31, "Replacement", true).unwrap();
        // Confirmation sees the old row cache but must read the live launcher.
        editor.click(Action::Confirm);
        assert!(editor.widget.projection.is_none());
        assert!(editor.widget.warning.unwrap().contains("changed"));
        editor.reopen();
        editor.prepare();
        assert_eq!(editor.preview(), TaskWidget { open: 0, done: 1 });
        editor
            .launcher
            .review(Application::Checklist, AppReview::Declined)
            .unwrap();
        editor.click(Action::Confirm);
        assert!(editor.widget.projection.is_none());
    }

    #[test]
    fn independent_expiry_blocks_late_confirmation_and_clears_delivered_totals() {
        for side in [Direction::Export, Direction::Import] {
            let mut editor = Editor::open();
            editor.widget.budget = Budget::new(1, 2);
            editor.prepare();
            let stale = editor.widget.epoch.clone();
            let p = editor.widget.projection.as_mut().unwrap();
            let expired = match side {
                Direction::Export => p.export.as_mut().unwrap(),
                Direction::Import => p.import.as_mut().unwrap(),
            };
            // Boundary already reached, with no timer callback yet.
            let deadline = std::time::Instant::now();
            expired.expires = deadline;
            editor.click(Action::Confirm);
            let p = editor.widget.projection.as_ref().unwrap();
            assert!(p.pending.is_none() && p.totals.is_none());
            assert_eq!(p.export.is_some(), side == Direction::Import);
            assert_eq!(p.import.is_some(), side == Direction::Export);
            editor.click(Action::Allow(side, true));
            assert!(!editor.widget.expire(deadline));
            editor.click(Action::Review);
            editor.dispatch(Action::Confirm, &stale);
            let expected = editor.preview();
            editor.click(Action::Confirm);
            assert_eq!(
                editor.widget.projection.as_ref().unwrap().totals,
                Some(expected)
            );
            let at = editor.widget.next_expiry().unwrap();
            assert!(editor.widget.expire(at));
            assert!(editor.widget.projection.as_ref().unwrap().totals.is_none());
        }
    }

    #[test]
    fn both_decisions_and_exact_confirmation_are_required() {
        for side in [Direction::Export, Direction::Import] {
            let mut editor = Editor::open();
            assert_eq!(editor.widget.slots(&editor.generation), 0);
            editor.click(Action::Select(31, editor.rows[1].identity.clone()));
            editor.click(Action::Allow(side, true));
            editor.click(Action::Review);
            assert!(editor.widget.projection.is_none());
            editor.prepare();
            let expected = TaskWidget { open: 0, done: 1 };
            let p = editor.widget.projection.as_ref().unwrap();
            assert_eq!(p.pending.as_ref().unwrap().preview().1, expected);
            assert!(p.totals.is_none());
            editor.click(Action::Cancel);
            assert!(editor.widget.projection.as_ref().unwrap().pending.is_none());
            editor.click(Action::Review);
            let stale = editor.widget.epoch.clone();
            editor.click(Action::Allow(side, false));
            editor.click(Action::Allow(side, true));
            editor.click(Action::Review);
            editor.dispatch(Action::Confirm, &stale);
            assert!(editor.widget.projection.as_ref().unwrap().totals.is_none());
            editor.click(Action::Confirm);
            assert_eq!(
                editor.widget.projection.as_ref().unwrap().totals,
                Some(expected)
            );
            editor.click(Action::Allow(side, false));
            let p = editor.widget.projection.as_ref().unwrap();
            assert!(p.totals.is_none());
            assert_eq!(p.export.is_some(), side == Direction::Import);
            assert_eq!(p.import.is_some(), side == Direction::Export);
        }
    }

    #[test]
    fn selection_and_session_changes_cannot_restore_consent_or_totals() {
        let mut editor = Editor::open();
        editor.prepare();
        editor.click(Action::Select(0, editor.rows[0].identity.clone()));
        let p = editor.widget.projection.as_ref().unwrap();
        assert_eq!(p.slots, (1 << 31) | 1);
        assert!(p.export.is_none() && p.import.is_none() && p.pending.is_none());
        editor.click(Action::Clear);
        editor.prepare();
        editor.session = Arc::new(());
        editor.click(Action::Confirm);
        assert!(editor.widget.projection.is_none());
        editor.prepare();
        editor.generation = Arc::new(());
        assert_eq!(editor.widget.slots(&editor.generation), 0);
        editor.click(Action::Confirm);
        assert!(editor.widget.projection.is_none());
    }

    #[test]
    fn editor_reopen_does_not_refill_the_window_budget() {
        let mut editor = Editor::open();
        editor.widget.budget = Budget::new(1, 2);
        editor.prepare();
        editor.click(Action::Confirm);
        assert!(editor.widget.projection.as_ref().unwrap().totals.is_some());
        editor.reopen();
        editor.prepare();
        assert!(editor.widget.projection.is_none());
        assert!(editor.widget.warning.unwrap().contains("limit"));
    }
}
