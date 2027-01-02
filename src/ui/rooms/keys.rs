use super::*;
use std::{cell::RefCell, rc::Rc};

gpui_kit::actions!(iarsee, [RoomNext, RoomPrevious]);

pub(crate) fn bind_room_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", RoomNext, Some("IarseeRoom")),
        KeyBinding::new("shift-tab", RoomPrevious, Some("IarseeRoom")),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Name,
    Ip,
    Card,
    Invite,
    Message,
    Item,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Input(Field),
    Button(Action),
    Inline(&'static str, usize, Option<[u8; 16]>),
}

pub(super) fn retain_cancel(current: Option<Target>, available: &[Target]) -> bool {
    let cancel = Target::Button(Action::Cancel);
    current == Some(cancel) && available.contains(&cancel)
}

// Share the rendered, generation-checked callbacks with keyboard activation.
// Rebuild on every room render; never retain a project after hiding the room.
type Activate = Rc<dyn Fn(&mut Iarsee, &mut Window, &mut Context<Iarsee>)>;

#[derive(Default)]
pub(super) struct InlineControls {
    actions: RefCell<Vec<(Target, Activate)>>,
    reveal: std::cell::Cell<Option<Target>>,
}

impl InlineControls {
    pub(super) fn clear(&self) {
        self.actions.borrow_mut().clear();
    }

    fn append(&self, order: &mut Vec<Target>) {
        order.extend(self.actions.borrow().iter().map(|(target, _)| *target));
    }

    fn get(&self, target: Target) -> Option<Activate> {
        self.actions
            .borrow()
            .iter()
            .find(|(key, _)| *key == target)
            .map(|(_, action)| action.clone())
    }
}

// Different transcripts can have identical buttons. Capture the opener before
// Cancel closes the view, without adding it to the Tab order.
pub(super) struct FocusOrder {
    targets: Vec<Target>,
    opener: Option<Target>,
}

impl FocusOrder {
    pub(super) fn contains(&self, target: &Target) -> bool {
        self.targets.contains(target)
    }

    fn back_target(&self, after: &Self) -> Option<Target> {
        self.opener.filter(|target| after.contains(target))
    }
}

struct Transcript {
    opener: Action,
    len: usize,
    page: usize,
}

impl Transcript {
    fn visible(
        current: Option<&ChatReview>,
        previous: Option<(&PreviousChat, usize)>,
        saved: Option<&Recovery>,
    ) -> Option<Self> {
        let (opener, len, page) = match (current, previous, saved) {
            (Some(review), _, _) => (Action::ReviewChat, review.lines.len(), review.page),
            (_, Some((chat, page)), _) => (Action::PreviousChat, chat.lines.len(), page),
            (_, _, Some(Recovery::Visible(_, Content::Chat(lines), page))) => {
                (Action::Recover(Slot::Chat), lines.len(), *page)
            }
            _ => return None,
        };
        Some(Self { opener, len, page })
    }

    fn arrow(&self, key: &str) -> Option<Action> {
        match key {
            "left" if self.page > 0 => Some(Action::ChatPage(self.page - 1)),
            "right" if self.page + 1 < self.len.div_ceil(CHAT_PAGE) => {
                Some(Action::ChatPage(self.page + 1))
            }
            _ => None,
        }
    }

    fn focus_order(&self) -> FocusOrder {
        let mut targets = Vec::new();
        for key in ["left", "right"] {
            if let Some(action) = self.arrow(key) {
                targets.push(Target::Button(action));
            }
        }
        if self.opener == Action::Recover(Slot::Chat) {
            targets.push(Target::Button(Action::DeleteCopy));
        }
        targets.push(Target::Button(Action::Cancel));
        FocusOrder {
            targets,
            opener: Some(Target::Button(self.opener)),
        }
    }
}

fn grid_step(action: Action, key: &str) -> Option<Action> {
    let (mut x, mut y, side) = match action {
        Action::Paint(x, y) => (x, y, 16),
        Action::SelectColor(index) => (index % 4, index / 4, 4),
        _ => return None,
    };
    match key {
        "left" => x = x.saturating_sub(1),
        "right" => x = (x + 1).min(side - 1),
        "up" => y = y.saturating_sub(1),
        "down" => y = (y + 1).min(side - 1),
        _ => return None,
    }
    Some(match action {
        Action::Paint(..) => Action::Paint(x, y),
        _ => Action::SelectColor(y * side + x),
    })
}

