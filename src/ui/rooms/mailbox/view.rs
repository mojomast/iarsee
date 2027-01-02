use super::super::*;
use super::{Choice, Op, Screen, adapter::*};

fn operation(call: Call) -> String {
    match call {
        Call::Put(id) => {
            format!("Submit sealed message #{id} once. Service storage leaves it pending.")
        }
        Call::RetrySameWire(id) => format!(
            "Retry #{id} once using the original sealed bytes. The first submission may have succeeded."
        ),
        Call::PeekAndAccept => {
            "Fetch one head and try to save it locally. Acknowledgement requires separate approval."
                .into()
        }
        Call::RecoverHead(id) => format!(
            "Fetch the current head and check it against the saved receipt for #{id}. No new decryption or acknowledgement."
        ),
        Call::SendAck(id) => {
            format!("Acknowledge saved message #{id} once. This can remove the service copy.")
        }
    }
}

fn label(choice: Choice) -> &'static str {
    use Choice::*;
    match choice {
        Setup => "Review first setup",
        Resume => "Reopen protected mailbox",
        Verify => "All fingerprints match · Continue",
        Check => "Check local result",
        Stop => "Cancel request",
        Paste => "Preview clipboard message",
        Queue => "Seal and queue locally",
        Plan(Call::Put(_)) => "Review submission",
        Plan(Call::RetrySameWire(_)) => "Review retry",
        Plan(Call::PeekAndAccept) => "Review receive",
        Plan(Call::RecoverHead(_)) => "Review recovery",
        Plan(Call::SendAck(_)) => "Review acknowledgement",
        Run => "Contact endpoint once",
        Older(1) => "Review oldest receipt",
        Older(2) => "Review oldest two",
        Older(_) => "Review oldest three",
        Remove => "Remove reviewed local copies",
        Back => "Go back without changes",
    }
}

impl Iarsee {
    pub(in crate::ui::rooms) fn mailbox_panel(&self, cx: &Context<Self>) -> Div {
        let m = &self.rooms.mailbox;
        let t = &self.ws.theme;
        let note = |text: &'static str| self.panel_note(text);
        let record = |r: &Record| {
            col()
                .flex_none()
                .gap_1()
                .p_2()
                .bg(rgb(t.bg))
                .child(self.panel_note(format!("Received here · #{}", r.id)))
                .child(format!("{:?}", r.body.as_str()))
        };
        let mut panel = col().flex_none().gap_3()
            .child(tag("PROTECTED MAILBOX · OPTIONAL", t.accent))
            .child(note("Separate from LAN chat and the outbox. Every network request needs your approval. Queued and pending messages have no delivery confirmation."));
        let owner = self.rooms.identity.saved_owner(&self.rooms.service);
        if m.host.is_none() {
            panel = panel.child(note("Mailbox backend unavailable. No endpoint is attached. Setup and recovery require a persistent endpoint and a saved device."));
        } else if owner.is_none() || owner != m.owner || self.rooms.identity.busy().is_some() {
            panel = panel.child(note(
                "Close this panel and finish saving or restoring the original device first.",
            ));
        } else {
            if let Some(message) = m.notice {
                panel = panel.child(note(message).text_color(rgb(t.warning)));
            }
            if let Some(scope) = match m.screen {
                Screen::Compare(scope, _) => Some(scope),
                _ => m.snapshot.as_ref().map(|s| s.scope),
            } {
                let r = scope.route;
                let role = if r.local == Role::Sender {
                    "Sender"
                } else {
                    "Recipient"
                };
                panel = panel.child(
                    self.panel_note(format!("Local role: {role} · Endpoint: {}", r.address)),
                );
                for (name, pin) in [
                    ("SERVICE TLS", r.service),
                    ("SENDER TLS", r.sender_tls),
                    ("SENDER MLS", r.sender_mls),
                    ("RECIPIENT TLS", r.recipient_tls),
                    ("RECIPIENT MLS", r.recipient_mls),
                ] {
                    panel = panel.child(
                        col()
                            .flex_none()
                            .gap_1()
                            .child(tag(name, t.secondary))
                            .child(crate::native::display_pin(pin)),
                    );
                }
            }
            panel = match &m.screen {
                Screen::Closed | Screen::Recover => panel,
                Screen::Start => panel.child(note("Use a locally provisioned route. After restart, reopen the existing store and compare identities again. Setup creates a new store only.")),
                Screen::Compare(_,setup) => panel
                    .child(note("Check the exact address and every fingerprint through an independent trusted channel. Stop if any detail differs."))
                    .child(note(if *setup { "Continuing opts in and creates protected local storage." } else { "Continuing opens existing private records locally. Interrupted requests stay paused." })),
                Screen::Waiting(_) => panel.child(note("Request in progress · Checking the result only reads the local reply. Cancellation cannot undo a completed write or request.")),
                Screen::Draft(body) => panel.child(tag("UNSAVED · LOCAL PREVIEW",t.warning))
                    .child(format!("{:?}",body.as_str()))
                    .child(note("The clipboard still holds your text. Queuing uses local storage only.")),
                Screen::Network(call) => panel.child(tag("ONE NETWORK REQUEST",t.warning))
                    .child(self.panel_note(operation(*call)))
                    .child(note("Requires a fresh invitation for this endpoint. The service can observe activity, timing and size.")),
                Screen::Removal(review) => panel.child(tag("REMOVE OLDER LOCAL RECEIPTS", t.warning))
                    .child(note("Review each ID and message. Removal loses these local copies and keeps the newest receipt for recovery. Service copies are unchanged. Secure erasure is not guaranteed."))
                    .children(review.selected.iter().map(record)),
                Screen::Manage => {
                    let s = m.snapshot.as_ref().expect("managed snapshot");
                    panel = panel.child(self.panel_note(format!("Local wire bytes: {} / {BYTES}", s.bytes)));
                    match &s.contents {
                        Contents::Send(None) => panel.child(note("No local message queued. Preview only text intended for this recipient. Clipboard history may retain a copy.")),
                        Contents::Send(Some((id,status))) => panel.child(self.panel_note(format!("Outgoing #{id} · {}",match status {
                            Outgoing::Queued => "Queued locally · Awaiting submission",
                            Outgoing::Pending => "Pending at service · Recipient acceptance unknown",
                            Outgoing::Uncertain => "Submission uncertain · Retry only the original sealed message",
                        }))),
                        Contents::Inbox(rows,state) => panel
                            .child(self.panel_note(format!("Received locally: {} / {ITEMS} · Newest receipt retained",rows.len())))
                            .child(self.panel_note(match state {
                                Receive::Ready if rows.len() == ITEMS || s.bytes == BYTES => "Full · Review older receipts to free local space.".to_owned(),
                                Receive::Ready => "Ready for a manual receive.".to_owned(),
                                Receive::Interrupted(id) => format!("Receive #{id} interrupted · Check recovery before continuing."),
                                Receive::AckPending(id) => format!("Saved #{id} · Acknowledgement pending."),
                                Receive::AckUncertain(id) => format!("Saved #{id} · Acknowledgement uncertain. Check the service head first."),
                                Receive::NeedsNewSession => "Session unavailable. Arrange new verified provisioning.".to_owned(),
                            }))
                            .children(rows.iter().map(record)),
                    }
                }
            };
            panel = panel.child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .children(m.choices().into_iter().map(|c| {
                        self.room_button(
                            label(c),
                            Action::Mailbox(Op::Choose(m.generation, c)),
                            false,
                            cx,
                        )
                    })),
            );
        }
        panel.child(self.room_button("Close mailbox", Action::Cancel, false, cx))
    }
}
