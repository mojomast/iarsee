//! Explicit, local presentation preferences. No room, app or network operations.
use super::*;
use iarsee_workspaces::{PersonalLayout, WindowRect};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Op {
    Open,
    Use,
    Reset,
    Select(BundledTemplate),
    Save,
    Clear,
    ConfirmSave,
    ConfirmClear,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Review,
    Saving,
    Clearing,
}

pub(super) struct Review {
    owner: [u8; 32],
    revision: u64,
    saved: Option<PersonalLayout>,
    candidate: PersonalLayout,
    step: Step,
}

impl Review {
    fn proposed(saved: Option<PersonalLayout>, current: PersonalLayout) -> PersonalLayout {
        let Some(saved) = saved else { return current };
        PersonalLayout {
            preset: saved.preset,
            board: current.board.or(saved.board),
            checklist: current.checklist.or(saved.checklist),
        }
    }

    pub(super) fn back(&self) -> Op {
        match self.step {
            Step::Review => Op::Open,
            Step::Saving => Op::Save,
            Step::Clearing => Op::Clear,
        }
    }

    pub(super) fn cancel_label(&self) -> &'static str {
        match self.step {
            Step::Review => "Back to rooms",
            Step::Saving => "Cancel save",
            Step::Clearing => "Cancel clear",
        }
    }

    pub(super) fn actions(&self) -> Vec<Action> {
        use super::Action::{Cancel, Layout};
        match self.step {
            Step::Saving => vec![Cancel, Layout(Op::ConfirmSave)],
            Step::Clearing => vec![Cancel, Layout(Op::ConfirmClear)],
            Step::Review => {
                let mut actions = Vec::new();
                if self.saved.is_some() {
                    actions.push(Layout(Op::Use));
                }
                actions.extend(PRESETS.map(|p| Layout(Op::Select(p))));
                actions.push(Layout(Op::Save));
                if self.saved.is_some() {
                    actions.push(Layout(Op::Clear));
                }
                actions.push(Layout(Op::Reset));
                actions.push(Cancel);
                actions
            }
        }
    }

    // Never substitute current window geometry after the user has reviewed it.
    fn write(&self, op: Op, pin: [u8; 32]) -> Option<(u64, Option<PersonalLayout>)> {
        if pin != self.owner {
            return None;
        }
        match (self.step, op) {
            (Step::Saving, Op::ConfirmSave) => Some((self.revision, Some(self.candidate))),
            (Step::Clearing, Op::ConfirmClear) if self.saved.is_some() => {
                Some((self.revision, None))
            }
            _ => None,
        }
    }
}

impl Rooms {
    pub(super) fn starting_view(&self) -> BundledTemplate {
        self.preferred_view
            .filter(|(pin, _)| {
                self.service.device_pin() == Some(*pin) && self.identity.saved(&self.service)
            })
            .map_or(BundledTemplate::Classic, |(_, preset)| preset)
    }

    pub(super) fn poll_layout(&mut self, visible: bool) -> bool {
        let result = self.identity.take_layout();
        if self.layout_review.is_none() && self.preferred_view.is_none() && result.is_none() {
            return false;
        }
        let owner = self
            .service
            .device_pin()
            .filter(|_| self.identity.saved(&self.service));
        if self
            .preferred_view
            .is_some_and(|(pin, _)| Some(pin) != owner)
        {
            self.preferred_view = None;
            self.apps.placements = companion::Placements::default();
        }
        if !visible
            || !matches!(self.stage, Stage::Home)
            || self.groups.visible()
            || self.mailbox.visible()
            || self.outbox.is_some()
            || self.identity.recovery.is_some()
            || self
                .layout_review
                .as_ref()
                .is_some_and(|r| Some(r.owner) != owner)
        {
            return self.layout_review.take().is_some();
        }
        let (Some(owner), Some((revision, saved))) = (owner, result) else {
            return false;
        };
        let preset = self.starting_view();
        let current = self.apps.placements.snapshot(preset).unwrap_or_else(|_| {
            self.status = Some("Current window positions are outside the supported range. Review saved or default positions instead.".into());
            PersonalLayout { preset, ..Default::default() }
        });
        self.layout_review = Some(Review {
            owner,
            revision,
            saved,
            candidate: Review::proposed(saved, current),
            step: Step::Review,
        });
        true
    }

