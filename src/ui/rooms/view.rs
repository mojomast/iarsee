use super::*;

impl Iarsee {
    pub(in crate::ui) fn room_panel(&self, cx: &Context<Self>) -> Div {
        let rooms = &self.rooms;
        let t = &self.ws.theme;
        let button = |label, action, primary| self.room_button(label, action, primary, cx);
        let callout = || col().gap_1().p_3().bg(rgb(t.bg));
        let note = |text: &'static str| self.panel_note(text);
        let templates = || {
            col()
                .flex_none()
                .gap_1()
                .child(note(
                    "Your starting view · apps still require both approvals",
                ))
                .child(row().flex_wrap().gap_1().children(
                    PRESETS.map(|p| button(p.name(), Action::Preset(p), rooms.preset == p)),
                ))
        };
        let restore_hint = || note("Saved device? Cancel setup and restore it in LAN Rooms first.");
        let panel = col().flex_none().gap_3().children(
            rooms
                .status
                .as_ref()
                .map(|status| self.panel_note(status.clone()).text_color(rgb(t.secondary))),
        );
        match &rooms.stage {
            Stage::Home if rooms.identity.recovery.is_some() && rooms.identity.busy().is_none() => {
                let review = rooms.identity.recovery.as_ref().unwrap();
                let (binding, label, action) = match review {
                    Recovery::Review(b) => (b, "Fingerprints match · Show draft", Action::RevealDraft),
                    Recovery::Visible(b, _) => (b, "Delete saved copy…", Action::DeleteDraft),
                    Recovery::ConfirmDelete(b, _) => (b, "Permanently delete saved copy", Action::ConfirmDeleteDraft),
                };
                panel
                    .child(callout()
                        .child(tag("YOUR DEVICE", t.accent))
                        .child(crate::native::display_pin(binding.local_pin))
                        .child(tag("ORIGINAL PEER", t.accent))
                        .child(crate::native::display_pin(binding.peer_pin)))
                    .child(match review {
                        Recovery::Review(_) => note("Compare both full fingerprints. This opens a local copy without reconnecting or sending anything."),
                        Recovery::Visible(_, text) => callout()
                            .child(Label::new(text.to_string()).selectable(true))
                            .child(note("Copying text may leave it in clipboard history.")),
                        Recovery::ConfirmDelete(..) => note("Delete this local draft and its vault key? This cannot be undone. Backups may retain copies.").text_color(rgb(t.warning)),
                    })
                    .child(button(label, action, false))
            }
            Stage::Home => panel
                .children(rooms.identity.busy().or_else(|| rooms.identity.background_notice()).map(|message| {
                    note(message).text_color(rgb(t.warning))
                }))
                .child(
                    callout()
                        .child(self.display("Private LAN room", t.accent, 17.))
                        .child(note("Chat with one other device on your LAN over direct, mutually authenticated TLS. The room and its messages stay in memory for this session."))
                )
                .child(note("Start on the guest device: open Join room and send its public device card to the host. Use a trusted channel outside the room to compare fingerprints."))
                .when(rooms.identity.busy().is_none(), |panel| panel.child(
                    row()
                        .gap_2()
                        .child(button("Create room", Action::Create, true))
                        .child(button("Join room", Action::Join, false)),
                ))
                .child(
                    callout()
                        .child(tag("CURRENT DEVICE FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Save stores this device key locally. Restore it manually after restarting. You can use a temporary device if storage is unavailable."))
                        .child(note("Room identity is separate from Contacts. Save or restore it to keep one encrypted draft on this device. Chat history and apps stay in memory."))
                        .when(rooms.identity.busy().is_none() && rooms.identity.background_notice().is_none(), |device| device.child(
                            row()
                                .flex_wrap()
                                .gap_2()
                                .child(button("Save identity", Action::SaveIdentity, false))
                                .child(button("Restore identity", Action::RestoreIdentity, false))
                                .when(rooms.identity.saved(&rooms.service), |row| row.child(button("Recover draft", Action::RecoverDraft, false))),
                        )),
                ),
            Stage::Create => panel
                .child(templates())
                .child(note("Ask your guest to share their public device card from Join room. You’ll review their fingerprint before opening a listener."))
                .child(restore_hint())
                .child(self.panel_field("Your display name", Some("Shared with your guest"), &rooms.name))
                .child(self.panel_field("Your LAN IPv4 address", Some("Enter manually; no port"), &rooms.ip))
                .child(self.panel_field("Guest’s public device card", Some("Paste the entire card"), &rooms.card)),
            Stage::Join => panel
                .child(templates())
                .child(restore_hint())
                .child(
                    callout()
                        .child(tag("YOUR DEVICE FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Send the public card to your host. Read your full fingerprint to them over a separate trusted channel."))
                        .child(button("Copy public device card", Action::CopyCard, false)),
                )
                .child(self.panel_field("Your display name", Some("Shared with your host"), &rooms.name))
                .child(self.panel_field("Private invitation from host", Some("Masked · expires after 120 seconds"), &rooms.invite)),
            Stage::ReviewGuest {
                ip, fingerprint, ..
            } => panel
                .child(
                    callout()
                        .child(tag("GUEST FINGERPRINT", t.accent))
                        .child(div().child(fingerprint.clone()))
                        .child(self.panel_note(format!("Your LAN address: {ip}"))),
                )
                .child(note("Compare the full fingerprint with your guest in person or over a separate trusted channel. If it differs, cancel the setup."))
                .child(note("Creating the invitation starts a listener for this guest. The invitation reveals your LAN address."))
                .child(
                    row()
                        .gap_2()
                        .child(button("Edit details", Action::Edit, false))
                        .child(button("Fingerprint matches · Create invitation", Action::ConfirmGuest, true)),
                ),
            Stage::ReviewHost { preview, .. } => panel
                .child(
                    callout()
                        .child(tag("HOST ENDPOINT AND FINGERPRINT", t.accent))
                        .child(div().child(preview.clone())),
                )
                .child(note("Check the LAN address and compare the full fingerprint with your host in person or over a separate trusted channel. If they differ, cancel the setup."))
                .child(note("Joining makes a direct connection that shares your LAN IP and display name with the host."))
                .child(
                    row()
                        .gap_2()
                        .child(button("Edit details", Action::Edit, false))
                        .child(button("Fingerprint matches · Join room", Action::ConfirmHost, true)),
                ),
            Stage::StartingHost => panel.child(note("Opening the LAN listener…")),
            Stage::Waiting(_) => panel
                .child(
                    callout()
                        .child(tag("YOUR HOST FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Read this full fingerprint to your guest over a separate trusted channel.")),
                )
                .child(note("Waiting for the verified guest. The invitation expires after 120 seconds. Share it privately; clipboard history can retain a copy."))
                .child(button("Copy invitation", Action::CopyInvite, true)),
            Stage::Connecting => panel.child(note("Connecting to the verified host…")),
            Stage::Chat(peer) => panel
                .child(tag(format!("{}  /  Direct TLS  ·  {peer}",rooms.preset.name()), t.accent).truncate())
                .child(note("Hiding keeps chat and app sharing open. Return with /rooms. Leaving clears the live chat and composer. Saved draft copies stay on this device."))
                .child(self.room_tabs(cx))
                .child(match rooms.apps.tab {
                    Some(app) => self.room_app(app, cx),
                    None => self.room_chat(peer, cx),
                }),
            Stage::Disconnected { peer, reason } => {
                let draft = rooms.message.read(cx).value();
                panel
                    .child(tag(format!("Disconnected from {peer}"), t.warning))
                    .when(!reason.is_empty(), |panel| panel.child(self.panel_note(reason.clone())))
                    .child(note("The final chat and draft are held in RAM until you discard them. Unconfirmed messages may or may not have arrived."))
                    .child(self.room_messages(peer, true))
                    .when(rooms.identity.saved(&rooms.service), |panel| panel.child(self.draft_button(cx)))
                    .when(!draft.is_empty(), |panel| {
                        panel.child(
                            col()
                                .gap_1()
                                .child(tag("Unsent draft", t.text))
                                .child(
                                    col()
                                        .id("native-room-disconnected-draft")
                                        .max_h(px(64.))
                                        .overflow_y_scroll()
                                        .bg(rgb(t.bg))
                                        .p_2()
                                        .child(draft.to_string()),
                                ),
                        )
                    })
            }
        }
    }