impl Rooms {
    fn input(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Name => &self.name,
            Field::Ip => &self.ip,
            Field::Card => &self.card,
            Field::Invite => &self.invite,
            Field::Message => &self.message,
            Field::Item => self.apps.label_field(),
        }
    }

    pub(super) fn subscribe_room_fields(&self, window: &mut Window, cx: &mut Context<Iarsee>) {
        for (field, input) in [
            (Field::Name, &self.name),
            (Field::Ip, &self.ip),
            (Field::Card, &self.card),
            (Field::Invite, &self.invite),
            (Field::Message, &self.message),
            (Field::Item, self.apps.label_field()),
        ] {
            cx.subscribe_in(input, window, move |this, input, event, window, cx| {
                if !this.room_visible() {
                    return;
                }
                let target = Target::Input(field);
                match event {
                    InputEvent::PressEnter { .. } => {
                        // Enter on the final field may only open a review.
                        // Connecting always takes a separate confirmation.
                        let review = match (field, &this.rooms.stage) {
                            (Field::Card, Stage::Create) => Action::ReviewGuest,
                            (Field::Invite, Stage::Join) => Action::ReviewHost,
                            _ => return,
                        };
                        this.room_action(review, window, cx);
                        return;
                    }
                    InputEvent::Focus if this.rooms.focus_order().contains(&target) => {
                        this.rooms.keyboard = Some(target);
                        this.focused_field = Some(input.entity_id());
                    }
                    InputEvent::Blur => {
                        if this.focused_field == Some(input.entity_id()) {
                            this.focused_field = None;
                        }
                        if this.rooms.keyboard == Some(target) {
                            this.rooms.keyboard = None;
                        }
                    }
                    _ => return,
                }
                cx.notify();
            })
            .detach();
        }
    }

    fn transcript(&self) -> Option<Transcript> {
        if self.outbox.is_some() {
            return None;
        }
        let saved = self.identity.recovery.as_ref().filter(|_| {
            matches!(self.stage, Stage::Home)
                && self.identity.busy().is_none()
                && self.identity.background_notice().is_none()
        });
        Transcript::visible(self.chat_review.as_ref(), self.previous_view(), saved)
    }

    pub(super) fn focus_order(&self) -> FocusOrder {
        if self.groups.visible() {
            return FocusOrder {
                targets: self.groups.order(),
                opener: Some(Target::Button(Action::Groups(groups::Op::Open))),
            };
        }
        if self.mailbox.visible() {
            return FocusOrder {
                targets: self.mailbox.order(),
                opener: Some(Target::Button(Action::Mailbox(mailbox::Op::Open))),
            };
        }
        if let Some(review) = &self.layout_review {
            return FocusOrder {
                targets: review.actions().into_iter().map(Target::Button).collect(),
                opener: Some(Target::Button(Action::Layout(review.back()))),
            };
        }
        if let Some(transcript) = self.transcript() {
            return transcript.focus_order();
        }
        let mut order = self.base_focus_order();
        let review = &self.identity.offline_review;
        let control = match &self.outbox {
            Some(screen) => screen.review_control(review),
            None if review.remembered().is_some()
                && order.contains(&Target::Button(Action::Outbox(outbox::Op::Open))) =>
            {
                Some(outbox::Op::Forget)
            }
            None => None,
        };
        if let Some(op) = control {
            order.push(Target::Button(Action::Outbox(op)));
        }
        if order.contains(&Target::Button(Action::Outbox(outbox::Op::Open)))
            && matches!(self.stage, Stage::Home)
        {
            order.push(Target::Button(Action::Layout(personal::Op::Open)));
            if self.preferred_view.is_some() {
                order.push(Target::Button(Action::Layout(personal::Op::Reset)));
            }
        }
        if self.can_forget_copy() {
            order.push(Target::Button(Action::Outbox(outbox::Op::ReviewForget)));
        }
        FocusOrder {
            targets: order,
            opener: None,
        }
    }

    fn base_focus_order(&self) -> Vec<Target> {
        use super::Action::*;
        use Target::{Button, Input};
        if let Some(screen) = &self.outbox {
            return screen.order();
        }
        match self.stage {
            Stage::Home if self.identity.busy().is_some() => vec![Button(Cancel)],
            Stage::Home if self.identity.background_notice().is_some() => {
                vec![Button(Create), Button(Join)]
            }
            Stage::Home => match &self.identity.recovery {
                Some(Recovery::Review(..)) => vec![Button(RevealCopy), Button(Cancel)],
                Some(Recovery::Visible(..)) => vec![Button(DeleteCopy), Button(Cancel)],
                Some(Recovery::ConfirmDelete(..)) => {
                    vec![Button(Cancel), Button(ConfirmDeleteCopy)]
                }
                None => {
                    let mut order = vec![
                        Button(Create),
                        Button(Join),
                        Button(Groups(groups::Op::Open)),
                        Button(Mailbox(mailbox::Op::Open)),
                        Button(SaveIdentity),
                        Button(RestoreIdentity),
                    ];
                    if self.identity.saved(&self.service) {
                        order.extend([Button(Recover(Slot::Draft)), Button(Recover(Slot::Chat))]);
                        order.push(Button(Outbox(outbox::Op::Open)));
                        self.inline_controls.append(&mut order);
                    }
                    order
                }
            },
            Stage::Create if self.retry_peer.is_some() => vec![
                Input(Field::Name),
                Input(Field::Ip),
                Input(Field::Card),
                Button(ReviewGuest),
                Button(Cancel),
            ],
            Stage::Join if self.retry_peer.is_some() => vec![
                Button(CopyCard),
                Input(Field::Name),
                Input(Field::Invite),
                Button(ReviewHost),
                Button(Cancel),
            ],
            Stage::Template { suggestion, .. } => {
                vec![Button(Cancel), Button(UseTemplate(suggestion))]
            }
            Stage::Create | Stage::Join => {
                let mut order = vec![Button(CopyTemplate), Button(ReviewTemplate)];
                order.extend(PRESETS.map(|preset| Button(Preset(preset))));
                order.push(Button(WorkspaceOptions));
                if self.workspace_open {
                    self.inline_controls.append(&mut order);
                }
                order.extend(if matches!(self.stage, Stage::Create) {
                    [
                        Input(Field::Name),
                        Input(Field::Ip),
                        Input(Field::Card),
                        Button(ReviewGuest),
                    ]
                } else {
                    [
                        Button(CopyCard),
                        Input(Field::Name),
                        Input(Field::Invite),
                        Button(ReviewHost),
                    ]
                });
                order
            }
            Stage::ReviewGuest { .. } => vec![Button(Edit), Button(ConfirmGuest), Button(Cancel)],
            Stage::ReviewHost { .. } => vec![Button(Edit), Button(ConfirmHost), Button(Cancel)],
            Stage::Waiting(_) => vec![Button(CopyInvite), Button(Cancel)],
            Stage::StartingHost | Stage::Connecting => vec![Button(Cancel)],
            Stage::Chat(_) => {
                let mut order = self.custom.tabs().map(|tab| Button(Tab(tab))).to_vec();
                order.extend([Button(LiveStudio), Button(WorkspaceOptions)]);
                if self.workspace_open || self.studio_open {
                    self.inline_controls.append(&mut order);
                }
                if let Some(panel) = self.apps.tab {
                    self.apps.append_focus_order(panel, &mut order);
                } else {
                    if self.previous.is_some() {
                        order.push(Button(PreviousChat));
                    }
                    order.extend([Input(Field::Message), Button(Send)]);
                    if self.identity.saved(&self.service) {
                        order.extend([Button(SaveDraft), Button(SaveChat)]);
                        order.push(Button(Outbox(outbox::Op::Setup)));
                        order.push(Button(Outbox(outbox::Op::Open)));
                    }
                }
                if let Some(action) = self.apps.companion_action() {
                    order.push(Button(action));
                }
                if self.can_review_chat() {
                    order.push(Button(ReviewChat));
                }
                order.push(Button(Leave));
                order
            }
            Stage::Disconnected {
                reviewing: true, ..
            } => vec![Button(Cancel)],
            Stage::Disconnected { .. } => {
                let mut order = Vec::new();
                if self.can_review_unconfirmed() {
                    order.push(Button(ReviewUnconfirmed));
                }
                if self.previous.is_some() {
                    order.push(Button(PreviousChat));
                }
                if self.can_retry() {
                    order.extend([Button(HostAgain), Button(JoinAgain)]);
                }
                if self.identity.saved(&self.service) {
                    order.extend([Button(SaveDraft), Button(SaveChat)]);
                    order.push(Button(Outbox(outbox::Op::Open)));
                }
                if self.can_review_chat() {
                    order.push(Button(ReviewChat));
                }
                self.inline_controls.append(&mut order);
                order.push(Button(Discard));
                order
            }
        }
    }
}