    pub(super) fn layout_action(&mut self, action: Action) -> Result<(), String> {
        if action == Action::Cancel {
            if let Some(review) = &mut self.layout_review
                && review.step != Step::Review
            {
                review.step = Step::Review;
            } else {
                self.layout_review = None;
            }
            return Ok(());
        }
        let Action::Layout(op) = action else {
            return Ok(());
        };
        if !matches!(self.stage, Stage::Home)
            || self.outbox.is_some()
            || self.identity.recovery.is_some()
            || !self.identity.saved(&self.service)
            || self.identity.busy().is_some()
            || self.identity.background_notice().is_some()
            || !self.focus_order().contains(&keys::Target::Button(action))
        {
            return Ok(());
        }
        if op == Op::Open {
            return self.identity.load_layout(&self.service);
        }
        if op == Op::Reset {
            self.apps.placements = companion::Placements::default();
            self.preferred_view = None;
            self.layout_review = None;
            self.status = Some("Classic and default window positions restored for this launch. Saved settings are unchanged.".into());
            return Ok(());
        }
        let pin = self.service.device_pin().ok_or("No current device.")?;
        let Some(review) = &mut self.layout_review else {
            return Ok(());
        };
        if review.owner != pin {
            self.layout_review = None;
            return Err("Device changed. Review the layout again.".into());
        }
        match op {
            Op::Select(preset) => review.candidate.preset = preset,
            Op::Use => {
                let saved = review.saved.ok_or("No saved layout.")?;
                self.apps.placements.apply(saved)?;
                self.preferred_view = Some((pin, saved.preset));
                self.layout_review = None;
                self.status = Some(format!(
                    "{} selected for new rooms this launch. Open read-only windows manually after sharing.",
                    saved.preset.name()
                ));
            }
            Op::Save => review.step = Step::Saving,
            Op::Clear => review.step = Step::Clearing,
            Op::ConfirmSave | Op::ConfirmClear => {
                let (revision, value) = review.write(op, pin).ok_or("Review the layout again.")?;
                self.identity.save_layout(&self.service, revision, value)?;
                self.layout_review = None;
            }
            Op::Open | Op::Reset => unreachable!(),
        }
        Ok(())
    }
}

fn describe(layout: PersonalLayout) -> String {
    let bounds = |rect: Option<WindowRect>| {
        rect.map_or_else(
            || "default".to_owned(),
            |r| format!("{} × {} at ({}, {})", r.width, r.height, r.x, r.y),
        )
    };
    format!(
        "{} · Pixel Board: {} · Checklist: {}",
        layout.preset.name(),
        bounds(layout.board),
        bounds(layout.checklist)
    )
}

