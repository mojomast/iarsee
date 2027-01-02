use super::super::*;
use super::{
    Choice, Op, Screen,
    adapter::{Call, Change, Contents, ITEMS, Outgoing, Receive, Record, Role},
    handoff, worker,
};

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
        Select(Role::Sender) => "Set up as sender",
        Select(Role::Recipient) => "Set up as recipient",
        Create => "Create this local endpoint",
        LocalCard => "Exchange public endpoints",
        OpenLocal => "Open paired profile",
        CopyCard => "Copy my public endpoint",
        PastePeer => "Paste peer endpoint",
        CopyRegistration => "Both endpoints verified · Copy registration",
        PasteService => "Paste service card",
        Pair => "I verified every identity · Save pairing",
        PasteInvite => "Paste fresh invitation",
        PastePackage => "Paste recipient package",
        CopyPackage => "Copy public package",
        Setup => "Review first setup",
        Resume => "Reopen protected mailbox",
        Verify => "All fingerprints match · Continue",
        Check => "Check local result",
        Stop => "Cancel request",
        Paste => "Preview clipboard message",
        Queue => "Seal and queue locally",
        Publish => "Prepare public package locally",
        ReviewChange => "Review next delivery",
        ConfirmChange => "I independently verified this change · Apply",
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
        if owner.is_none() || owner != m.owner || self.rooms.identity.busy().is_some() {
            panel = panel.child(note(
                "Close this panel and finish saving or restoring the original device first.",
            ));
        } else {
            if let Some(message) = m.notice {
                panel = panel.child(note(message).text_color(rgb(t.warning)));
            }
            if let Some(r) = match &m.screen {
                Screen::Compare(scope, _) => Some(scope.route),
                Screen::Exchange(public) => public.route(m.owner.expect("visible owner")),
                _ => m.snapshot.as_ref().map(|s| s.scope.route),
            } {
                let role = if r.local == Role::Sender {
                    "Sender"
                } else {
                    "Recipient"
                };
                panel = panel.child(self.panel_note(format!(
                    "Mailbox role: {role} · Loopback only · Fresh port per invitation"
                )));
                for (name, pin) in [
                    ("SAVED DESKTOP OWNER", r.desktop),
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
            if let Some(package) = &m.package {
                panel=panel.child(self.panel_note(format!("One-time public package · Delivery #{} · SHA-256",package.id)))
                    .child(crate::native::display_pin(worker::hash(&package.bytes)))
                    .child(note("Compare this ID and package fingerprint with the other device before use. Never reuse a spent package."));
            }
            panel = match &m.screen {
                Screen::Closed | Screen::Recover => panel,
                Screen::Start if m.host.is_none() => panel
                    .child(tag("LOCAL SETUP",t.accent))
                    .child(note("Choose one role for this saved device. Create an endpoint once, exchange public codes with your peer and verify the operator’s service card."))
                    .child(note("Already created yours? Exchange public endpoints to continue setup, or open your paired profile.")),
                Screen::Start => panel.child(note("First setup binds an existing unbound profile. After restart, reopen the protected mailbox and compare identities again.")),
                Screen::Create(role)=>panel.child(tag("CREATE A SEPARATE MAILBOX IDENTITY",t.warning))
                    .child(note(match role {
                        Role::Sender=>"Sender · Seal messages for one verified recipient. Public label: Mailbox sender.",
                        Role::Recipient=>"Recipient · Prepare one-time packages and receive from one verified sender. Public label: Mailbox recipient.",
                    }))
                    .child(note("Creation writes protected local keys and storage for this saved desktop owner. It cannot replace an existing profile."))
                    .child(crate::native::display_pin(m.owner.expect("visible owner"))),
                Screen::Local(_)=>panel.child(note("Local operation in progress. Check the result to continue. Stopping cannot undo a completed write.")),
                Screen::Exchange(public)=>{
                    let mut p=panel.child(tag("PUBLIC ENDPOINT EXCHANGE",t.accent))
                        .child(note("Share your public code with the other device. Paste theirs and independently compare both TLS and MLS fingerprints before sharing registration with the operator."));
                    if public.service.is_none(){
                        for (who,binding) in [("THIS ENDPOINT",Some(&public.local)),("PEER",public.peer.as_ref())]{
                            if let Some(b)=binding && let (Some(tls),Some(mls))=(handoff::tls(&b.card),handoff::mls(b)) {
                                p=p.child(tag(who,t.secondary)).child(self.panel_note(format!("{:?} · TLS",b.role)))
                                    .child(crate::native::display_pin(tls)).child(tag("MLS",t.secondary)).child(crate::native::display_pin(mls));
                            }
                        }
                    }
                    p.child(note("Paste the operator’s public service card. Check every fingerprint with its owner before saving. No invitation or private key belongs here."))
                }
                Screen::Compare(_,setup) => panel
                    .child(note("Compare every fingerprint through an independent trusted channel. The desktop owner and mailbox TLS identity use separate credentials. Stop on any difference."))
                    .child(note(if *setup { "Continuing opts in and saves this route in the unbound profile." } else { "Continuing opens existing private records locally. Interrupted requests stay paused." })),
                Screen::Waiting(_) => panel.child(note("Request in progress · Checking the result only reads the local reply. Cancellation cannot undo a completed write or request.")),
                Screen::Draft(body) => panel.child(tag("UNSAVED · LOCAL PREVIEW",t.warning))
                    .child(format!("{:?}",body.as_str()))
                    .child(note("The clipboard still holds your text. Queuing uses local storage only.")),
                Screen::Network(call) => panel.child(tag("ONE NETWORK REQUEST",t.warning))
                    .child(self.panel_note(operation(*call)))
                    .child(note("Paste a new invitation for this request only. Clipboard history may retain it. The service can observe activity, timing and size."))
                    .when_some(m.invitation.as_ref(),|p,i|p.child(self.panel_note(format!("Verified invitation pins · Loopback address {}",i.address)))),
                Screen::Transition(e) => {
                    let mut review = panel.child(tag("PERMANENT LOCAL CHANGE", t.warning))
                        .child(note(match e.change {
                            Change::Retire => "Retire this sealed message permanently. This loses the retry even if submission was uncertain.",
                            Change::Rotate => "Keep this receipt and create a new one-time package. Prepare its public copy separately.",
                            Change::Replace => "Abandon this interrupted opening without receipt or acknowledgement. Replace the locked package.",
                        }))
                        .child(self.panel_note(format!("Delivery #{} · SHA-256",e.delivery.0)))
                        .child(crate::native::display_pin(e.delivery.1));
                    if let Some(reference) = e.publication {
                        review = review.child(tag("USED PACKAGE REFERENCE",t.secondary))
                            .child(crate::native::display_pin(reference));
                    }
                    review.child(note("Independently verify both endpoints, service, delivery evidence and intended change. An empty service queue cannot establish delivery."))
                }
                Screen::Removal(review) => panel.child(tag("REMOVE OLDER LOCAL RECEIPTS", t.warning))
                    .child(note("Review each ID and message. Removal loses these local copies and keeps the newest receipt for recovery. Service copies are unchanged. Secure erasure is not guaranteed."))
                    .children(review.selected.iter().map(record)),
                Screen::Manage => {
                    let s = m.snapshot.as_ref().expect("managed snapshot");
                    panel = panel.child(self.panel_note(format!("Replay floor: {} · New deliveries require a higher ID.", s.floor)));
                    match &s.contents {
                        Contents::Send(None) => panel.child(note("Paste the recipient’s public package first. Then copy and preview only the message you intend to queue. Clipboard history may retain a copy.")),
                        Contents::Send(Some((id,status))) => panel.child(self.panel_note(format!("Outgoing #{id} · {}",match status {
                            Outgoing::Queued => "Queued locally · Awaiting submission",
                            Outgoing::Pending => "Pending at service · Recipient acceptance unknown",
                            Outgoing::Uncertain => "Submission uncertain · Retry only the original sealed message",
                        }))),
                        Contents::Inbox(rows,state) => panel
                            .child(self.panel_note(format!("Received locally: {} / {ITEMS} · Newest receipt retained",rows.len())))
                            .child(self.panel_note(match state {
                                Receive::Unpublished => "Prepare a one-time public package locally for independent transfer.".to_owned(),
                                Receive::Ready => "Package available · Prepare a local copy for transfer or review a receive.".to_owned(),
                                Receive::Interrupted(id) => format!("Opening #{id} interrupted · Never retry or acknowledge this opening. Review replacement separately."),
                                Receive::AckPending(id) => format!("Exact service head matched #{id} · Approve the ACK separately within 90 seconds or reopen."),
                                Receive::AckUncertain(id) => format!("Saved #{id} · Check the service head before acknowledgement."),
                                Receive::Acknowledged => "Service acknowledged the request. Local receipt retained.".to_owned(),
                                Receive::NoHead => "Service head empty · No acknowledgement sent.".to_owned(),
                            }))
                            .when(rows.len()==ITEMS,|p|p.child(note("Full · Review older receipts before preparing another delivery.")))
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
