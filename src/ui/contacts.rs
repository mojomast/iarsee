//! The peer UI never routes input through the IRC composer or the workspace.
use super::*;
use crate::peers::social::{Book, LocalBook};
use crate::peers::{Invitation, OfferId, PeerEvent, PeerEvents, PeerService, invitation_peer};
use std::{collections::VecDeque, path::PathBuf};

mod apps;
mod transfers;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Chat,
    Files,
    Apps,
}

impl Page {
    pub(super) fn command(cmd: &str) -> Option<Self> {
        match cmd {
            "/peerapps" => Some(Self::Apps),
            "/transfers" => Some(Self::Files),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    CopyKey,
    Invite,
    Join,
    Check,
    Confirm,
    CopyInvite,
    Back,
    Page(Page),
    Pinned(usize),
    App(apps::Action),
    Transfer(transfers::Action),
    DiscardInterrupted,
    Send,
    Offer,
    Accept(OfferId, bool),
    Decline(OfferId),
    End,
}

enum Stage {
    Home,
    Invite,
    Join,
    Confirm { secret: String, host: String },
    Starting(String),
    Waiting(Invitation, String),
    Connected(String),
    Ending,
}

struct Offer {
    id: OfferId,
    name: String,
    bytes: u64,
    resume_bytes: u64,
    accepting: bool,
}

pub(super) struct Contacts {
    pub(super) service: PeerService,
    events: PeerEvents,
    stage: Stage,
    input: Entity<InputState>,
    path: Entity<InputState>,
    page: Page,
    book: Book,
    apps: apps::Apps,
    transfers: transfers::Transfers,
    incoming: Option<Offer>,
    lines: VecDeque<(bool, String)>,
    status: String,
    pub(super) unread: bool,
}

impl Contacts {
    pub(super) fn is_idle(&self) -> bool {
        matches!(self.stage, Stage::Home)
    }

    pub(super) fn group_service(
        &self,
    ) -> (
        crate::peers::group::GroupService,
        crate::peers::group::GroupEvents,
    ) {
        self.service.group_service()
    }

    pub(super) fn public_key(&self) -> String {
        self.service.public_key()
    }

    pub(super) fn new(
        runtime: &tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Self {
        let (service, events) = PeerService::new(runtime);
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |this, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.overlay == Some(Overlay::Peers)
                && matches!(this.contacts.stage, Stage::Connected(_))
                && this.contacts.page == Page::Chat
            {
                this.peer_action(Action::Send, w, cx);
            }
        })
        .detach();
        Self {
            service,
            events,
            input,
            path: cx.new(|cx| InputState::new(window, cx)),
            stage: Stage::Home,
            page: Page::Chat,
            book: Book::default(),
            apps: apps::Apps::new(window, cx),
            transfers: transfers::Transfers::default(),
            incoming: None,
            lines: VecDeque::new(),
            status: String::new(),
            unread: false,
        }
    }

    pub(super) fn indicator(&self) -> Option<&'static str> {
        match self.stage {
            Stage::Starting(_) | Stage::Waiting(..) => Some("PAIRING"),
            Stage::Ending => Some("ENDING"),
            Stage::Connected(_) if self.incoming.is_some() => Some("FILE OFFER"),
            Stage::Connected(_) if self.apps.reviewing() => Some("APP INVITE"),
            Stage::Connected(_) if self.unread => Some("NEW MESSAGE"),
            Stage::Connected(_) => Some("PEER LIVE"),
            _ => None,
        }
    }

    pub(super) fn open(&mut self) {
        self.page = if self.incoming.is_some() {
            Page::Files
        } else if self.apps.reviewing() {
            Page::Apps
        } else {
            Page::Chat
        };
        if self.page == Page::Chat {
            self.unread = false;
        }
        self.book = LocalBook::new().load().unwrap_or_default();
    }