impl Iarsee {
    pub(in crate::ui::rooms) fn personal_layout_panel(
        &self,
        panel: Div,
        review: &Review,
        cx: &Context<Self>,
    ) -> Div {
        let t = &self.ws.theme;
        let button = |label, op, primary| self.room_button(label, Action::Layout(op), primary, cx);
        let panel = panel.child(tag("PERSONAL LAYOUT · THIS DEVICE", t.accent))
            .child(self.panel_note("Only the starting view and two window positions and sizes are saved. Chat, app contents and permissions stay separate."))
            .when_some(review.saved, |p, saved| p.child(tag("SAVED", t.secondary)).child(self.panel_note(describe(saved))));
        match review.step {
            Step::Review => panel
                .when(review.saved.is_some(), |p| p.child(button("Use saved layout this launch", Op::Use, true)))
                .child(tag("STARTING VIEW FOR NEW ROOMS", t.secondary))
                .child(self.panel_note("Use the last normal positions, keeping saved positions for unopened windows. Reconnect starts in Classic."))
                .child(row().flex_wrap().gap_1().children(PRESETS.map(|p| button(p.name(), Op::Select(p), review.candidate.preset == p))))
                .child(self.panel_note(describe(review.candidate)))
                .child(row().flex_wrap().gap_2()
                    .child(button("Review save…", Op::Save, false))
                    .when(review.saved.is_some(), |p| p.child(button("Clear saved layout…", Op::Clear, false)))
                    .child(button("Reset this launch only", Op::Reset, false))),
            Step::Saving => panel
                .child(tag("NEW ENCRYPTED COPY", t.secondary))
                .child(self.panel_note(describe(review.candidate)))
                .child(self.panel_note("Save these settings in this profile? This replaces any saved layout. Use the saved layout separately to apply it."))
                .child(button("Confirm save", Op::ConfirmSave, true)),
            Step::Clearing => panel
                .child(self.panel_note("Clear the saved layout? This keeps the encrypted store and key, any backups and your current launch settings.").text_color(rgb(t.warning)))
                .child(button("Confirm clear", Op::ConfirmClear, false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, BundledTemplate, Op, PRESETS, PersonalLayout, Review, Step, WindowRect};

    #[test]
    fn editing_after_restart_keeps_unopened_window_positions() {
        let rect = WindowRect {
            x: -420,
            y: 40,
            width: 360,
            height: 410,
        };
        let saved = PersonalLayout {
            preset: BundledTemplate::CreativeStudio,
            board: Some(rect),
            checklist: Some(rect),
        };
        let mut current = PersonalLayout::default();
        assert_eq!(Review::proposed(Some(saved), current), saved);
        current.board = Some(WindowRect { x: 400, ..rect });
        let proposed = Review::proposed(Some(saved), current);
        assert_eq!(
            proposed,
            PersonalLayout {
                board: current.board,
                ..saved
            }
        );
        assert_eq!(Review::proposed(None, current), current);
    }

    #[test]
    fn layout_review_only_exposes_the_current_step_and_returns_to_its_opener() {
        use super::Action::{Cancel, Layout};
        let mut review = Review {
            owner: [5; 32],
            revision: 2,
            saved: Some(PersonalLayout::default()),
            candidate: PersonalLayout::default(),
            step: Step::Review,
        };
        let mut expected = vec![Layout(Op::Use)];
        expected.extend(PRESETS.map(|p| Layout(Op::Select(p))));
        expected.extend([
            Layout(Op::Save),
            Layout(Op::Clear),
            Layout(Op::Reset),
            Cancel,
        ]);
        assert!(review.actions() == expected);
        for (step, confirm) in [
            (Step::Saving, Op::ConfirmSave),
            (Step::Clearing, Op::ConfirmClear),
        ] {
            review.step = step;
            assert!(review.actions() == [Cancel, Layout(confirm)]);
            assert!(expected.contains(&Layout(review.back())));
        }
    }

    #[test]
    fn review_never_writes_without_matching_confirmation_and_device() {
        let mut review = Review {
            owner: [1; 32],
            revision: 7,
            saved: None,
            candidate: PersonalLayout {
                preset: BundledTemplate::Friends,
                ..Default::default()
            },
            step: Step::Review,
        };
        for op in [Op::Use, Op::Clear, Op::ConfirmClear, Op::ConfirmSave] {
            assert!(!review.actions().contains(&Action::Layout(op)));
            assert!(review.write(op, review.owner).is_none());
        }
        review.saved = Some(PersonalLayout::default());
        assert!(review.back() == Op::Open);
        assert!(review.actions().contains(&Action::Layout(Op::Use)));
        review.step = Step::Saving;
        assert!(review.back() == Op::Save);
        assert!(review.actions()[0] == Action::Cancel);
        assert!(review.write(Op::ConfirmSave, [2; 32]).is_none());
        assert!(review.write(Op::ConfirmClear, review.owner).is_none());
        assert_eq!(
            review.write(Op::ConfirmSave, review.owner),
            Some((7, Some(review.candidate)))
        );
        review.step = Step::Clearing;
        assert!(review.back() == Op::Clear);
        assert!(review.write(Op::ConfirmSave, review.owner).is_none());
        assert_eq!(
            review.write(Op::ConfirmClear, review.owner),
            Some((7, None))
        );
    }
}
