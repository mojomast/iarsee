use super::*;

fn body_text(body: &iarsee_delivery::Body) -> String {
    // Loaded::read validates every body before the panel becomes visible.
    String::from_utf8_lossy(body.as_bytes()).into_owned()
}

fn pending_label(state: &Checkpoint, sequence: u64) -> String {
    if sequence <= state.submitted_through {
        format!("Outgoing #{sequence} · Delivery unconfirmed · May have arrived")
    } else {
        format!("Outgoing #{sequence} · Queued locally")
    }
}

impl Iarsee {
    pub(in crate::ui::rooms) fn outbox_panel(
        &self,
        panel: Div,
        screen: &Screen,
        cx: &Context<Self>,
    ) -> Div {
        use Op::*;
        let rooms = &self.rooms;
        let t = &self.ws.theme;
        let note = |text: &'static str| self.panel_note(text);
        let button = |text, op, primary| self.room_button(text, Action::Outbox(op), primary, cx);
        let panel = panel.child(tag("PROTECTED OUTBOX · TWO DEVICES", t.accent))
            .when(matches!(rooms.stage, Stage::Chat(_)), |p| p.child(note("Live chat and any app sharing are still active. Outbox setup does not save live messages.")));
        let devices = |b: &Binding| {
            self.original_devices(b)
                .child(tag("OUTBOX ID", t.secondary))
                .child(crate::native::display_pin(b.room))
        };
        let first = |state: &Checkpoint| {
            state.pending.first().map(|item| {
                col()
                    .id("outbox-first")
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .bg(rgb(t.bg))
                    .child(self.panel_note(pending_label(state, item.sequence)))
                    .child(Label::new(body_text(&item.body)).selectable(true))
            })
        };
        match &screen.0 {
            State::Setup(_) => panel
                .child(note("Both people need saved devices. One person generates a code and shares it privately. The other pastes it below while this chat is open."))
                .child(button("Generate setup code", Generate, true))
                .child(self.panel_field("Code from the other device", Some("Masked · current chat only"), &rooms.invite))
                .child(button("Review received code", Import, false)),
            State::Create(binding, code) => panel
                .child(devices(binding))
                .when(code.is_some(), |p| p
                    .child(note("Copy the code before saving. It contains identifiers and may remain in clipboard history. Send it through a private channel."))
                    .child(button("Copy setup code", CopyCode, false)))
                .child(note("Compare both fingerprints and the full outbox ID together. Each person must confirm. One encrypted outbox per profile holds up to 64 pending and the latest 64 received messages."))
                .child(button("All match · Create local outbox", Create, true)),
            State::Review(binding) => panel
                .child(devices(binding))
                .child(note("Verify both devices and the outbox ID. Opening shows local text without contacting the other device."))
                .child(button("Details match · Open offline", Reveal, true)),
            State::RetryWrite(write) => panel
                .child(note("Retry the same save to avoid a duplicate. Closing discards this unsaved view. Check the queue before entering the text again."))
                .child(Label::new(write.text.to_string()).selectable(true))
                .child(button("Retry local save", RetryWrite, true)),
            State::Ready(loaded) => {
                let state = &loaded.state;
                if let Some(page) = loaded.page {
                    let items = state.pending.iter()
                        .map(|m| (pending_label(state, m.sequence), &m.body))
                        .chain(state.inbound_replay.iter().rev().map(|m| (format!("Received #{}",m.sequence), &m.body)));
                    return panel
                        .child(self.panel_note(format!("Pending first, then newest received · Page {} of {}", page+1, loaded.pages())))
                        .child(row().gap_2()
                            .child(button("Back to queue", History, false))
                            .when(page > 0, |r| r.child(button("Previous page", Page(page-1), false)))
                            .when(page+1 < loaded.pages(), |r| r.child(button("Next page", Page(page+1), false))))
                        .children(items.enumerate().skip(page*CHAT_PAGE).take(CHAT_PAGE).map(|(i,(label,body))| {
                            col().id(("outbox-entry",i)).gap_1().p_2().flex_none().bg(rgb(t.bg))
                                .child(self.panel_note(label))
                                .child(Label::new(body_text(body)).selectable(true))
                        }));
                }
                panel
                    .child(self.panel_note(format!("{} pending · {} acknowledged by peer device · {} received (last 64 kept)",
                        state.pending.len(), state.acknowledged_through, state.inbound_through)))
                    .child(self.panel_field("New outgoing message", Some("Unqueued text is lost on close"), &rooms.name))
                    .child(button("Queue locally", QueueText, false))
                    .children(first(state))
                    .when(!state.pending.is_empty(), |p| p
                        .child(note(if loaded.send { "Next exchange: send the first message and receive." } else { "Next exchange: receive only." }))
                        .child(button(if loaded.send { "Switch to receive only" } else { "Include first message" }, Toggle, false)))
                    .child(note("Both devices must be online. One hosts and one joins. Review the address, device and outgoing text before connecting."))
                    .child(row().gap_2().flex_wrap()
                        .child(button("Host exchange", Host, true))
                        .child(button("Join exchange", Join, false))
                        .when(loaded.pages()>0, |r| r.child(button("Review messages", History, false))))
                    .child(button("Delete local outbox…", Delete, false))
            }
            State::Link(link) => {
                if let Some((_, description)) = &link.endpoint {
                    return panel
                        .child(devices(&link.reviewed.binding))
                        .child(self.panel_note(description.clone()))
                        .child(note("Confirm the address and fingerprints separately. This shares your LAN address and accepts up to one message into protected storage."))
                        .when(link.send, |p| p.children(first(&link.reviewed)))
                        .child(button(if link.send { "Confirm · Send first and receive" } else { "Confirm · Receive only" }, Connect, true));
                }
                if link.host {
                    panel
                        .child(note("Ask the other person to choose Join exchange and share their device card. Confirmation opens a temporary LAN listener."))
                        .child(self.panel_field("Your LAN IPv4 address", Some("No port"), &rooms.ip))
                        .child(self.panel_field("Guest device card", None, &rooms.card))
                        .child(button("Review guest and exchange", Review, true))
                } else {
                    panel
                        .child(self.panel_note(rooms.service.fingerprint()))
                        .child(button("Copy my device card", CopyCard, false))
                        .child(self.panel_field("Fresh invitation from host", Some("Masked · expires in 120 seconds"), &rooms.invite))
                        .child(button("Review host and exchange", Review, true))
                }
            }
            State::Job(job) if !job.network => panel
                .child(note("Working with protected storage… Stopping the wait ignores the result. A write or deletion may still finish.")),
            State::Job(job) => panel
                .child(note("Exchanging over direct TLS… Cancelling cannot recall a message or undo a committed change."))
                .when(job.code.is_some(), |p| p
                    .child(self.panel_note(rooms.service.fingerprint()))
                    .child(note("Share this one-use invitation privately. It reveals your LAN address and expires in 120 seconds. Clipboard history may keep a copy."))
                    .child(button("Copy exchange invitation", CopyInvitation, true))),
            State::Delete(binding, _) => panel
                .child(devices(binding))
                .child(note("Permanently delete this outbox, its key and all local pending and received messages? Your peer and backups may retain copies. To start again, both people need a new setup code in a live room.").text_color(rgb(t.warning)))
                .child(button("Permanently delete local outbox", ConfirmDelete, false)),
        }
    }
}
