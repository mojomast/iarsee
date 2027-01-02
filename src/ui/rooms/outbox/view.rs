use super::*;
use iarsee_delivery::lifecycle::Lifecycle;

fn body_text(body: &iarsee_delivery::Body) -> String {
    // Loaded::read validates every body before the panel becomes visible.
    String::from_utf8_lossy(body.as_bytes()).into_owned()
}

fn pending_label(submitted_through: u64, sequence: u64) -> String {
    let status = Lifecycle::pending(submitted_through, sequence);
    format!("Outgoing #{sequence} · {}", status.label())
}

fn exchange_selection(pending: usize, first: Option<u64>, send: bool) -> String {
    match (pending, first.filter(|_| send)) {
        (0, _) => "No outgoing text.".into(),
        (_, None) => format!("No outgoing text selected · {pending} still pending"),
        (1, Some(id)) => format!("Selected #{id} · Waiting for your approval"),
        (_, Some(id)) => format!(
            "Only #{id} selected · Waiting for your approval · Other pending: {}",
            pending - 1
        ),
    }
}

// Submission records intent before network I/O. Even a failed exchange can
// leave a delivered message here if the local receipt was never committed.
fn retry_hint(submitted_through: u64, sequence: u64, selected: bool) -> Option<&'static str> {
    Lifecycle::pending(submitted_through, sequence).retry_hint(selected)
}

fn draft_hint(has_text: bool, pending: usize) -> &'static str {
    if pending >= iarsee_delivery::MAX_PENDING {
        if has_text {
            "Unsaved · Outbox full. Keep a copy before clearing to exchange."
        } else {
            "Outbox full · Exchange the first message to make room"
        }
    } else if has_text {
        "Unsaved · Queue or clear before exchange. Closing discards it."
    } else {
        "Queue locally to keep it after closing"
    }
}