impl Iarsee {
    // GPUI dispatches bound actions before raw key events. Handle the
    // dialog's traversal here, before Root advances to another text field.
    pub(in crate::ui) fn room_traversal(&self, layer: Div, cx: &Context<Self>) -> Div {
        layer.when(self.room_visible() && self.menu.is_none(), |layer| {
            layer
                .key_context("IarseeRoom")
                .on_action(cx.listener(|this, _: &RoomNext, w, cx| this.room_tab(false, w, cx)))
                .on_action(cx.listener(|this, _: &RoomPrevious, w, cx| this.room_tab(true, w, cx)))
        })
    }

    fn room_tab(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.rooms.focus_order().targets;
        if order.is_empty() {
            return;
        }
        // Sending replaces the editor (and its focus handle) to drop undo
        // history. The old editor's blur can arrive after the replacement.
        let previous = order.iter().position(|target| match *target {
            Target::Input(field) => self
                .rooms
                .input(field)
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            Target::Button(_) | Target::Inline(..) => Some(*target) == self.rooms.keyboard,
        });
        let index = match (previous, reverse) {
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
            (None, true) => order.len() - 1,
            (None, false) => 0,
        };
        let target = order[index];
        // The tab ring includes fixed footer actions. Only scroll the body
        // for buttons whose location is known, and only on keyboard traversal.
        if let Target::Button(action) = target {
            use super::Action::*;
            let y = match action {
                Layout(personal::Op::Use) => Some(px(0.)),
                Layout(_) => Some(-self.dialog_scroll.max_offset().y),
                Outbox(op) => Some(if op.at_top(self.rooms.outbox.as_deref()) {
                    px(0.)
                } else {
                    -self.dialog_scroll.max_offset().y
                }),
                Cancel
                    if self.rooms.retry_peer.is_some()
                        && matches!(self.rooms.stage, Stage::Create | Stage::Join) =>
                {
                    Some(-self.dialog_scroll.max_offset().y)
                }
                ConfirmGuest | ConfirmHost | Edit | CopyInvite => {
                    Some(-self.dialog_scroll.max_offset().y)
                }
                CopyCard | CopyTemplate | ReviewTemplate | Preset(_) | LiveStudio
                | WorkspaceOptions => Some(px(0.)),
                UseTemplate(_) => Some(-self.dialog_scroll.max_offset().y),
                Companion(..) | SaveDraft | SaveChat | SaveIdentity | RestoreIdentity
                | Recover(_) | RevealCopy | DeleteCopy | ConfirmDeleteCopy => {
                    Some(-self.dialog_scroll.max_offset().y)
                }
                Create | Join | ChatPage(_) | ReviewChat | ReviewUnconfirmed | PreviousChat
                | HostAgain | JoinAgain | Tab(_) => Some(px(0.)),
                _ => None,
            };
            if let Some(y) = y {
                self.dialog_scroll.set_offset(point(px(0.), y));
            }
        }
        self.focus_room_target(Some(target), window, cx);
    }

