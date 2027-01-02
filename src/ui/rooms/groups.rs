//! Group Rooms are independent of the two-device LAN service.
//!
//! In `rooms`, set `self.groups.host = Some(groups::bridge::Host { ... })` while closed.
//! Call `groups.poll(device)` on each window tick; notify on true. The independent
//! host owns the watch sender. Signal on device/roster/session changes; drop
//! it on shutdown. Close and clear `host` before switching identities.
//! For an already paired Recovery installation set only `Host::recovery`.
//! Never share its vault with `live::Session`.
//! Do not replay pending intents after restart: Load -> Resume -> fresh facts.
use super::*;
pub(super) mod bridge;
pub(super) mod live;
pub(super) mod model;
pub(super) mod recovery;
pub(in crate::ui) use model::Op;
use model::{
    Backend, Change, Click, Control, Direction, Entry, Fingerprint, Form, Model, Page, Projection,
    setup::{self, Field, Step},
};

/// Returns only independently verified, currently leased assignments.
/// Both calls must be nonblocking. The worker must recheck before installation.
pub(super) trait Provisioner {
    fn current(&self) -> Option<setup::VerifiedAssignments>;
    fn submit(&mut self, plan: setup::Plan, verified: setup::VerifiedAssignments) -> bool;
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) provisioner: Option<Box<dyn Provisioner>>,
    state: Model,
    pub(super) host: Option<bridge::Host>,
    worker: Option<bridge::Worker>,
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    editor: Option<Entity<InputState>>,
}

impl Panel {
    /// Poll first. Only a fresh, explicit provisioner review may consume this
    /// local plan. Recheck its generation on every asynchronous completion.
    pub(super) fn staged(&self, device: Option<Fingerprint>) -> Option<(u64, &setup::Plan)> {
        self.state.staged(device).filter(|(_, plan)| {
            plan.participants.iter().all(|participant| {
                iarsee_direct::fingerprint(&participant.card).ok() == Some(participant.direct_pin)
            })
        })
    }