    fn reset_fields(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        let mask = matches!(self.stage, Stage::Join);
        self.input
            .update(cx, |s, cx| *s = InputState::new(window, cx).masked(mask));
        self.path
            .update(cx, |s, cx| *s = InputState::new(window, cx));
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if self.indicator().is_none() {
            self.stage = Stage::Home;
        }
        self.reset_fields(window, cx);
        self.page = Page::Chat;
        self.apps.hide(window, cx);
    }

    pub(super) fn revoke_device(&mut self, forgotten: &str) -> Result<(), String> {
        self.service.discard_interrupted(Some(forgotten));
        if matches!(&self.stage,Stage::Connected(key)|Stage::Starting(key)|Stage::Waiting(_,key) if key==forgotten)
        {
            self.end()?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), String> {
        self.service.end().map_err(|e| e.to_string())?;
        self.stage = Stage::Ending;
        self.apps.clear();
        self.transfers = Default::default();
        self.lines.clear();
        self.incoming = None;
        Ok(())
    }

    fn line(&mut self, mine: bool, text: String) {
        if self.lines.len() == 64 {
            self.lines.pop_front();
        }
        self.lines.push_back((mine, text));
    }
}

impl Iarsee {
    pub(super) fn poll_contacts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.contacts;
        if let Some(status) = p.apps.poll(&p.service) {
            p.status = status;
            cx.notify();
        }
        for _ in 0..16 {
            let Some(event) = p.events.try_recv() else {
                break;
            };
            if matches!(p.stage, Stage::Ending) && !matches!(event, PeerEvent::Ended { .. }) {
                continue;
            }
            match event {
                PeerEvent::InvitationReady(invite) => {
                    let Stage::Starting(key) = &p.stage else {
                        continue;
                    };
                    p.stage = Stage::Waiting(invite, key.clone());
                    p.status.clear();
                }
                PeerEvent::Connected { peer_key } => {
                    p.stage = Stage::Connected(peer_key);
                    p.page = Page::Chat;
                    p.apps.clear();
                    p.status.clear();
                    p.reset_fields(window, cx);
                }
                PeerEvent::ChatReceived { text } => {
                    p.line(false, text);
                    p.unread = self.overlay != Some(Overlay::Peers) || p.page != Page::Chat;
                }
                PeerEvent::App(bytes) => {
                    if matches!(p.stage, Stage::Connected(_))
                        && let Some(status) = p.apps.receive(&bytes, &p.service)
                    {
                        p.status = status;
                    }
                }
                PeerEvent::FileOffered {
                    id,
                    name,
                    bytes,
                    resume_bytes,
                } => {
                    p.path.update(cx, |s, cx| *s = InputState::new(window, cx));
                    p.incoming = Some(Offer {
                        id,
                        name,
                        bytes,
                        resume_bytes,
                        accepting: false,
                    });
                    p.status.clear();
                }
                PeerEvent::FileProgress {
                    id,
                    direction,
                    phase,
                    transferred,
                    total,
                } => {
                    if p.incoming.as_ref().is_some_and(|o| o.id == id) {
                        let offer = p.incoming.take().unwrap();
                        p.transfers.track(id, offer.name, direction);
                        p.path.update(cx, |s, cx| *s = InputState::new(window, cx));
                    }
                    p.transfers.progress(id, phase, transferred, total);
                }
                PeerEvent::FileFinished { id } => {
                    p.transfers.finish(id);
                    p.status = "Transfer complete.".into();
                }
                PeerEvent::Error(error) => {
                    if error == crate::peers::PeerError::CannotResume
                        && let Some(offer) = &mut p.incoming
                    {
                        offer.accepting = false;
                        offer.resume_bytes = 0;
                    }
                    p.status = error.to_string();
                }
                PeerEvent::Ended { reason } => {
                    p.stage = Stage::Home;
                    p.hide(window, cx);
                    p.incoming = None;
                    p.lines.clear();
                    p.apps.clear();
                    p.transfers = Default::default();
                    p.unread = false;
                    p.status = reason.to_string();
                }
            }
            cx.notify();
        }
    }