    fn focus_room_target(
        &mut self,
        target: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rooms.keyboard = target;
        self.rooms.inline_controls.reveal.set(target);
        if let Some(Target::Input(field)) = target {
            let input = self.rooms.input(field);
            input.update(cx, |state, cx| state.focus(window, cx));
        } else {
            if let Some(Target::Button(action)) = target {
                self.rooms.apps.focus_button(action);
            }
            window.focus(&self.panel_focus, cx);
        }
        cx.notify();
    }

    pub(super) fn update_room_focus(
        &mut self,
        action: Action,
        before: &FocusOrder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.rooms.focus_order();
        if before.targets == order.targets {
            return;
        }
        let target = match (action, &self.rooms.stage) {
            (Action::Cancel | Action::Layout(personal::Op::Use | personal::Op::Reset), _)
                if before.opener.is_some() =>
            {
                before.back_target(&order)
            }
            (Action::Create | Action::HostAgain, Stage::Create)
            | (Action::Join | Action::JoinAgain, Stage::Join) => Some(Target::Input(Field::Name)),
            (Action::Edit, Stage::Create) => Some(Target::Input(Field::Card)),
            (Action::Edit, Stage::Join) => Some(Target::Input(Field::Invite)),
            (Action::Cancel, Stage::Create | Stage::Join) => {
                Some(Target::Button(Action::ReviewTemplate))
            }
            (Action::UseTemplate(preset), Stage::Create | Stage::Join) => {
                Some(Target::Button(Action::Preset(preset)))
            }
            (Action::Outbox(outbox::Op::History), Stage::Home)
                if order.contains(&Target::Input(Field::Name)) =>
            {
                Some(Target::Input(Field::Name))
            }
            // The first send adds Review chat. Keep focus in the new composer.
            (Action::Send, Stage::Chat(_)) => Some(Target::Input(Field::Message)),
            (Action::Tab(tab), Stage::Chat(_)) => Some(Target::Button(Action::Tab(tab))),
            _ => self.rooms.keyboard.filter(|target| order.contains(target)),
        };
        if matches!(target, Some(Target::Button(Action::Layout(_)))) {
            // The opener belongs to the next rendered panel, whose height
            // isn't available yet. Ask the scroll handle to use its new end.
            self.dialog_scroll.scroll_to_bottom();
        }
        self.focus_room_target(target, window, cx);
    }

