use super::*;

impl Iarsee {
    pub(in crate::ui) fn room_panel(&self, cx: &Context<Self>) -> Div {
        let rooms = &self.rooms;
        let t = &self.ws.theme;
        let button =
            |label, action, primary| self.panel_action(label, Choice::Room(action), primary, cx);
        let callout = || col().gap_1().p_3().bg(rgb(t.bg));
        let note = |text: &'static str| self.panel_note(text);
        let panel = col().flex_none().gap_3().children(
            rooms
                .status
                .as_ref()
                .map(|status| self.panel_note(status.clone()).text_color(rgb(t.secondary))),
        );
        match &rooms.stage {
            Stage::Home => panel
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
                        .child(note("Room identity is separate from Contacts. Messages and shared app contents are never saved."))
                        .child(match rooms.identity.busy() {
                            Some(progress) => note(progress),
                            None => row()
                                .flex_wrap()
                                .gap_2()
                                .child(button("Save identity", Action::SaveIdentity, false))
                                .child(button("Restore identity", Action::RestoreIdentity, false)),
                        }),
                ),
            Stage::Create => panel
                .child(note("Ask your guest to share their public device card from Join room. You’ll review their fingerprint before opening a listener."))
                .child(self.panel_field("Your display name", Some("Shared with your guest"), &rooms.name))
                .child(self.panel_field("Your LAN IPv4 address", Some("Enter manually; no port"), &rooms.ip))
                .child(self.panel_field("Guest’s public device card", Some("Paste the entire card"), &rooms.card))
                .child(button("Review guest fingerprint", Action::ReviewGuest, true)),
            Stage::Join => panel
                .child(
                    callout()
                        .child(tag("YOUR DEVICE FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Send the public card to your host. Read your full fingerprint to them over a separate trusted channel."))
                        .child(button("Copy public device card", Action::CopyCard, false)),
                )
                .child(self.panel_field("Your display name", Some("Shared with your host"), &rooms.name))
                .child(self.panel_field("Private invitation from host", Some("Masked"), &rooms.invite))
                .child(button("Preview invitation", Action::ReviewHost, true)),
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
                .child(note("Waiting for the verified guest. Send the invitation privately. Clipboard history can retain a copy."))
                .child(button("Copy invitation", Action::CopyInvite, true)),
            Stage::Connecting => panel.child(note("Connecting to the verified host…")),
            Stage::Chat(peer) => panel
                .child(tag(format!("Connected to {peer}"), t.accent))
                .child(self.room_tabs(cx))
                .child(match rooms.apps.tab {
                    Some(app) => self.room_app(app, cx),
                    None => self.room_chat(peer, cx),
                }),
        }
    }

    fn room_chat(&self, peer: &str, cx: &Context<Self>) -> Div {
        let rooms = &self.rooms;
        let t = &self.ws.theme;
        col()
            .gap_2()
            .child(
                col()
                    .id("native-room-messages")
                    .flex_none()
                    .h(px(178.))
                    .overflow_y_scroll()
                    .bg(rgb(t.bg))
                    .p_2()
                    .gap_2()
                    .when(rooms.lines.is_empty(), |messages| {
                        messages.child(
                            self.panel_note(
                                "No messages yet. Chat is cleared when this room ends.",
                            ),
                        )
                    })
                    .children(rooms.lines.iter().rev().map(|line| {
                        let (sender, detail) = match &line.source {
                            LineSource::Peer => (peer, None),
                            LineSource::Local { delivery, .. } => (
                                "You",
                                Some(match delivery {
                                    Delivery::Queued => "Queued",
                                    Delivery::Sent => "Sent",
                                    Delivery::Delivered => "Delivered to device",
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
                    })),
            )
            .child(self.panel_field(
                "Message",
                Some("Newest first · Enter to send"),
                &rooms.message,
            ))
            .child(self.panel_action("Send", Choice::Room(Action::Send), true, cx))
    }

    pub(in crate::ui) fn room_footer(&self, cx: &Context<Self>) -> AnyElement {
        let (label, action) = match self.rooms.stage {
            Stage::Home => {
                return self
                    .panel_note("Direct LAN · Two devices")
                    .into_any_element();
            }
            Stage::Chat(_) => ("Leave room", Action::Leave),
            _ => ("Cancel setup", Action::Cancel),
        };
        self.panel_action(label, Choice::Room(action), false, cx)
            .into_any_element()
    }

    pub(in crate::ui) fn room_close_label(&self) -> &'static str {
        match self.rooms.stage {
            Stage::Chat(_) => "Leave room",
            Stage::Home => "Close",
            _ => "Cancel setup",
        }
    }
}
