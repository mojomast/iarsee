use super::*;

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

    pub(super) fn focus_order(&self) -> Vec<Target> {
        use super::Action::*;
        use Target::{Button, Input};
        match self.stage {
            Stage::Home if self.identity.busy().is_some() => vec![Button(Cancel)],
            Stage::Home if self.identity.background_notice().is_some() => {
                vec![Button(Create), Button(Join)]
            }
            Stage::Home => match self.identity.recovery {
                Some(Recovery::Review(_)) => vec![Button(RevealDraft), Button(Cancel)],
                Some(Recovery::Visible(..)) => vec![Button(DeleteDraft), Button(Cancel)],
                Some(Recovery::ConfirmDelete(..)) => {
                    vec![Button(Cancel), Button(ConfirmDeleteDraft)]
                }
                None => {
                    let mut order = vec![
                        Button(Create),
                        Button(Join),
                        Button(SaveIdentity),
                        Button(RestoreIdentity),
                    ];
                    if self.identity.saved(&self.service) {
                        order.push(Button(RecoverDraft));
                    }
                    order
                }
            },
            Stage::Create => vec![
                Button(Preset(PRESETS[0])),
                Button(Preset(PRESETS[1])),
                Button(Preset(PRESETS[2])),
                Input(Field::Name),
                Input(Field::Ip),
                Input(Field::Card),
                Button(ReviewGuest),
            ],
            Stage::Join => vec![
                Button(Preset(PRESETS[0])),
                Button(Preset(PRESETS[1])),
                Button(Preset(PRESETS[2])),
                Button(CopyCard),
                Input(Field::Name),
                Input(Field::Invite),
                Button(ReviewHost),
            ],
            Stage::ReviewGuest { .. } => vec![Button(Edit), Button(ConfirmGuest), Button(Cancel)],
            Stage::ReviewHost { .. } => vec![Button(Edit), Button(ConfirmHost), Button(Cancel)],
            Stage::Waiting(_) => vec![Button(CopyInvite), Button(Cancel)],
            Stage::StartingHost | Stage::Connecting => vec![Button(Cancel)],
            Stage::Chat(_) => {
                let mut order = vec![
                    Button(Tab(None)),
                    Button(Tab(Some(Panel::Board))),
                    Button(Tab(Some(Panel::List))),
                ];
                if let Some(panel) = self.apps.tab {
                    self.apps.append_focus_order(panel, &mut order);
                } else {
                    order.extend([Input(Field::Message), Button(Send)]);
                    if self.identity.saved(&self.service) {
                        order.push(Button(SaveDraft));
                    }
                }
                order.push(Button(Leave));
                order
            }
            Stage::Disconnected { .. } if self.identity.saved(&self.service) => {
                vec![Button(SaveDraft), Button(Discard)]
            }
            Stage::Disconnected { .. } => vec![Button(Discard)],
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
        let order = self.rooms.focus_order();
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
            Target::Button(_) => Some(*target) == self.rooms.keyboard,
        });
        let index = match (previous, reverse) {
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
            (None, true) => order.len() - 1,
            (None, false) => 0,
        };
        self.focus_room_target(Some(order[index]), window, cx);
    }

    fn focus_room_target(
        &mut self,
        target: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rooms.keyboard = target;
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
        before: &[Target],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.rooms.focus_order();
        if before == order.as_slice() {
            return;
        }
        let target = match (action, &self.rooms.stage) {
            (Action::Create, Stage::Create) | (Action::Join, Stage::Join) => {
                Some(Target::Input(Field::Name))
            }
            (Action::Edit, Stage::Create) => Some(Target::Input(Field::Card)),
            (Action::Edit, Stage::Join) => Some(Target::Input(Field::Invite)),
            (Action::Tab(tab), Stage::Chat(_)) => Some(Target::Button(Action::Tab(tab))),
            _ => self.rooms.keyboard.filter(|target| order.contains(target)),
        };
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
