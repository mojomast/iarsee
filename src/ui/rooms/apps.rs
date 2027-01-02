use super::keys::{Field, Target};
use super::*;
use crate::native::Snapshot;

const COLORS: [u32; 16] = [
    0xf4f1e8, 0x242530, 0x686a78, 0xb8bdc8, 0x883c5c, 0xdf5252, 0xee8a42, 0xf2cc59, 0x2e694e,
    0x57aa58, 0x86c89b, 0x26627a, 0x4b97d5, 0x564ca2, 0xab69c3, 0xe99fbb,
];

fn checklist_items(list: &[Option<(String, bool)>]) -> impl Iterator<Item = (u8, &(String, bool))> {
    (0u8..)
        .zip(list)
        .filter_map(|(slot, entry)| entry.as_ref().map(|item| (slot, item)))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Consent {
    #[default]
    Off,
    Allowing,
    Allowed,
    Revoking,
}

impl Consent {
    fn observe(&mut self, allowed: bool) {
        *self = match (*self, allowed) {
            (Self::Allowing, true) => Self::Allowed,
            (Self::Allowing | Self::Allowed | Self::Revoking, false) => Self::Off,
            (state, _) => state,
        };
    }

    fn can_revoke(self) -> bool {
        matches!(self, Self::Allowing | Self::Allowed)
    }
}

pub(super) struct Apps {
    pub(super) tab: Option<Panel>,
    board_consent: Consent,
    list_consent: Consent,
    contents: Snapshot,
    color: u8,
    swatch: u8,
    pixel: (u8, u8),
    list_scroll: ScrollHandle,
    label: Entity<InputState>,
}

impl Apps {
    pub(super) fn label_field(&self) -> &Entity<InputState> {
        &self.label
    }

    pub(super) fn append_focus_order(&self, panel: Panel, order: &mut Vec<Target>) {
        let consent = match panel {
            Panel::Board => self.board_consent,
            Panel::List => self.list_consent,
        };
        if consent == Consent::Off {
            order.push(Target::Button(Action::Allow(panel, true)));
        } else if consent.can_revoke() {
            order.push(Target::Button(Action::Allow(panel, false)));
        }
        if panel == Panel::Board && self.contents.board.is_some() {
            order.extend([
                Target::Button(Action::SelectColor(self.swatch)),
                Target::Button(Action::Paint(self.pixel.0, self.pixel.1)),
            ]);
        }
        if panel == Panel::List
            && let Some(list) = &self.contents.list
        {
            order.extend([Target::Input(Field::Item), Target::Button(Action::AddItem)]);
            for (slot, _) in checklist_items(list) {
                order.extend([
                    Target::Button(Action::ToggleItem(slot)),
                    Target::Button(Action::ClearItem(slot)),
                ]);
            }
        }
    }

    pub(super) fn focus_button(&mut self, action: Action) {
        match action {
            Action::SelectColor(index) => self.swatch = index,
            Action::Paint(x, y) => self.pixel = (x, y),
            Action::ToggleItem(slot) | Action::ClearItem(slot)
                if let Some(list) = &self.contents.list
                    && let Some(row) = checklist_items(list).position(|(id, _)| id == slot) =>
            {
                self.list_scroll.scroll_to_item(row);
            }
            _ => {}
        }
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let label = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&label, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.room_action(Action::AddItem, window, cx);
            }
        })
        .detach();
        Self {
            tab: None,
            board_consent: Consent::Off,
            list_consent: Consent::Off,
            contents: Snapshot::default(),
            color: 1,
            swatch: 1,
            pixel: (0, 0),
            list_scroll: ScrollHandle::default(),
            label,
        }
    }

    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.tab = None;
        self.board_consent = Consent::Off;
        self.list_consent = Consent::Off;
        self.contents = Snapshot::default();
        self.reset_board();
        self.clear_label(window, cx);
    }

    fn reset_board(&mut self) {
        self.color = 1;
        self.swatch = self.color;
        self.pixel = (0, 0);
    }

    fn clear_label(&self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.list_scroll.set_offset(point(px(0.), px(0.)));
        self.label
            .update(cx, |state, cx| *state = InputState::new(window, cx));
    }

    pub(super) fn apply(
        &mut self,
        mut snapshot: Snapshot,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) {
        self.board_consent.observe(snapshot.board_allowed);
        self.list_consent.observe(snapshot.list_allowed);
        if self.board_consent != Consent::Allowed {
            snapshot.board = None;
        }
        if self.list_consent != Consent::Allowed {
            snapshot.list = None;
        }
        if self.contents.board.is_some() && snapshot.board.is_none() {
            self.reset_board();
        }
        if self.contents.list.is_some() && snapshot.list.is_none() {
            self.clear_label(window, cx);
        }
        self.contents = snapshot;
    }

    pub(super) fn action(
        &mut self,
        action: Action,
        service: &mut Service,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<(), String> {
        match action {
            Action::Tab(tab) => self.tab = tab,
            Action::Allow(panel, enable) if self.tab == Some(panel) => {
                let consent = match panel {
                    Panel::Board => &mut self.board_consent,
                    Panel::List => &mut self.list_consent,
                };
                if (enable && *consent == Consent::Off) || (!enable && consent.can_revoke()) {
                    service.allow(panel, enable)?;
                    *consent = if enable {
                        Consent::Allowing
                    } else {
                        Consent::Revoking
                    };
                    if !enable {
                        match panel {
                            Panel::Board => {
                                self.contents.board = None;
                                self.reset_board();
                            }
                            Panel::List => {
                                self.contents.list = None;
                                self.clear_label(window, cx);
                            }
                        }
                    }
                }
            }
            Action::SelectColor(color)
                if self.tab == Some(Panel::Board)
                    && self.contents.board.is_some()
                    && usize::from(color) < COLORS.len() =>
            {
                self.color = color;
            }
            Action::Paint(x, y)
                if self.tab == Some(Panel::Board)
                    && self.contents.board.is_some()
                    && x < 16
                    && y < 16 =>
            {
                service.paint(x, y, self.color)?;
            }
            Action::AddItem if self.tab == Some(Panel::List) && self.contents.list.is_some() => {
                let label = self.label.read(cx).value().trim().to_owned();
                if label.is_empty() {
                    return Ok(());
                }
                if label.len() > 64 {
                    return Err("Checklist items can be at most 64 bytes.".into());
                }
                service.add_item(&label)?;
                self.label.update(cx, |state, cx| {
                    *state = InputState::new(window, cx);
                    state.focus(window, cx);
                });
            }
            Action::ToggleItem(slot) | Action::ClearItem(slot) if self.tab == Some(Panel::List) => {
                if let Some((label, done)) = self
                    .contents
                    .list
                    .as_ref()
                    .and_then(|list| list.get(usize::from(slot)))
                    .and_then(Option::as_ref)
                {
                    if matches!(action, Action::ToggleItem(_)) {
                        service.item(slot, label, !*done)?;
                    } else {
                        service.item(slot, "", false)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Iarsee {
    pub(super) fn room_tabs(&self, cx: &Context<Self>) -> Div {
        row().flex_wrap().gap_2().children(
            [
                (
                    if self.rooms.unread {
                        "Chat · Unread"
                    } else {
                        "Chat"
                    },
                    None,
                ),
                ("Pixel board", Some(Panel::Board)),
                ("Checklist", Some(Panel::List)),
            ]
            .into_iter()
            .map(|(label, tab)| {
                self.room_button(label, Action::Tab(tab), self.rooms.apps.tab == tab, cx)
            }),
        )
    }

    pub(super) fn room_app(&self, panel: Panel, cx: &Context<Self>) -> Div {
        let apps = &self.rooms.apps;
        let (name, consent, ready) = match panel {
            Panel::Board => (
                "pixel board",
                apps.board_consent,
                apps.contents.board.is_some(),
            ),
            Panel::List => ("checklist", apps.list_consent, apps.contents.list.is_some()),
        };
        let status = match consent {
            Consent::Off => "Off on this device. Both devices must allow sharing.".to_owned(),
            Consent::Allowing => "Enabling sharing on this device…".into(),
            Consent::Allowed if ready => format!("Sharing the {name} with the other device."),
            Consent::Allowed => "Allowed here. Waiting for the other device to allow.".into(),
            Consent::Revoking => "Revoking access and clearing shared contents…".into(),
        };
        let controls = row()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .child(self.panel_note(status))
            .when(consent == Consent::Off, |controls| {
                controls.child(self.room_button(
                    "Allow sharing",
                    Action::Allow(panel, true),
                    true,
                    cx,
                ))
            })
            .when(consent.can_revoke(), |controls| {
                controls.child(self.room_button(
                    "Revoke & clear",
                    Action::Allow(panel, false),
                    false,
                    cx,
                ))
            });
        col()
            .gap_2()
            .child(controls)
            .when_some(
                apps.contents
                    .board
                    .as_ref()
                    .filter(|_| panel == Panel::Board),
                |app, board| app.child(self.room_board(board, cx)),
            )
            .when_some(
                apps.contents.list.as_ref().filter(|_| panel == Panel::List),
                |app, list| app.child(self.room_checklist(list, cx)),
            )
    }

    fn room_board(&self, board: &[u8; 256], cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let grid = col()
            .flex_none()
            .p_1()
            .gap(px(1.))
            .bg(rgb(t.border))
            .children(
                board
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .enumerate()
                    .map(|(y, pixels)| {
                        row()
                            .gap(px(1.))
                            .children(pixels.iter().enumerate().map(|(x, &color)| {
                                let color =
                                    COLORS.get(usize::from(color)).copied().unwrap_or(COLORS[0]);
                                let action = Action::Paint(x as u8, y as u8);
                                let pixel = self.tap(
                                    ("native-room-pixel", y * 16 + x),
                                    Choice::Room(action),
                                    cx,
                                );
                                self.room_control(pixel, action, cx)
                                    .size(px(9.))
                                    .flex_none()
                                    .rounded(px(0.))
                                    .bg(rgb(color))
                                    .when(
                                        self.rooms.keyboard == Some(Target::Button(action)),
                                        |pixel| {
                                            pixel.child(
                                                div()
                                                    .size_full()
                                                    .border_1()
                                                    .border_color(rgb(t.bg)),
                                            )
                                        },
                                    )
                            }))
                    }),
            );
        let palette = col().gap_1().child(tag("Palette", t.text)).children(
            COLORS
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .map(|(row_index, colors)| {
                    row()
                        .gap_1()
                        .children(colors.iter().enumerate().map(|(column, &color)| {
                            let index = row_index * 4 + column;
                            let selected = usize::from(self.rooms.apps.color) == index;
                            let action = Action::SelectColor(index as u8);
                            let swatch = self
                                .tap_plain(("native-room-color", index), Choice::Room(action), cx)
                                .size(px(19.))
                                .flex_none()
                                .p(px(2.))
                                .border_1()
                                .border_color(rgb(t.border))
                                .when(selected, |swatch| swatch.bg(rgb(t.accent)))
                                .child(div().size_full().bg(rgb(color)));
                            self.room_control(swatch, action, cx)
                        }))
                }),
        );
        col()
            .gap_2()
            .child(row().items_start().flex_wrap().gap_3().child(palette).child(grid))
            .child(self.panel_note("Tab between palette and board. Move with arrows, then press Enter or Space to select or paint. The first swatch erases."))
    }

    fn room_checklist(&self, list: &[Option<(String, bool)>], cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let empty = list.iter().all(Option::is_none);
        col()
            .gap_2()
            .child(self.panel_field(
                "New checklist item",
                Some("64 bytes max · 16 items per device"),
                &self.rooms.apps.label,
            ))
            .child(self.room_button("Add item", Action::AddItem, true, cx))
            .child(
                col()
                    .id("native-room-checklist")
                    .max_h(px(172.))
                    .overflow_y_scroll()
                    .track_scroll(&self.rooms.apps.list_scroll)
                    .p_2()
                    .gap_1()
                    .bg(rgb(t.bg))
                    .when(empty, |list| list.child(self.panel_note("No items yet.")))
                    .children(checklist_items(list).map(|(slot, (label, done))| {
                        row()
                            .id(("native-room-checklist-item", usize::from(slot)))
                            .gap_2()
                            .flex_none()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(tag(if *done { "Done" } else { "Open" }, t.secondary))
                                    .child(div().child(label.clone())),
                            )
                            .child(self.room_button(
                                if *done { "Reopen" } else { "Mark done" },
                                Action::ToggleItem(slot),
                                false,
                                cx,
                            ))
                            .child(self.room_button("Remove", Action::ClearItem(slot), false, cx))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Consent;

    #[test]
    fn peer_revoke_cancels_pending_allow() {
        let mut consent = Consent::Allowing;
        consent.observe(false);
        assert!(consent == Consent::Off);
        consent.observe(true);
        assert!(consent == Consent::Off);
    }
}