    pub(super) fn poll(&mut self, device: Option<Fingerprint>) -> bool {
        let current = self.provisioner.as_ref().and_then(|p| p.current());
        let changed = self.state.refresh_assignments(device, current.as_ref())
            || (self.staged(device).is_some()
                && current.is_some_and(|v| self.state.review_assignments(device, v)));
        let Some(worker) = &mut self.worker else {
            return changed;
        };
        match worker.poll() {
            Ok(Some(event)) => self.state.receive(event) || changed,
            Ok(None) => changed,
            Err(reason) => {
                self.worker = None;
                self.editor = None;
                self.state.invalidate(reason);
                true
            }
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.state.visible()
    }

    pub(super) fn close(&mut self) {
        self.provisioner = None;
        self.worker = None;
        self.state.close();
        self.editor = None;
    }

    pub(super) fn order(&self) -> Vec<keys::Target> {
        self.state
            .controls()
            .into_iter()
            .map(|c| keys::Target::Button(Action::Groups(c.1)))
            .chain([keys::Target::Button(Action::Cancel)])
            .collect()
    }
}

impl Rooms {
    pub(super) fn group_action(&mut self, op: Op, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.groups.poll(self.service.device_pin());
        if !matches!(self.stage, Stage::Home) || !self.groups.state.allows(op) {
            return;
        }
        let panel = &mut self.groups;
        if matches!(
            op,
            Op::Act(_, Click::Setup(setup::Action::ConfirmAssignments))
        ) {
            let current = panel.provisioner.as_ref().and_then(|p| p.current());
            if let Some(reviewed) =
                panel
                    .state
                    .take_reviewed(op, self.service.device_pin(), current.as_ref())
            {
                let (plan, verified) = reviewed.into_parts();
                if !panel
                    .provisioner
                    .as_mut()
                    .is_some_and(|p| p.submit(plan, verified))
                {
                    panel.state.notice =
                        Some("The assignment changed or the worker stopped. Review setup again.");
                }
            }
            return;
        }
        if panel.worker.is_none()
            && let Some(host) = &mut panel.host
            && matches!(op, Op::Open | Op::Act(_, Click::Load))
        {
            match bridge::Worker::start(host, panel.running.clone()) {
                Ok(worker) => panel.worker = Some(worker),
                Err(reason) => {
                    panel.state.invalidate(reason);
                    return;
                }
            }
        }
        if let Op::Act(_, Click::Focus) = op {
            if let Some(input) = &panel.editor {
                self.keyboard = None;
                input.update(cx, |state, cx| state.focus(window, cx));
            }
            return;
        }
        let input = if matches!(op, Op::Act(_, Click::Submit)) {
            panel
                .editor
                .as_ref()
                .map(|e| e.read(cx).value().to_string())
        } else {
            None
        };
        let input = Zeroizing::new(input.unwrap_or_default());
        if panel.state.setup.is_some() || matches!(op, Op::Act(_, Click::Setup(_))) {
            panel
                .state
                .setup_action(op, input, self.service.device_pin());
        } else if let Some(text) = panel.state.act(
            op,
            input,
            panel.worker.as_mut().map(|w| w as &mut dyn Backend),
        ) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        let (masked, value) = if let Some((field, value)) =
            panel.state.setup.as_ref().and_then(setup::Draft::editor)
        {
            (field == Field::Card, value)
        } else if let Page::Form(form) = panel.state.page {
            (matches!(form, Form::Join | Form::Invite), "")
        } else {
            panel.editor = None;
            return;
        };
        if panel.editor.is_none() {
            let editor = cx.new(|cx| {
                let mut state = InputState::new(window, cx).masked(masked);
                if !value.is_empty() {
                    state.set_value(value.to_owned(), window, cx);
                }
                state
            });
            cx.subscribe_in(&editor, window, |this, input, event, _, cx| {
                match event {
                    InputEvent::Focus
                        if this.room_visible()
                            && this
                                .rooms
                                .groups
                                .editor
                                .as_ref()
                                .is_some_and(|e| e.entity_id() == input.entity_id()) =>
                    {
                        this.rooms.keyboard = None;
                        this.focused_field = Some(input.entity_id());
                    }
                    InputEvent::Blur if this.focused_field == Some(input.entity_id()) => {
                        this.focused_field = None;
                    }
                    _ => return,
                }
                cx.notify();
            })
            .detach();
            panel.editor = Some(editor);
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .chunks(2)
        .map(|part| format!("{:02X}{:02X}", part[0], part[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Iarsee {
    fn group_setup(&self, draft: &setup::Draft, body: Div, buttons: Div) -> Div {
        let panel = &self.rooms.groups;
        let plan = &draft.plan;
        let note = |s: &'static str| self.panel_note(s);
        let body = body.child(note(
            "Local draft only · Closing discards it. No group or invitations have been created.",
        ));
        match &draft.step {
            Step::Assignments(review) => return review.panel(body, buttons),
            Step::Edit(field) => return body
                .children(panel.editor.as_ref().map(|input| self.panel_field(field.label(), None, input)))
                .child(note("Choose Edit field to type, then Tab to the action."))
                .child(buttons),
            Step::Compare(peer) => return body
                .child(self.group_fingerprint("PARTICIPANT · DIRECT DEVICE", peer.direct_pin))
                .child(note("Compare the entire fingerprint with the participant over a separate trusted channel. Reject any mismatch. MLS verification is still required."))
                .child(buttons),
            _ => {}
        }
        let title = if panel.staged(self.rooms.service.device_pin()).is_some() {
            "Approved locally · MLS setup still required"
        } else if matches!(draft.step, Step::Review) {
            "Review private group"
        } else {
            "Plan a private group"
        };
        body.child(self.display(title.to_owned(), self.ws.theme.accent, 17.))
            .child(self.panel_note(format!("Name: {}", if plan.name.is_empty() { "Choose a name" } else { plan.name.as_str() })))
            .child(self.panel_note(format!("Description: {}", if plan.description.is_empty() { "None" } else { plan.description.as_str() })))
            .child(note(plan.privacy.label()))
            .child(self.panel_note(format!("Workspace: {} · Your proposed role: {}", plan.workspace.name(), plan.creator_role.label())))
            .child(note("Recovery unconfirmed · MLS keys, membership and recovery must be checked before use."))
            .children(plan.local_direct.map(|pin| self.group_fingerprint("YOUR DIRECT DEVICE", pin)))
            .children(plan.local_mls.map(|pin| self.group_fingerprint("YOUR MLS SIGNING KEY", pin)))
            .when(plan.participants.is_empty(), |body| body.child(note("Add at least one participant using their direct device card. Up to eight devices.")))
            .children(plan.participants.iter().enumerate().map(|(i,p)| col().flex_none()
                .child(self.panel_note(format!("Participant {} · Proposed {}", i+1, p.role.label())))
                .child(self.group_fingerprint("DIRECT DEVICE · COMPARED", p.direct_pin))))
            .child(buttons)
    }

    fn group_fingerprint(&self, title: &'static str, id: Fingerprint) -> Div {
        col()
            .flex_none()
            .child(tag(title, self.ws.theme.secondary))
            .children(id.chunks(16).map(|line| div().child(hex(line))))
    }

    fn group_heading(&self, entry: &Entry) -> Div {
        col()
            .gap_1()
            .flex_none()
            .child(self.display(entry.name.clone(), self.ws.theme.accent, 17.))
            .child(self.panel_note(format!(
                "Epoch {} · Revision {}",
                entry.pin.epoch, entry.pin.revision
            )))
            .child(self.group_fingerprint("GROUP ID", entry.pin.group))
    }

    pub(super) fn group_panel(&self, cx: &Context<Self>) -> Div {
        let panel = &self.rooms.groups;
        let state = &panel.state;
        let t = &self.ws.theme;
        let note = |s: &'static str| self.panel_note(s);
        let warning = |s: &'static str| note(s).text_color(rgb(t.warning));
        let buttons = row()
            .flex_wrap()
            .gap_2()
            .children(state.controls().into_iter().map(|Control(label, op)| {
                self.room_button(
                    label,
                    Action::Groups(op),
                    matches!(op, Op::Act(_, Click::Refresh | Click::CatchUp)),
                    cx,
                )
            }));
        let body = col()
            .flex_none()
            .gap_2()
            .child(tag("GROUP ROOMS", t.accent))
            .children(state.notice.map(warning));
        if state.waiting() {
            return body.child(note(
                "Waiting for the group service. Closing this panel won’t undo a submitted request.",
            ));
        }
        if let Some(draft) = &state.setup {
            return self.group_setup(draft, body, buttons);
        }
        if let (Page::Form(form), Some(input)) = (state.page, &panel.editor) {
            let hint = match form {
                Form::Create => "Choose a group name · up to 80 bytes.",
                Form::Join => {
                    "Paste the invitation for this device · up to 64 KiB. Review before joining."
                }
                Form::Invite => {
                    "Paste the recipient’s card · up to 64 KiB. Review before issuing an invitation."
                }
                Form::Compose => {
                    "Up to 4 KiB. Submitting clears this draft. Check history before repeating a send."
                }
            };
            return body
                .when_some(state.projection.as_ref(), |body, view| match view {
                    Projection::Room(room) => body.child(self.group_heading(&room.entry)),
                    _ => body,
                })
                .child(note(hint))
                .child(self.panel_field(form.label(), None, input))
                .child(note("Choose Edit field to type, then Tab to the action. Closing discards unsent text."))
                .child(buttons);
        }
        match &state.projection {
            None => body.child(buttons),
            Some(Projection::Index { local, saved, card, .. }) => {
                let body = body
                    .child(self.group_fingerprint("YOUR MLS SIGNING KEY", *local))
                    .child(note("Only the provisioned group is available here. Reopen to check its current membership."))
                    .when(card.is_some(), |body| body.child(note("Share your card privately. Clipboard history may retain copies.")))
                    .child(buttons);
                if let Some(entry) = saved.get(state.saved) {
                    body.child(self.panel_note(format!("Saved group {} of {} · membership needs a fresh check", state.saved+1, saved.len())))
                        .child(self.group_heading(entry))
                } else { body.child(note("No groups saved on this device.")) }
            }
            Some(Projection::Review(r)) => body
                .child(self.group_heading(&r.entry))
                .child(self.group_fingerprint("YOUR DEVICE", r.entry.pin.local))
                .child(self.panel_note(format!("{} · Offered role: {}", r.peer.name, r.offered.label())))
                .child(self.group_fingerprint(match r.direction {
                    Direction::Join => "INVITER DEVICE",
                    Direction::Invite => "RECIPIENT DEVICE",
                }, r.peer.device))
                .child(warning("Compare both full MLS signing keys and the group ID over a separate trusted channel. Reject any mismatch. Names alone cannot verify a device."))
                .child(buttons),
            Some(Projection::Invitation { entry, recipient, .. }) => body
                .child(self.group_heading(entry))
                .child(self.group_fingerprint("INTENDED RECIPIENT", *recipient))
                .child(warning("Share this invitation privately. Clipboard history may retain a copy. Check the roster later for membership."))
                .child(buttons),
            Some(Projection::Removed(entry) | Projection::Departed(entry)) => body
                .child(self.group_heading(entry))
                .child(warning(if matches!(state.projection, Some(Projection::Removed(_))) {
                    "This device was removed. Ask for a new invitation and verify the devices again."
                } else {
                    "You left this group. Other members may retain earlier messages. A new invitation is required to rejoin."
                }))
                .child(buttons),
            Some(Projection::Room(room)) => {
                let body = body.child(self.group_heading(&room.entry));
                match state.page {
                    Page::Members(i) => {
                        let m = &room.members[i];
                        body.child(self.panel_note(format!("Device {} of {} · {} · {}", i+1, room.members.len(), m.name, m.role.label())))
                            .child(self.group_fingerprint(if m.device == room.entry.pin.local { "YOUR DEVICE" } else { "MEMBER DEVICE" }, m.device))
                            .child(note(room.status.message()))
                            .child(note("Compare fingerprints independently. Role and removal controls require current permissions."))
                            .child(buttons)
                    }
                    Page::Confirm(change) => {
                        let (device, detail) = match change {
                            Change::SetRole(id, model::Role::Admin) => (id, "Grant this device administrator permissions?"),
                            Change::SetRole(id, _) => (id, "Revoke this device’s administrator permissions?"),
                            Change::Remove(id) => (id, "Remove this device from the group? It may retain earlier messages."),
                            Change::Leave => (room.entry.pin.local, "Leave this group? You’ll need a new invitation to rejoin. Earlier messages may remain on other devices."),
                        };
                        body.child(self.group_fingerprint("AFFECTED DEVICE", device))
                            .child(warning(detail))
                            .child(buttons)
                    }
                    _ => {
                        let page = if let Page::History(i) = state.page { i } else { 0 };
                        let body = body.child(note(room.status.message()))
                            .when(room.mailbox.is_some(), |body| body.child(note("This window retains up to 128 messages from the current membership. Sending hands encrypted messages to the host; delivery remains unconfirmed.")))
                            .children(room.members.iter().find(|m| m.device == room.entry.pin.local)
                                .map(|m| self.panel_note(format!("Your role: {} · {} devices", m.role.label(), room.members.len()))))
                            .child(buttons);
                        if !room.status.can_send() { return body; }
                        body.child(note(if room.recent.is_empty() { "No recent messages." } else { "Recent messages · newest first" }))
                            .children(room.recent.iter().skip(page*model::PAGE).take(model::PAGE).map(|line| {
                                let source = if line.source.unconfirmed { "Delivery unconfirmed" }
                                    else if line.source.recovered { "Recovered" } else { "Live" };
                                col().flex_none().bg(rgb(t.bg)).p_2()
                                    .child(self.panel_note(format!("{} · {}", line.name, source)))
                                    .child(self.group_fingerprint("AUTHOR DEVICE", line.sender))
                                    .child(Label::new(line.body.to_string()).selectable(true))
                            }))
                            .when(room.truncated, |body| body.child(note("Earlier history is outside this view.")))
                    }
                }
            }
        }
    }
}