    /// Let fields handle their text keys and activate only the focused room button.
    pub(in crate::ui) fn room_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.room_visible()
            || key.modifiers.platform
            || key.modifiers.control
            || key.modifiers.alt
        {
            return false;
        }
        match key.key.as_str() {
            "tab" => {
                self.room_tab(key.modifiers.shift, window, cx);
                true
            }
            name if !key.modifiers.shift => {
                if self.menu.is_none()
                    && let Some(transcript) = self.rooms.transcript()
                    && let Some(action) = transcript.arrow(name)
                {
                    self.room_action(action, window, cx);
                    return true;
                }
                if matches!(name, "enter" | "space")
                    && self.menu.is_none()
                    && let Some(target @ Target::Inline(..)) = self.rooms.keyboard
                    && self.rooms.focus_order().contains(&target)
                    && let Some(activate) = self.rooms.inline_controls.get(target)
                {
                    activate(self, window, cx);
                    return true;
                }
                if let Some(target @ Target::Button(action)) = self.rooms.keyboard
                    && self.rooms.focus_order().contains(&target)
                {
                    if matches!(name, "enter" | "space") {
                        self.room_action(action, window, cx);
                        return true;
                    }
                    if let Some(next) = grid_step(action, name) {
                        self.focus_room_target(Some(Target::Button(next)), window, cx);
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn inline_button(
        &self,
        button: Stateful<Div>,
        id: (&'static str, usize),
        instance: Option<[u8; 16]>,
        cx: &Context<Self>,
        activate: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let target = Target::Inline(id.0, id.1, instance);
        let activate: Activate = Rc::new(activate);
        self.rooms
            .inline_controls
            .actions
            .borrow_mut()
            .push((target, activate.clone()));
        button
            .on_click(cx.listener(move |this, _, window, cx| {
                activate(this, window, cx);
            }))
            .when(self.rooms.keyboard == Some(target), |button| {
                button
                    .relative()
                    .border_1()
                    .border_color(rgb(self.ws.theme.text))
                    .when(
                        self.rooms.inline_controls.reveal.take() == Some(target),
                        |button| {
                            button.child(
                                canvas(
                                    |bounds, window, _| window.request_autoscroll(bounds),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                        },
                    )
            })
    }

    pub(super) fn room_button(
        &self,
        label: &'static str,
        action: Action,
        primary: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let button = self.panel_action(label, Choice::Room(action), primary, cx);
        self.room_control(button, action, cx)
    }

    pub(super) fn room_control(
        &self,
        button: Stateful<Div>,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        button
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.focus_room_target(Some(Target::Button(action)), window, cx);
                }),
            )
            .when(
                self.rooms.keyboard == Some(Target::Button(action)),
                |button| button.border_1().border_color(rgb(self.ws.theme.text)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Binding, CHAT_PAGE, ChatReview, Content, FocusOrder, LineSource, PreviousChat,
        Recovery, RoomLine, Slot, Target::Button, Transcript, Zeroizing,
    };

    #[test]
    fn outbox_progress_preserves_only_an_eligible_cancel_button() {
        let cancel = Button(Action::Cancel);
        let confirm = Button(Action::Outbox(super::outbox::Op::ConfirmHost(1)));
        let order = [cancel, confirm];
        assert!(super::retain_cancel(Some(cancel), &order));
        assert!(!super::retain_cancel(Some(cancel), &[confirm]));
        assert!(!super::retain_cancel(Some(confirm), &order));
        assert!(!super::retain_cancel(None, &order));
    }

    #[test]
    fn all_transcripts_page_without_changing_tab_order_or_stealing_scroll_keys() {
        let mut lines = (0..2 * CHAT_PAGE + 1)
            .map(|i| RoomLine {
                source: LineSource::Peer,
                text: i.to_string(),
            })
            .collect();
        let mut review = ChatReview::open(&lines, &mut false).unwrap();
        let previous = PreviousChat::capture(&mut lines, "", false).unwrap();
        let binding = Binding {
            room: [1; 32],
            local_pin: [2; 32],
            peer_pin: [3; 32],
        };
        for page in [0, 1, 2, 1, 0] {
            review.navigate(Action::ChatPage(page));
            let saved = Recovery::Visible(binding, Content::Chat(review.lines.clone()), page);
            let newer = page.checked_sub(1).map(Action::ChatPage);
            let older = (page < 2).then_some(Action::ChatPage(page + 1));
            for (view, opener) in [
                (
                    Transcript::visible(Some(&review), None, None),
                    Action::ReviewChat,
                ),
                (
                    Transcript::visible(None, Some((&previous, page)), None),
                    Action::PreviousChat,
                ),
                (
                    Transcript::visible(None, None, Some(&saved)),
                    Action::Recover(Slot::Chat),
                ),
            ] {
                let view = view.unwrap();
                assert!(view.arrow("left") == newer);
                assert!(view.arrow("right") == older);
                assert!(view.arrow("pageup").is_none());
                assert!(view.arrow("pagedown").is_none());
                let mut expected = Vec::new();
                expected.extend(newer.map(Button));
                expected.extend(older.map(Button));
                if opener == Action::Recover(Slot::Chat) {
                    expected.push(Button(Action::DeleteCopy));
                }
                expected.push(Button(Action::Cancel));
                let order = view.focus_order();
                assert!(order.targets == expected);
                assert!(order.opener == Some(Button(opener)));
            }
        }
        let draft = Recovery::Visible(binding, Content::Draft(Zeroizing::new(String::new())), 0);
        assert!(Transcript::visible(None, None, Some(&draft)).is_none());
        let confirm = Recovery::ConfirmDelete(binding, Content::Chat(review.lines));
        assert!(Transcript::visible(None, None, Some(&confirm)).is_none());
    }

    #[test]
    fn back_restores_only_the_original_button_even_on_single_page_reviews() {
        let room = FocusOrder {
            targets: vec![
                Button(Action::PreviousChat),
                Button(Action::ReviewChat),
                Button(Action::Leave),
            ],
            opener: None,
        };
        let home = FocusOrder {
            targets: vec![
                Button(Action::Recover(Slot::Draft)),
                Button(Action::Recover(Slot::Chat)),
            ],
            opener: None,
        };
        for (opener, after, other) in [
            (Action::ReviewChat, &room, &home),
            (Action::PreviousChat, &room, &home),
            (Action::Recover(Slot::Chat), &home, &room),
        ] {
            let before = Transcript {
                opener,
                len: CHAT_PAGE,
                page: 0,
            }
            .focus_order();
            assert!(
                !before
                    .targets
                    .iter()
                    .any(|t| matches!(t, Button(Action::ChatPage(_))))
            );
            assert!(before.back_target(after) == Some(Button(opener)));
            assert!(before.back_target(other).is_none());
        }
    }
}