    pub(super) fn peer_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Peers) {
            return;
        }
        let p = &mut self.contacts;
        p.status.clear();
        let result = (|| -> Result<(), String> {
            match (&p.stage, action) {
                (Stage::Home, Action::CopyKey) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(p.service.public_key()));
                    p.status = "Public key copied. Compare it privately with your contact.".into();
                }
                (Stage::Home, Action::Invite) => p.stage = Stage::Invite,
                (Stage::Home, Action::Join) => p.stage = Stage::Join,
                (Stage::Invite, Action::Pinned(i)) => {
                    let device = p.book.devices.get(i).ok_or("Refresh the device list.")?;
                    p.input
                        .update(cx, |s, cx| s.set_value(device.key.clone(), window, cx));
                    p.status = format!(
                        "Using the saved key for {}. Review it before inviting.",
                        device.label
                    );
                    return Ok(());
                }
                (Stage::Invite, Action::Confirm) => {
                    let guest = p.input.read(cx).value().trim().to_owned();
                    p.service.invite(&guest).map_err(|e| e.to_string())?;
                    p.stage = Stage::Starting(guest);
                }
                (Stage::Join, Action::Check) => {
                    let raw = p.input.read(cx).value();
                    let secret = raw.trim().to_owned();
                    let host = invitation_peer(&secret).map_err(|e| e.to_string())?;
                    p.stage = Stage::Confirm { secret, host };
                }
                (Stage::Confirm { secret, host }, Action::Confirm) => {
                    p.service.join(secret).map_err(|e| e.to_string())?;
                    p.stage = Stage::Starting(host.clone());
                }
                (Stage::Waiting(invite, _), Action::CopyInvite) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        invite.expose_secret().to_owned(),
                    ));
                    p.status =
                        "Secret copied. Send privately, then clear your clipboard and its history."
                            .into();
                }
                (Stage::Home | Stage::Connected(_), Action::Page(page)) => {
                    p.page = page;
                    if page == Page::Chat {
                        p.unread = false;
                    }
                    window.focus(&self.panel_focus, cx);
                    return Ok(());
                }
                (Stage::Home | Stage::Connected(_), Action::App(action))
                    if p.page == Page::Apps =>
                {
                    let live = matches!(p.stage, Stage::Connected(_));
                    p.status = p.apps.act(action, live, &p.service, window, cx)?;
                    return Ok(());
                }
                (Stage::Home, Action::DiscardInterrupted) if p.page == Page::Files => {
                    p.service.discard_interrupted(None);
                    p.status = "Interrupted download cleared from memory.".into();
                    return Ok(());
                }
                (Stage::Connected(_), Action::Transfer(action)) if p.page == Page::Files => {
                    p.status = p.transfers.act(action, &p.service)?;
                    return Ok(());
                }
                (Stage::Connected(_), Action::Send) if p.page == Page::Chat => {
                    let text = p.input.read(cx).value().trim().to_owned();
                    if text.is_empty() {
                        return Ok(());
                    }
                    p.service
                        .send_chat(text.clone())
                        .map_err(|e| e.to_string())?;
                    p.line(true, text);
                    p.input.update(cx, |s, cx| s.set_value("", window, cx));
                    return Ok(());
                }
                (Stage::Connected(_), Action::Offer)
                    if p.page == Page::Files && p.incoming.is_none() =>
                {
                    let path = local_path(&p.path.read(cx).value())?;
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| {
                            s.len() <= 255 && !s.chars().any(crate::plugins::unsafe_display_char)
                        })
                        .ok_or("Choose a file with a short, printable name.")?
                        .to_owned();
                    let id = p.service.queue_file(path).map_err(|e| e.to_string())?;
                    p.transfers
                        .track(id, name, crate::peers::FileDirection::Outgoing);
                    p.status = "File queued. Each transfer requires consent.".into();
                    p.path.update(cx, |s, cx| s.set_value("", window, cx));
                    return Ok(());
                }
                (Stage::Connected(_), Action::Accept(id, _) | Action::Decline(id))
                    if p.page == Page::Files
                        && p.incoming
                            .as_ref()
                            .is_some_and(|o| o.id == id && !o.accepting) =>
                {
                    if let Action::Accept(_, resume) = action {
                        let path = local_path(&p.path.read(cx).value())?;
                        if resume {
                            p.service.resume_download(id, path)
                        } else {
                            p.service.accept_file(id, path)
                        }
                        .map_err(|e| e.to_string())?;
                        p.incoming.as_mut().unwrap().accepting = true;
                        p.status = "Accepted. Waiting for transfer.".into();
                    } else {
                        p.service.decline_file(id).map_err(|e| e.to_string())?;
                        p.incoming = None;
                        p.status = "Declined.".into();
                    }
                    p.path.update(cx, |s, cx| s.set_value("", window, cx));
                    return Ok(());
                }
                (_, Action::End) if p.indicator().is_some() => p.end()?,
                (_, Action::Back) if p.indicator().is_none() => p.stage = Stage::Home,
                _ => return Err("Peer state changed. Review the current session.".into()),
            }
            p.reset_fields(window, cx);
            Ok(())
        })();
        if let Err(error) = result {
            p.status = error;
        }
        cx.notify();
    }

    pub(super) fn contact_footer(&self, cx: &Context<Self>) -> AnyElement {
        let p = &self.contacts;
        match p.stage {
            Stage::Home => self
                .panel_note("One contact at a time  ·  No saved sessions")
                .into_any_element(),
            Stage::Ending => self.panel_note("Ending session…").into_any_element(),
            _ if p.indicator().is_some() => self
                .panel_action("End session", Choice::Peer(Action::End), false, cx)
                .into_any_element(),
            _ => self
                .panel_action("Back", Choice::Peer(Action::Back), false, cx)
                .into_any_element(),
        }
    }

    pub(super) fn contact_panel(&self, cx: &Context<Self>) -> Div {
        let p = &self.contacts;
        let t = &self.ws.theme;
        let button =
            |label, action, primary| self.panel_action(label, Choice::Peer(action), primary, cx);
        let card = || {
            col()
                .flex_none()
                .gap_2()
                .bg(rgb(t.bg))
                .p_3()
                .border_l_2()
                .border_color(rgb(t.accent))
        };
        let note = |s| self.panel_note(s).flex_none();
        let live = matches!(p.stage, Stage::Connected(_));
        let panel = col()
            .flex_none()
            .gap_2()
            .when(live || p.is_idle(), |s| {
                s.child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(button(
                            if live {
                                if p.unread { "Chat •" } else { "Chat" }
                            } else {
                                "Pair"
                            },
                            Action::Page(Page::Chat),
                            p.page == Page::Chat,
                        ))
                        .child(button(
                            if p.incoming.is_some() {
                                "File offer"
                            } else {
                                "Transfers"
                            },
                            Action::Page(Page::Files),
                            p.page == Page::Files,
                        ))
                        .child(button(
                            if p.apps.reviewing() {
                                "App invite"
                            } else {
                                "Paired apps"
                            },
                            Action::Page(Page::Apps),
                            p.page == Page::Apps,
                        ))
                        .when(!live, |r| {
                            r.child(self.panel_action(
                                "Friends",
                                Choice::Open(Overlay::Friends),
                                false,
                                cx,
                            ))
                        }),
                )
            })
            .when_some(
                if let Stage::Connected(key) = &p.stage {
                    Some(key)
                } else {
                    None
                },
                |s, key| {
                    s.child(
                        row()
                            .gap_2()
                            .child(tag("VERIFIED", t.secondary))
                            .child(self.panel_note(key.clone()).truncate()),
                    )
                },
            )
            .when(!p.status.is_empty(), |s| {
                s.child(self.panel_note(p.status.clone()).text_color(rgb(t.warning)))
            });
        if live || p.is_idle() {
            match p.page {
                Page::Apps => return panel.child(self.peer_apps_panel(live, cx)),
                Page::Files => return panel.child(self.transfers_panel(live, cx)),
                Page::Chat => {}
            }
        }
        match &p.stage {
            Stage::Home => panel
                .child(card()
                    .child(self.display("A private line",t.accent,17.))
                    .child(note("Exchange a key and a one-time invitation with someone you already trust. Use another secure channel. Never paste them into IRC."))
                    .child(tag("No peer connection is active.",t.secondary)))
                .child(row().gap_3()
                    .child(col().flex_1().child(tag("01   BOTH",t.accent)).child(note("Compare current keys. Manage identity in Friends.")))
                    .child(button("Copy my key",Action::CopyKey,false)))
                .child(row().gap_3()
                    .child(col().flex_1().child(tag("02   HOST",t.accent)).child(note("Verify their key and create a private invitation.")))
                    .child(button("Invite a contact",Action::Invite,true)))
                .child(row().gap_3()
                    .child(col().flex_1().child(tag("03   GUEST",t.accent)).child(note("Review the invitation and confirm the host.")))
                    .child(button("Join privately",Action::Join,false)))
                    .child(note("A relay can see your IP address. Only exchange files with a verified contact.")),
            Stage::Invite => panel
                .child(note("Use the guest’s current public key from a separate authenticated channel. Only this key will be admitted."))
                .when(!p.book.devices.is_empty(), |s| s.child(col().id("pinned-guests").flex_none().max_h(px(100.)).overflow_y_scroll().gap_1()
                    .children(p.book.devices.iter().enumerate().map(|(i,device)| {
                        self.tap(("use-device",i),Choice::Peer(Action::Pinned(i)),cx)
                            .flex_none().gap_2().p_1().child(tag(device.label.clone(),t.secondary))
                            .child(self.panel_note(device.key.clone()).truncate())
                    }))))
                .child(self.panel_field("Verified guest key",None,&p.input))
                .child(note("Creating an invitation connects to a relay and may expose your IP address."))
                .child(button("Create invitation",Action::Confirm,true)),
            Stage::Join => panel
                .child(note("Paste the private invitation from your host here. Inspect the host key before connecting."))
                .child(self.panel_field("One-time invitation",Some("Masked"),&p.input))
                .child(button("Inspect invitation",Action::Check,true)),
            Stage::Confirm{host,..} => panel
                .child(card().child(tag("HOST KEY",t.secondary)).child(host.clone()))
                .when_some(p.book.device(host),|s,device|s.child(tag(format!("Matches saved key: {}",device.label),t.accent)))
                .child(note("Compare the entire key with your host through a trusted channel. Connecting may expose your IP address to the relay and peer."))
                .child(button("Key matches · connect",Action::Confirm,true)),
            Stage::Starting(_)=>panel.child(note("Connecting to the relay…")),
            Stage::Ending=>panel.child(note("Closing the encrypted session…")),
            Stage::Waiting(..)=>panel
                .child(card().child(tag("YOUR HOST KEY",t.secondary)).child(p.service.public_key()))
                .child(note("Read this key back to your guest. Share the invitation privately before it expires. Clipboard history may retain a copy."))
                .child(button("Copy invitation",Action::CopyInvite,true)),
            Stage::Connected(_)=>{
                    panel.child(col().id("peer-lines").flex_none().h(px(126.)).overflow_y_scroll().bg(rgb(t.bg)).p_2().gap_1()
                        .when(p.lines.is_empty(),|s|s.child(note("Messages stay in this window until the session ends.")))
                        .children(p.lines.iter().rev().map(|(mine,text)|row().flex_none().gap_2()
                            .child(tag(if *mine {"YOU"}else{"PEER"},if *mine{t.secondary}else{t.accent}))
                            .child(div().flex_1().min_w_0().child(text.clone())))))
                        .child(self.panel_field("Encrypted message",Some("Newest first · Enter to send"),&p.input))
                        .child(row().gap_2().child(button("Send",Action::Send,true)).child(button("Share a file",Action::Page(Page::Files),false)))
            }
        }
    }
}

fn local_path(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    let path = PathBuf::from(raw);
    if !path.is_absolute()
        || raw.starts_with('\\')
        || raw.starts_with("//")
        || raw.chars().any(char::is_control)
    {
        return Err("Choose an absolute local file path.".into());
    }
    Ok(path)
}
