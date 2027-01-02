use super::*;

#[derive(Clone, Copy)]
enum ChatCopy {
    Saved,
    Previous,
    Live,
    Disconnected,
}

impl Iarsee {
    pub(in crate::ui) fn room_panel(&self, cx: &Context<Self>) -> Div {
        let rooms = &self.rooms;
        rooms.inline_controls.clear();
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
                .child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(button(
                            "Copy selected template",
                            Action::CopyTemplate,
                            false,
                        ))
                        .child(button(
                            "Review preset from clipboard",
                            Action::ReviewTemplate,
                            false,
                        )),
                )
                .child(row().flex_wrap().gap_1().children(PRESETS.map(|p| {
                    button(
                        p.name(),
                        Action::Preset(p),
                        rooms.custom.template().is_none() && rooms.preset == p,
                    )
                })))
                .child(button(
                    if rooms.custom.template().is_some() {
                        "Custom workspace selected"
                    } else {
                        "Use Workspace Manager layout"
                    },
                    Action::WorkspaceOptions,
                    rooms.workspace_open,
                ))
                .when(rooms.workspace_open, |panel| {
                    panel.child(self.custom_workspace_panel(cx))
                })
                .when(
                    rooms.custom.template().is_none() && rooms.preset == BundledTemplate::Friends,
                    |panel| {
                        panel.child(note("Start in Chat. Use Checklist later to plan together."))
                    },
                )
        };
        let restore_hint = || note("Saved device? Cancel setup and restore it in LAN Rooms first.");
        let retry = rooms.retry_peer.is_some();
        let panel = col().flex_none().gap_3().children(
            rooms
                .status
                .as_ref()
                .map(|status| self.panel_note(status.clone()).text_color(rgb(t.secondary))),
        ).when(retry, |panel| panel
            .child(tag("RECONNECT · SAME TWO DEVICES", t.accent))
            .child(note("Compare fingerprints again. A fresh chat starts with no app access. The interrupted chat and draft stay read-only; nothing is resent."))
            .when(rooms.previous.is_some(), |panel| panel.child(note("Reconnecting replaces the chat and draft currently under Previous chat.").text_color(rgb(t.warning)))));
        if rooms.groups.visible() {
            return panel.child(self.group_panel(cx));
        }
        if rooms.mailbox.visible() {
            return panel.child(self.mailbox_panel(cx));
        }
        if let Some(screen) = &rooms.outbox {
            return self.outbox_panel(panel, screen, cx);
        }
        if let Some(review) = &rooms.layout_review {
            return self.personal_layout_panel(panel, review, cx);
        }
        if let Some(review) = &rooms.chat_review {
            let kind = if matches!(rooms.stage, Stage::Chat(_)) {
                ChatCopy::Live
            } else {
                ChatCopy::Disconnected
            };
            return panel
                .child(tag("CURRENT CHAT · READ ONLY", t.accent))
                .when(
                    matches!(rooms.sharing(), Sharing::Active | Sharing::Pending),
                    |panel| {
                        panel.child(
                            note("App sharing is still active or awaiting approval.")
                                .text_color(rgb(t.warning)),
                        )
                    },
                )
                .child(self.chat_copy(&review.lines, review.page, kind, cx))
                .when(rooms.unread, |panel| {
                    panel.child(
                        note("New messages arrived. Go back to chat and choose Show unread.")
                            .text_color(rgb(t.warning)),
                    )
                });
        }
        if let Some((previous, page)) = rooms.previous_view() {
            return panel
                .child(tag("PREVIOUS CHAT · READ ONLY", t.accent))
                .when(matches!(rooms.sharing(), Sharing::Active | Sharing::Pending), |panel| {
                    panel.child(note("App sharing in the current chat is still active or awaiting approval.").text_color(rgb(t.warning)))
                })
                .child(note(if matches!(rooms.stage, Stage::Chat(_)) {
                    "Your new chat is still connected. Leaving clears both chats."
                } else {
                    "You are disconnected. Discarding the room clears both chats."
                }))
                .when(!previous.draft.is_empty(), |panel| {
                    panel.child(
                        callout().id("previous-draft").max_h(px(128.)).overflow_y_scroll()
                            .child(tag("UNSENT DRAFT", t.secondary))
                            .child(Label::new(previous.draft.to_string()).selectable(true)),
                    )
                })
                .child(self.chat_copy(&previous.lines, page, ChatCopy::Previous, cx))
                .when(rooms.unread, |panel| panel.child(tag("UNREAD IN CURRENT CHAT", t.warning)));
        }
        match &rooms.stage {
            Stage::Home if rooms.identity.recovery.is_some() && rooms.identity.busy().is_none() => {
                let review = rooms.identity.recovery.as_ref().unwrap();
                let (binding, label, action) = match review {
                    Recovery::Review(Slot::Draft, b) => (b, "Fingerprints match · Show draft", Action::RevealCopy),
                    Recovery::Review(Slot::Chat, b) => (b, "Fingerprints match · Show chat", Action::RevealCopy),
                    Recovery::Visible(b, ..) => (b, "Delete saved copy…", Action::DeleteCopy),
                    Recovery::ConfirmDelete(b, _) => (b, "Permanently delete saved copy", Action::ConfirmDeleteCopy),
                };
                panel
                    .child(self.original_devices(binding))
                    .child(match review {
                        Recovery::Review(..) => note("Compare both full fingerprints. This opens a local copy without reconnecting or sending anything."),
                        Recovery::Visible(_, Content::Draft(text), _) => callout()
                            .child(Label::new(text.to_string()).selectable(true))
                            .child(note("Copying text may leave it in clipboard history.")),
                        Recovery::Visible(_, Content::Chat(lines), page) => self.chat_copy(lines, *page, ChatCopy::Saved, cx),
                        Recovery::ConfirmDelete(_, content) => note(match content {
                            Content::Draft(_) => "Delete this local draft and its vault key? This cannot be undone. Backups may retain copies.",
                            Content::Chat(_) => "Delete the entire saved chat and its vault key? This cannot be undone. Backups may retain copies.",
                        }).text_color(rgb(t.warning)),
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
                        .child(note("Chat with one other device on your LAN over direct, mutually authenticated TLS. Live chat stays in memory unless you save a copy."))
                )
                .child(note("Start on the guest device: open Join room and send its public device card to the host. Use a trusted channel outside the room to compare fingerprints."))
                .when(rooms.identity.busy().is_none(), |panel| panel.child(
                    row()
                        .gap_2()
                        .child(button("Create room", Action::Create, true))
                        .child(button("Join room", Action::Join, false)),
                ))
                .when(rooms.identity.busy().is_none() && rooms.identity.background_notice().is_none(), |panel| {
                    panel.child(row().flex_wrap().gap_2()
                        .child(button("Group rooms", Action::Groups(groups::Op::Open), false))
                        .child(button("Mailbox", Action::Mailbox(mailbox::Op::Open), false)))
                })
                .child(
                    callout()
                        .child(tag("CURRENT DEVICE FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Save stores this device key locally. Restore it manually after restarting. You can use a temporary device if storage is unavailable."))
                        .child(note("Room identity is separate from Contacts. Save or restore it to use encrypted copies and a protected outbox. Apps stay in memory."))
                        .when(rooms.identity.busy().is_none() && rooms.identity.background_notice().is_none(), |device| device.child(
                            row()
                                .flex_wrap()
                                .gap_2()
                                .child(button("Save identity", Action::SaveIdentity, false))
                                .child(button("Restore identity", Action::RestoreIdentity, false)),
                        )),
                )
                .when(rooms.identity.saved(&rooms.service) && rooms.identity.busy().is_none() && rooms.identity.background_notice().is_none(), |panel| panel.child(
                    callout()
                        .child(tag("OFFLINE REVIEW · THIS DEVICE", t.accent))
                        .child(note("Check the original devices before opening a saved draft or chat. Each is a separate, read-only copy."))
                        .child(row().flex_wrap().gap_2()
                            .child(button("Recover draft", Action::Recover(Slot::Draft), false))
                            .child(button("Review saved chat", Action::Recover(Slot::Chat), false)))
                        .child(note("One protected outbox per profile. Set it up in live chat, then open it here to review, queue or exchange text. Exchanges start in receive-only mode."))
                        .child(button("Open protected outbox", Action::Outbox(outbox::Op::Open), false))
                        .when(rooms.identity.offline_review.remembered().is_some(), |p| p.child(self.outbox_review_option(outbox::Op::Forget, cx)))
                        .child(note("Review your saved starting view and read-only window positions on this device."))
                        .child(button("Personal layout", Action::Layout(personal::Op::Open), false))
                        .when(rooms.preferred_view.is_some(), |p| p.child(button("Reset this launch only", Action::Layout(personal::Op::Reset), false)))
                        .child(self.studio_history_panel(cx))
                ))
                .when(rooms.can_forget_copy(), |p| p
                    .child(note("Save unconfirmed. Reopen the original outbox to check the message before typing it again."))
                    .child(button("Forget in-memory copy…", Action::Outbox(outbox::Op::ReviewForget), false))),
            Stage::Template { suggestion, .. } => panel
                .child(tag("LOCAL TEMPLATE · REVIEW", t.accent))
                .child(self.panel_note(format!("{} → {}", rooms.preset.name(), suggestion.name())))
                .child(note(match suggestion {
                    BundledTemplate::Classic => "Start in Chat.",
                    BundledTemplate::Friends => "Start in Chat with a suggestion to use Checklist.",
                    BundledTemplate::CreativeStudio => "Start on the Pixel Board tab. Checklist is available separately.",
                    BundledTemplate::Developer => "Start on the Checklist tab.",
                }))
                .child(note("Only the starting view changes for this setup. Your theme, windows and saved layout stay as they are. No room opens or connects. Each app still needs both approvals."))
                .child(button("Use for this setup", Action::UseTemplate(*suggestion), true)),
            Stage::Create => panel
                .when(!retry, |panel| panel.child(templates())
                    .child(note("Ask your guest to share their public device card from Join room. You’ll review their fingerprint before opening a listener."))
                    .child(restore_hint()))
                .when(retry, |panel| panel.child(note("Ask the other person to choose Join again and send you their device card.")))
                .child(self.panel_field("Your display name", Some("Shared with your guest"), &rooms.name))
                .child(self.panel_field("Your LAN IPv4 address", Some("Enter manually; no port"), &rooms.ip))
                .child(self.panel_field("Guest’s public device card", Some("Paste the entire card"), &rooms.card))
                .when(retry, |panel| panel.child(button("Cancel reconnect", Action::Cancel, false))),
            Stage::Join => panel
                .when(!retry, |panel| panel.child(templates()).child(restore_hint()))
                .when(retry, |panel| panel.child(note("Ask the other person to choose Host again and create a fresh invitation.")))
                .child(
                    callout()
                        .child(tag("YOUR DEVICE FINGERPRINT", t.accent))
                        .child(div().child(rooms.service.fingerprint()))
                        .child(note("Send the public card to your host. Read your full fingerprint to them over a separate trusted channel."))
                        .child(button("Copy public device card", Action::CopyCard, false)),
                )
                .child(self.panel_field("Your display name", Some("Shared with your host"), &rooms.name))
                .child(self.panel_field("Private invitation from host", Some("Masked · expires after 120 seconds"), &rooms.invite))
                .when(retry, |panel| panel.child(button("Cancel reconnect", Action::Cancel, false))),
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
            Stage::Waiting(invite) => panel
                .child(
                    callout()
                        .child(tag("YOUR HOST ENDPOINT AND FINGERPRINT", t.accent))
                        .child(div().child(inspect_invite(invite).unwrap_or_else(|error| error)))
                        .child(note("Compare the address, port and full fingerprint with your guest over a separate trusted channel.")),
                )
                .child(note("Waiting for the verified guest. The invitation expires after 120 seconds. Share it privately; clipboard history can retain a copy."))
                .child(button("Copy invitation", Action::CopyInvite, true)),
            Stage::Connecting => panel.child(note("Connecting to the verified host…")),
            Stage::Chat(peer) => panel
                .child(tag(format!("{}  /  Direct TLS  ·  {peer}",if rooms.custom.template().is_some() {"Custom"} else {rooms.preset.name()}), t.accent).truncate())
                .when(rooms.can_review_chat(), |panel| panel.child(self.review_chat_button(cx)))
                .child(note("Hiding closes read-only windows while chat and app sharing continue. Return with /rooms. Leaving clears live chat and the composer. Saved copies stay on this device."))
                .child(self.room_tabs(cx)
                    .child(button(match rooms.studio.as_ref().map(|s| s.phase) {
                        Some(iarsee_native::studio::Phase::Review) => "Studio · Review offer",
                        Some(iarsee_native::studio::Phase::Active) => "Studio · Live",
                        Some(iarsee_native::studio::Phase::Offered) => "Studio · Waiting",
                        Some(_) => "Studio · Recovery",
                        None => "Live Studio",
                    }, Action::LiveStudio, rooms.studio_open))
                    .child(button(if rooms.suggestion.is_some() { "Workspace · Review" } else { "Workspace" }, Action::WorkspaceOptions, rooms.workspace_open)))
                .when(rooms.studio_open, |panel| panel.child(self.room_studio_panel(cx)).child(self.studio_history_panel(cx)))
                .when(rooms.workspace_open, |panel| panel.child(self.custom_workspace_panel(cx)))
                .child(match rooms.apps.tab {
                    Some(app) => self.room_app(app, cx),
                    None => self.room_chat(peer, cx),
                }),
            Stage::Disconnected { reviewing: true, .. } => {
                panel.child(tag("UNCONFIRMED MESSAGES", t.warning))
                    .children(rooms.binding.as_ref().map(|binding| self.original_devices(binding)))
                    .child(note("These messages may already have arrived. Sending them again could create duplicates. No messages will be retried automatically."))
                    .child(note("Newest first · Unconfirmed messages stay in the retained chat. Copying text may leave it in clipboard history."))
                    .children(rooms.lines.iter().enumerate().rev().filter_map(|(index, line)| {
                        let delivery = line.unconfirmed()?;
                        Some(callout().id(("unconfirmed-message", index)).child(note(delivery.label(true)))
                            .child(Label::new(line.text.clone()).selectable(true)))
                    }))
            }
            Stage::Disconnected { peer, reason, .. } => {
                let draft = rooms.message.read(cx).value();
                panel
                    .child(tag(format!("Disconnected from {peer}"), t.warning))
                    .when(rooms.can_review_chat(), |panel| panel.child(self.review_chat_button(cx)))
                    .child(self.panel_note(reason.to_string()))
                    .child(note("Your draft and up to 128 chat lines stay in memory until discarded. Unconfirmed messages take priority and may already have arrived."))
                    .when(rooms.can_review_unconfirmed(), |panel| panel.child(button("Review unconfirmed messages", Action::ReviewUnconfirmed, false)))
                    .when_some(rooms.previous.as_ref(), |panel, previous| panel.child(self.previous_chat_button(previous, cx)))
                    .when(rooms.can_retry(), |panel| panel
                        .child(self.panel_note(format!("Both devices need reconnect controls. Otherwise, save what you need and pair afresh. Reconnect within 10 minutes with a new invitation. Attempts left on this device: {}. Cancelled connections count.", rooms.service.retry_attempts_left())))
                        .child(row().gap_2()
                            .child(button("Host again", Action::HostAgain, true))
                            .child(button("Join again", Action::JoinAgain, false))))
                    .when(matches!(reason, EndReason::Interrupted) && !rooms.can_retry(), |panel| panel
                        .child(note("Reconnect is no longer available. Save any copies you need before discarding this chat and pairing again.")))
                    .child(self.room_messages(peer, true))
                    .child(self.studio_history_panel(cx))
                    .when(rooms.identity.saved(&rooms.service), |panel| panel
                        .child(self.copy_buttons(cx))
                        .child(self.review_outbox_button(cx))
                        .when(rooms.identity.offline_review.remembered().is_some(), |p| p.child(self.outbox_review_option(outbox::Op::Forget, cx))))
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

    pub(super) fn original_devices(&self, binding: &Binding) -> Div {
        let t = &self.ws.theme;
        col()
            .flex_none()
            .gap_1()
            .p_3()
            .bg(rgb(t.bg))
            .child(tag("YOUR DEVICE", t.accent))
            .child(crate::native::display_pin(binding.local_pin))
            .child(tag("ORIGINAL PEER", t.accent))
            .child(crate::native::display_pin(binding.peer_pin))
    }

    fn review_chat_button(&self, cx: &Context<Self>) -> Div {
        let unread = self.rooms.unread;
        let expired = unread
            && !self
                .rooms
                .lines
                .iter()
                .any(|line| matches!(line.source, LineSource::Peer));
        row()
            .flex_wrap()
            .gap_2()
            .child(self.room_button(
                if unread && !expired {
                    "Show unread"
                } else {
                    "Review chat"
                },
                Action::ReviewChat,
                unread,
                cx,
            ))
            .child(self.panel_note(if expired {
                "Unread text is no longer in the retained chat. Review clears the marker."
            } else if unread {
                "Open a read-only review and clear this chat’s unread marker."
            } else {
                "Read up to 128 retained messages by page."
            }))
    }

    fn previous_chat_button(&self, previous: &PreviousChat, cx: &Context<Self>) -> Stateful<Div> {
        self.room_button(
            if previous.unread {
                "Previous chat · Unread"
            } else {
                "Previous chat"
            },
            Action::PreviousChat,
            false,
            cx,
        )
    }

    fn chat_copy(&self, lines: &[Line], page: usize, kind: ChatCopy, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let pages = lines.len().div_ceil(CHAT_PAGE).max(1);
        let title = match kind {
            ChatCopy::Saved => "Saved chat",
            ChatCopy::Previous => "Interrupted chat",
            ChatCopy::Live => "Connected · Snapshot",
            ChatCopy::Disconnected => "Disconnected · Snapshot",
        };
        col().flex_none().gap_2()
            .child(self.panel_note(format!("{title} · {} messages · Newest first · Page {} of {pages}", lines.len(), page + 1)))
            .child(self.panel_note("← Newer · → Older · Page Up and Page Down scroll within a page."))
            .child(self.panel_note(if matches!(kind, ChatCopy::Live) {
                "Chat continues. Go back to see new messages and receipts. Copying text may leave it in clipboard history."
            } else {
                "Receipts here won’t update. Unconfirmed messages may have arrived. Copying text may leave it in clipboard history."
            }))
            .child(row().gap_2()
                .when(page > 0, |row| row.child(self.room_button("Newer", Action::ChatPage(page - 1), false, cx)))
                .when(page + 1 < pages, |row| row.child(self.room_button("Older", Action::ChatPage(page + 1), false, cx))))
            .children(lines.iter().enumerate().rev().skip(page * CHAT_PAGE).take(CHAT_PAGE).map(|(index, line)| {
                let label = match line.source {
                    Source::Peer => "Peer",
                    Source::LocalDelivered => "You · Delivered to device",
                    Source::LocalUnconfirmed if matches!(kind, ChatCopy::Live) => "You · Sent · Awaiting device receipt",
                    Source::LocalQueued if matches!(kind, ChatCopy::Live) => "You · Queued or sending · Submission unconfirmed",
                    Source::LocalUnconfirmed => "You · Sent · Delivery unconfirmed",
                    Source::LocalQueued => "You · Submission unconfirmed",
                };
                col().id(("saved-chat-line", index)).flex_none().p_2().gap_1().bg(rgb(t.bg))
                    .child(tag(label, t.secondary))
                    .child(Label::new(line.text.to_string()).selectable(true))
            }))
    }

    fn room_chat(&self, peer: &str, cx: &Context<Self>) -> Div {
        col()
            .gap_2()
            .when(self.rooms.preset == BundledTemplate::Friends, |panel| {
                panel.child(self.panel_note("Planning together? Open Checklist to share tasks once both devices approve."))
            })
            .when_some(self.rooms.previous.as_ref(), |panel, previous| {
                panel.child(self.previous_chat_button(previous, cx))
            })
            .child(self.room_messages(peer, false))
            .child(self.panel_field(
                "Live draft",
                Some("Newest first · Enter sends to this chat"),
                &self.rooms.message,
            ))
            .child(row().gap_2()
                .child(self.room_button("Send", Action::Send, true, cx).flex_none())
                .child(self.panel_note("Sending uses the live connection. Delivered means the other device acknowledged the message. No read receipts.").flex_1().min_w_0()))
            .when(self.rooms.identity.saved(&self.rooms.service), |panel| {
                panel.child(self.copy_buttons(cx))
                    .child(row().flex_wrap().gap_2()
                        .child(self.room_button(
                            "Set up protected outbox",
                            Action::Outbox(outbox::Op::Setup),
                            false,
                            cx,
                        ))
                        .child(self.review_outbox_button(cx)))
                    .when(self.rooms.identity.offline_review.remembered().is_some(), |p| p.child(self.outbox_review_option(outbox::Op::Forget, cx)))
            })
    }

    fn review_outbox_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        self.room_button(
            "Review outbox offline",
            Action::Outbox(outbox::Op::Open),
            false,
            cx,
        )
    }

    fn copy_buttons(&self, cx: &Context<Self>) -> Div {
        let active = self.rooms.identity.active_copy();
        let draft = if active == Some(Slot::Draft) {
            "Saving draft…"
        } else {
            "Save encrypted draft copy"
        };
        let chat = if active == Some(Slot::Chat) {
            "Saving chat…"
        } else {
            "Save encrypted chat copy"
        };
        col().flex_none().gap_1()
            .child(self.panel_note("Save up to 128 chat lines from both sides. Drafts are saved separately. Neither copy enters the protected outbox."))
            .child(row().flex_wrap().gap_2()
                .child(self.room_button(draft, Action::SaveDraft, false, cx))
                .child(self.room_button(chat, Action::SaveChat, false, cx)))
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
                    LineSource::Local { delivery, .. } => {
                        ("You", Some(delivery.label(disconnected)))
                    }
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
        if self.rooms.groups.visible() || self.rooms.mailbox.visible() {
            return self
                .room_button("Back to LAN rooms", Action::Cancel, false, cx)
                .into_any_element();
        }
        if let Some(screen) = &self.rooms.outbox {
            return self
                .room_button(
                    screen.cancel_label(!matches!(self.rooms.stage, Stage::Home)),
                    Action::Cancel,
                    false,
                    cx,
                )
                .into_any_element();
        }
        if self.rooms.chat_review.is_some() || self.rooms.previous_view().is_some() {
            return self
                .room_button("Back to current chat", Action::Cancel, false, cx)
                .into_any_element();
        }
        let (label, action) = match self.rooms.stage {
            Stage::Home if self.rooms.identity.busy().is_some() => ("Stop waiting", Action::Cancel),
            Stage::Home if let Some(review) = &self.rooms.layout_review => {
                (review.cancel_label(), Action::Cancel)
            }
            Stage::Home if self.rooms.identity.recovery.is_some() => {
                ("Back to rooms", Action::Cancel)
            }
            Stage::Home => {
                return self
                    .panel_note("Direct LAN · Two devices")
                    .into_any_element();
            }
            Stage::Template { .. } => ("Keep current view", Action::Cancel),
            Stage::Create => ("Review guest fingerprint", Action::ReviewGuest),
            Stage::Join => ("Preview invitation", Action::ReviewHost),
            Stage::Chat(_) => ("Leave room", Action::Leave),
            Stage::Disconnected {
                reviewing: true, ..
            } => ("Back to chat", Action::Cancel),
            Stage::Disconnected { .. } => ("Discard live chat & draft", Action::Discard),
            _ if self.rooms.retry_peer.is_some() => ("Cancel reconnect", Action::Cancel),
            _ => ("Cancel setup", Action::Cancel),
        };
        let primary = matches!(action, Action::ReviewGuest | Action::ReviewHost);
        self.room_button(label, action, primary, cx)
            .into_any_element()
    }

    pub(in crate::ui) fn room_close_label(&self) -> &'static str {
        if self.rooms.outbox.is_some() {
            return if matches!(
                self.rooms.stage,
                Stage::Chat(_) | Stage::Disconnected { .. }
            ) {
                "Hide room"
            } else {
                "Close outbox"
            };
        }
        match self.rooms.stage {
            Stage::Chat(_) | Stage::Disconnected { .. } => "Hide room",
            Stage::Home if self.rooms.identity.busy().is_some() => "Stop waiting & close",
            Stage::Home => "Close",
            _ if self.rooms.retry_peer.is_some() => "Cancel reconnect",
            _ => "Cancel setup",
        }
    }
}