    fn room_chat(&self, peer: &str, cx: &Context<Self>) -> Div {
        col()
            .gap_2()
            .child(self.room_messages(peer, false))
            .child(self.panel_field(
                "Message",
                Some("Newest first · Enter to send"),
                &self.rooms.message,
            ))
            .child(
                row()
                    .gap_2()
                    .child(self.room_button("Send", Action::Send, true, cx))
                    .when(self.rooms.identity.saved(&self.rooms.service), |row| {
                        row.child(self.draft_button(cx))
                    }),
            )
    }

    fn draft_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = if self.rooms.identity.busy().is_some() {
            "Saving draft…"
        } else {
            "Save encrypted draft copy"
        };
        self.room_button(label, Action::SaveDraft, false, cx)
    }

    fn room_messages(&self, peer: &str, disconnected: bool) -> Stateful<Div> {
        let rooms = &self.rooms;
        let t = &self.ws.theme;
        col()
            .id("native-room-messages")
            .flex_none()
            .h(px(178.))
            .overflow_y_scroll()
            .bg(rgb(t.bg))
            .p_2()
            .gap_2()
            .when(rooms.lines.is_empty(), |messages| {
                messages.child(self.panel_note("No messages."))
            })
            .children(rooms.lines.iter().rev().map(|line| {
                let (sender, detail) = match &line.source {
                    LineSource::Peer => (peer, None),
                    LineSource::Local { delivery, .. } => (
                        "You",
                        Some(match (delivery, disconnected) {
                            (Delivery::Delivered, _) => "Delivered to device",
                            (_, true) => "Delivery unconfirmed",
                            (Delivery::Queued, false) => "Queued",
                            (Delivery::Sent, false) => "Sent",
                        }),
                    ),
                };
                col()
                    .flex_none()
                    .gap_1()
                    .child(
                        row()
                            .justify_between()
                            .gap_2()
                            .child(tag(sender.to_owned(), t.secondary).truncate())
                            .children(detail.map(|text| self.panel_note(text))),
                    )
                    .child(div().child(line.text.clone()))
            }))
    }

    pub(in crate::ui) fn room_footer(&self, cx: &Context<Self>) -> AnyElement {
        let (label, action) = match self.rooms.stage {
            Stage::Home if self.rooms.identity.busy().is_some() => ("Stop waiting", Action::Cancel),
            Stage::Home if self.rooms.identity.recovery.is_some() => {
                ("Back to rooms", Action::Cancel)
            }
            Stage::Home => {
                return self
                    .panel_note("Direct LAN · Two devices")
                    .into_any_element();
            }
            Stage::Create => ("Review guest fingerprint", Action::ReviewGuest),
            Stage::Join => ("Preview invitation", Action::ReviewHost),
            Stage::Chat(_) => ("Leave room", Action::Leave),
            Stage::Disconnected { .. } => ("Discard live chat & draft", Action::Discard),
            _ => ("Cancel setup", Action::Cancel),
        };
        let primary = matches!(action, Action::ReviewGuest | Action::ReviewHost);
        self.room_button(label, action, primary, cx)
            .into_any_element()
    }

    pub(in crate::ui) fn room_close_label(&self) -> &'static str {
        match self.rooms.stage {
            Stage::Chat(_) | Stage::Disconnected { .. } => "Hide room",
            Stage::Home if self.rooms.identity.busy().is_some() => "Stop waiting & close",
            Stage::Home => "Close",
            _ => "Cancel setup",
        }
    }
}