impl Iarsee {
    pub(in crate::ui::rooms) fn outbox_review_option(&self, op: Op, cx: &Context<Self>) -> Div {
        let (label, explanation) = if op == Op::Remember {
            (
                "Remember for this launch",
                "Optional: skip the offline comparison on future opens only when both fingerprints and the outbox ID match. Exchange still requires confirmation.",
            )
        } else {
            (
                "Forget comparison",
                "Remembered for this launch. Open shows local text immediately if both fingerprints and the outbox ID match. Every exchange still needs confirmation.",
            )
        };
        col()
            .flex_none()
            .gap_1()
            .child(self.panel_note(explanation))
            .child(self.room_button(label, Action::Outbox(op), false, cx))
    }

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
            .when(matches!(rooms.stage, Stage::Chat(_)), |p| p.child(note("Live chat and any app sharing stay active. Live messages stay separate from the outbox.")))
            .when(rooms.unread, |p| p.child(tag("UNREAD IN CURRENT CHAT", t.warning)))
            .when_some(screen.review_control(&rooms.identity.offline_review), |p, op| p.child(self.outbox_review_option(op, cx)));
        let devices = |b: &Binding| {
            self.original_devices(b)
                .child(tag("OUTBOX ID", t.secondary))
                .child(crate::native::display_pin(b.room))
        };
        let plan = |state: &Checkpoint, send: bool| {
            let first = state.pending.first().map(|m| m.sequence);
            col()
                .flex_none()
                .gap_1()
                .child(tag(
                    if send {
                        "NEXT EXCHANGE · SEND FIRST AND RECEIVE"
                    } else {
                        "NEXT EXCHANGE · RECEIVE ONLY"
                    },
                    if send { t.warning } else { t.accent },
                ))
                .child(self.panel_note(exchange_selection(state.pending.len(), first, send)))
        };
        let first = |state: &Checkpoint, send: bool| {
            state.pending.first().map(|item| {
                col()
                    .id("outbox-first")
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .bg(rgb(t.bg))
                    .child(self.panel_note(pending_label(state.submitted_through, item.sequence)))
                    .child(Label::new(body_text(&item.body)).selectable(true))
                    .when_some(
                        retry_hint(state.submitted_through, item.sequence, send),
                        |p, hint| p.child(note(hint).text_color(rgb(t.warning))),
                    )
            })
        };
        let summary = |state: &Checkpoint| {
            self.panel_note(format!(
                "{} pending · {} delivered to device · {} received (last 64 kept)",
                state.pending.len(),
                state.acknowledged_through,
                state.inbound_through
            ))
        };
        let history = |state: &Checkpoint, page: usize, queue: bool| {
            let items = state
                .pending
                .iter()
                .map(|m| (pending_label(state.submitted_through, m.sequence), &m.body))
                .chain(
                    state
                        .inbound_replay
                        .iter()
                        .rev()
                        .map(|m| (format!("Received #{}", m.sequence), &m.body)),
                );
            let count = pages(state);
            col().flex_none().gap_2()
                .child(summary(state))
                .child(note("Delivered means this device saved the peer’s acknowledgement. The text leaves the queue. There are no read receipts."))
                .when(count == 0, |p| p.child(note("No pending or received messages.")))
                .when(count > 0, |p| p.child(self.panel_note(format!("Pending first, then newest received · Page {} of {count}", page+1))))
                .child(row().flex_wrap().gap_2()
                    .when(queue, |r| r.child(button("Back to queue", History, false)))
                    .when(page > 0, |r| r.child(button("Previous page", Page(page-1), false)))
                    .when(page+1 < count, |r| r.child(button("Next page", Page(page+1), false))))
                .children(items.enumerate().skip(page*CHAT_PAGE).take(CHAT_PAGE).map(|(i,(label,body))| {
                    col().id(("outbox-entry",i)).gap_1().p_2().flex_none().bg(rgb(t.bg))
                        .child(self.panel_note(label))
                        .child(Label::new(body_text(body)).selectable(true))
                }))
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
                .child(note("Check both fingerprints and the outbox ID against your records. The saved peer may differ from your current chat. Opening reads local text only."))
                .child(button("Details match · Open offline", Reveal, true)),
            State::Preview(state, page) => panel
                .child(tag("OFFLINE REVIEW · READ ONLY", t.secondary))
                .child(devices(&state.binding))
                .when(!rooms.binding.is_some_and(|live| live.peer_pin == state.binding.peer_pin), |p| {
                    p.child(note("These saved messages belong to a different peer.").text_color(rgb(t.warning)))
                })
                .child(history(state, *page, false)),
            State::Changed(state, page) => panel
                .child(devices(&state.binding))
                .when_some(rooms.unconfirmed_save.as_ref(), |p, write| {
                    if write.binding == state.binding {
                        p.child(note("Unconfirmed local text · Copy it before forgetting if needed. Clipboard history may retain it."))
                            .child(Label::new(write.text.to_string()).selectable(true))
                    } else {
                        p.child(note("The unconfirmed text belongs to another outbox. It stays hidden here. Forgetting permanently discards that in-memory copy."))
                    }
                })
                .child(history(state, *page, false))
                .child(button("Forget unsaved copy", ForgetWrite, false)),
            State::RetryWrite(write) => panel
                .child(devices(&write.binding))
                .child(note("Retry checks the original save and writes only if the outbox is unchanged. It sends nothing. Closing keeps this copy in memory for this launch. Forgetting it cannot undo a completed save."))
                .child(Label::new(write.text.to_string()).selectable(true))
                .child(button("Retry local save", RetryWrite, true))
                .child(button("Forget unsaved copy", ForgetWrite, false)),
            State::Ready(loaded) => {
                let state = &loaded.state;
                let has_draft = !rooms.name.read(cx).value().is_empty();
                if let Some(page) = loaded.page {
                    return panel
                        .when(has_draft, |p| p.child(note("Unsaved draft · Choose Back to queue to review it. Closing discards it.").text_color(rgb(t.warning))))
                        .child(plan(state, loaded.send))
                        .child(history(state, page, true));
                }
                panel
                    .child(summary(state))
                    .child(self.panel_field("Draft", Some(draft_hint(has_draft, state.pending.len())), &rooms.name))
                    .child(button("Queue locally", QueueText, false))
                    .child(plan(state, loaded.send))
                    .children(first(state, loaded.send))
                    .when(!state.pending.is_empty(), |p| p
                        .child(button(if loaded.send { "Switch to receive only" } else { "Include first message" }, Toggle, false)))
                    .child(note("Both devices must be online. One hosts and one joins. Review the address, device and outgoing text before connecting."))
                    .child(row().gap_2().flex_wrap()
                        .child(button("Host exchange", Host, true))
                        .child(button("Join exchange", Join, false))
                        .when(loaded.send && !state.pending.is_empty(), |r| r.child(button("Review manual host retries…", PlanHost, false)))
                        .when(pages(state)>0, |r| r.child(button("Review messages", History, false))))
                    .child(button("Delete local outbox…", Delete, false))
            }
            State::Plan(loaded) => panel
                .child(tag("OPTIONAL · MANUAL HOST RETRIES", t.warning))
                .child(devices(&loaded.state.binding))
                .children(first(&loaded.state, true))
                .child(note("Allow up to six attempts in ten minutes for this message only. Preparation counts as an attempt. Each connection needs your confirmation and a fresh invitation. Closing cancels permission."))
                .child(note("Ask the other device to choose Join exchange, leave it receive-only and share its device card. A lost receipt can mean the message already arrived."))
                .child(self.panel_field("Your LAN IPv4 address", Some("No port"), &rooms.ip))
                .child(self.panel_field("Guest device card", None, &rooms.card))
                .child(button("Allow retries · Prepare without connecting", AllowRetry, false)),
            State::Scheduled(plan) => {
                let panel = panel
                    .child(tag("MANUAL HOST RETRIES · SEND FIRST AND RECEIVE", t.warning))
                    .child(self.panel_note(format!("Message #{} · Attempt {} of 6 · Ten-minute limit", plan.sequence, plan.number)))
                    .child(devices(&plan.binding))
                    .child(self.panel_note(format!("Your LAN address: {}", plan.ip)))
                    .child(Label::new(plan.text.to_string()).selectable(true));
                match &plan.phase {
                    HostPhase::Waiting { due, .. } => panel
                        .child(note("Delivery unconfirmed. The message may already have arrived. Only the same message can be retried."))
                        .when(!*due, |p| p.child(note("Waiting before another attempt. No connection will start automatically.")))
                        .when(*due, |p| p.child(button("Prepare another attempt", PrepareAgain, false))),
                    HostPhase::Attempt(job) if job.confirm.is_some() => panel
                        .when(plan.number > 1, |p| p.child(note("Previous delivery is unconfirmed. This sends the same message again.")))
                        .child(note("Check both fingerprints, the address and text before this attempt expires. Confirmation opens a temporary LAN listener, shares your address and accepts up to one incoming message."))
                        .child(button("Confirm · Host, send and receive", ConfirmHost(plan.number), true)),
                    HostPhase::Attempt(job) if job.observation.is_none() => panel
                        .child(note("Checking the original outbox. No connection has started.")),
                    HostPhase::Attempt(job) => panel
                        .child(note("Hosting or checking receipts. Cancelling cannot recall a message."))
                        .when_some(job.available_code(), |p, code| p
                            .child(self.panel_note(inspect_invite(code).unwrap_or_else(|error| error)))
                            .child(note("Share this fresh invitation privately. It expires in 120 seconds and may remain in clipboard history."))
                            .child(button("Copy exchange invitation", CopyInvitation, true))),
                }
            }
            State::Link(link) => {
                let panel = panel.child(plan(&link.reviewed, link.send));
                if let Some((_, description)) = &link.endpoint {
                    return panel
                        .child(devices(&link.reviewed.binding))
                        .child(self.panel_note(description.clone()))
                        .child(note("Confirm the address and fingerprints separately. This shares your LAN address and accepts up to one message into protected storage."))
                        .when(link.send, |p| p.children(first(&link.reviewed, link.send)))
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
            State::Job(job) if job.work == Work::Storage => panel
                .child(note("Working with protected storage… Stopping the wait ignores the result. A write or deletion may still finish.")),
            State::Job(job) => panel
                .child(note(if job.work == Work::SendFirst {
                    "Connecting to send one message and receive over direct TLS. Delivery requires a device receipt. Cancelling cannot recall a message."
                } else {
                    "Receive only · Connecting over direct TLS. Cancelling cannot undo a saved message."
                }))
                .when_some(job.code.as_deref(), |p, code| p
                    .child(tag("YOUR HOST ENDPOINT AND FINGERPRINT", t.accent))
                    .child(self.panel_note(inspect_invite(code).unwrap_or_else(|error| error)))
                    .child(note("Share this one-use invitation privately. It reveals your LAN address and expires in 120 seconds. Clipboard history may keep a copy."))
                    .child(button("Copy exchange invitation", CopyInvitation, true))),
            State::ForgetCopy => panel
                .child(note("Forget the unconfirmed message held in memory? If the save failed, this could be the only copy. Reopen the original outbox to check it first if possible.").text_color(rgb(t.warning)))
                .child(note("A pending save can still finish. Forgetting removes the recovery copy only. It leaves the encrypted outbox and its key unchanged."))
                .child(button("Forget unsaved copy", ForgetWrite, false)),
            State::Delete(binding, ..) => panel
                .child(devices(binding))
                .child(note("Permanently delete this outbox, its key and all local pending and received messages? Your peer and backups may retain copies. To start again, both people need a new setup code in a live room.").text_color(rgb(t.warning)))
                .child(button("Permanently delete local outbox", ConfirmDelete, false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{draft_hint, exchange_selection, pending_label, retry_hint};
    use iarsee_delivery::MAX_PENDING;

    #[test]
    fn receive_only_leaves_every_pending_message_out() {
        assert_eq!(exchange_selection(0, None, false), "No outgoing text.");
        let plan = exchange_selection(3, Some(42), false);
        assert!(plan.contains("No outgoing text selected"));
        assert!(plan.contains("3 still pending"));
        assert!(!plan.contains('#'));
    }

    #[test]
    fn selection_requires_approval_and_excludes_the_rest() {
        let only = exchange_selection(1, Some(42), true);
        assert!(only.contains("Selected #42"));
        assert!(only.contains("Waiting for your approval"));
        assert!(!only.contains("Other pending"));
        let several = exchange_selection(3, Some(42), true);
        assert!(several.contains("Only #42 selected"));
        assert!(several.contains("Other pending: 2"));
        assert!(several.contains("Waiting for your approval"));
    }

    #[test]
    fn retry_guidance_follows_submission_and_selection() {
        for selected in [false, true] {
            assert_eq!(retry_hint(4, 5, selected), None);
        }
        let pending = retry_hint(5, 5, false).unwrap();
        assert!(pending.contains("Include first message"));
        assert!(pending.contains("retyping creates a new message"));
        let retry = retry_hint(5, 5, true).unwrap();
        assert!(retry.contains("before confirming"));
        assert!(retry.contains("receipt wasn’t saved"));
        assert!(!retry.contains("Include first message"));
    }

    #[test]
    fn draft_status_uses_only_presence_and_capacity() {
        assert!(!draft_hint(false, 0).contains("Unsaved"));
        assert!(draft_hint(true, MAX_PENDING - 1).contains("Closing discards it"));
        assert!(draft_hint(false, MAX_PENDING).contains("Outbox full"));
        let full = draft_hint(true, MAX_PENDING);
        assert!(full.contains("Unsaved"));
        assert!(!full.contains("Queue locally"));
    }

    #[test]
    fn a_submission_attempt_is_never_a_receipt() {
        assert_eq!(pending_label(4, 5), "Outgoing #5 · Queued locally");
        let attempted = pending_label(5, 5);
        assert!(attempted.contains("May have arrived"));
        assert!(attempted.contains("Delivery unconfirmed"));
        assert!(!attempted.contains("failed"));
        assert!(!attempted.contains("Delivered"));
    }
}
