//! Local IRC nickname bookmarks, device pins, and explicitly joined Ritz rooms.
use super::*;
use crate::{
    peers::{
        Invitation,
        group::{GroupEvent, GroupEvents, GroupInvitation, GroupService},
        identity::{Operation as IdentityOperation, Outcome as IdentityOutcome, PendingIdentity},
        social::{Book, Friend, LocalBook, same_nick},
    },
    workspace::Link,
};
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Friends,
    Devices,
    Group,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Show(Tab),
    SaveFriend,
    ForgetFriend(i64),
    CopyKey,
    SaveIdentity,
    RestoreIdentity,
    AskForgetIdentity,
    ConfirmForgetIdentity,
    CancelForgetIdentity,
    TrustDevice,
    ForgetDevice(i64),
    SelectGuest(i64),
    Host,
    Inspect,
    Join,
    CancelReview,
    CopyInvite(usize),
    Send,
    End,
}

enum Room {
    Idle,
    Review(GroupInvitation),
    Connecting,
    Waiting(Vec<(String, Invitation)>),
    Ready,
    Ending,
}

pub(super) struct Friends {
    store: LocalBook,
    book: Book,
    tab: Tab,
    nick: Entity<InputState>,
    label: Entity<InputState>,
    key: Entity<InputState>,
    invitation: Entity<InputState>,
    message: Entity<InputState>,
    group: Option<(GroupService, GroupEvents)>,
    room: Room,
    selected: Vec<i64>,
    participants: Vec<String>,
    lines: VecDeque<(String, String)>,
    status: String,
    unread: bool,
    identity_pending: Option<PendingIdentity>,
    identity_saved: bool,
    confirm_forget_identity: bool,
}

impl Friends {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&message, window, |this, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.overlay == Some(Overlay::Friends)
                && this.friends.tab == Tab::Group
                && matches!(this.friends.room, Room::Ready)
            {
                this.friend_action(Action::Send, w, cx);
            }
        })
        .detach();
        Self {
            store: LocalBook::new(),
            book: Book::default(),
            tab: Tab::Friends,
            nick: cx.new(|cx| InputState::new(window, cx)),
            label: cx.new(|cx| InputState::new(window, cx)),
            key: cx.new(|cx| InputState::new(window, cx)),
            invitation: cx.new(|cx| InputState::new(window, cx).masked(true)),
            message,
            group: None,
            room: Room::Idle,
            selected: Vec::new(),
            participants: Vec::new(),
            lines: VecDeque::new(),
            status: String::new(),
            unread: false,
            identity_pending: None,
            identity_saved: false,
            confirm_forget_identity: false,
        }
    }

    pub(super) fn indicator(&self) -> Option<&'static str> {
        match self.room {
            Room::Connecting | Room::Waiting(_) => Some("GROUP PAIRING"),
            Room::Ready if self.unread => Some("GROUP MESSAGE"),
            Room::Ready => Some("GROUP LIVE"),
            Room::Ending => Some("GROUP ENDING"),
            Room::Idle | Room::Review(_) => None,
        }
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.confirm_forget_identity = false;
        self.invitation
            .update(cx, |s, cx| *s = InputState::new(window, cx).masked(true));
        self.message
            .update(cx, |s, cx| *s = InputState::new(window, cx));
        if matches!(self.room, Room::Review(_)) {
            self.room = Room::Idle;
        }
    }

    fn refresh(&mut self) -> Result<(), &'static str> {
        self.book = self.store.load()?;
        self.selected
            .retain(|id| self.book.devices.iter().any(|device| device.id == *id));
        Ok(())
    }

    fn check_pins(&self, keys: &[String], own: &str) -> Result<(), &'static str> {
        if keys
            .iter()
            .any(|key| key != own && self.book.device(key).is_none())
        {
            return Err(
                "Every other device in this room must have a saved, independently verified key.",
            );
        }
        Ok(())
    }

    fn group(&self) -> &GroupService {
        &self
            .group
            .as_ref()
            .expect("Group service initialized when Friends opens")
            .0
    }

    fn end(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.group().end();
        self.room = Room::Ending;
        self.lines.clear();
        self.unread = false;
        self.hide(window, cx);
    }
}

impl Iarsee {
    pub(super) fn open_friends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let friends = &mut self.friends;
        if friends.group.is_none() {
            friends.group = Some(self.contacts.group_service());
        }
        friends.hide(window, cx);
        friends.status = friends.refresh().err().unwrap_or_default().into();
        if friends.indicator().is_some() {
            friends.tab = Tab::Group;
        }
        friends.unread = false;
    }

    pub(super) fn poll_friends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_friend_identity(window, cx);
        let friends = &mut self.friends;
        for _ in 0..16 {
            let Some(event) = friends
                .group
                .as_mut()
                .and_then(|(_, events)| events.try_recv())
            else {
                break;
            };
            if matches!(friends.room, Room::Ending) && !matches!(event, GroupEvent::Ended(_)) {
                continue;
            }
            match event {
                GroupEvent::Invitations(invitations) => friends.room = Room::Waiting(invitations),
                GroupEvent::Ready(participants) => {
                    friends.participants = participants;
                    friends.room = Room::Ready;
                    friends.status.clear();
                }
                GroupEvent::Message { sender, text } => {
                    if friends.lines.len() == 64 {
                        friends.lines.pop_front();
                    }
                    friends.lines.push_back((sender, text));
                    if self.overlay != Some(Overlay::Friends) || friends.tab != Tab::Group {
                        friends.unread = true;
                    }
                }
                GroupEvent::Ended(reason) => {
                    friends.room = Room::Idle;
                    friends.participants.clear();
                    friends.lines.clear();
                    friends.unread = false;
                    friends.hide(window, cx);
                    friends.status = reason.to_string();
                }
            }
            cx.notify();
        }
    }

    fn poll_friend_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let friends = &mut self.friends;
        let Some(result) = friends
            .identity_pending
            .as_mut()
            .and_then(|pending| self.contacts.service.poll_identity(pending))
        else {
            return;
        };
        let changed = matches!(
            result,
            Ok(IdentityOutcome::Restored { changed: true } | IdentityOutcome::Forgotten)
        );
        if changed {
            // An in-flight vault operation held the shared network lease.
            // Discard local reviews and any old identity-bearing group handle.
            self.contacts.hide(window, cx);
            friends.hide(window, cx);
            friends.group = Some(self.contacts.group_service());
            friends.selected.clear();
        }
        friends.identity_pending = None;
        friends.status = match result {
            Ok(IdentityOutcome::Saved) => {
                friends.identity_saved = true;
                "Current identity saved. Restore it here after restarting iarsee.".into()
            }
            Ok(IdentityOutcome::Restored { .. }) => {
                friends.identity_saved = true;
                "Saved identity restored. It will be used for new invitations and sessions.".into()
            }
            Ok(IdentityOutcome::Forgotten) => {
                friends.identity_saved = false;
                "Saved identity removed. Share and verify the new temporary public key.".into()
            }
            Err(error) => error.to_string(),
        };
        cx.notify();
    }

    fn identity_controls_available(&self) -> bool {
        self.contacts.is_idle()
            && self.friends.indicator().is_none()
            && self.friends.identity_pending.is_none()
    }

    fn friend_identity_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.friends.tab != Tab::Devices {
            return;
        }
        self.friends.status.clear();
        if !self.identity_controls_available() {
            self.friends.status = "Finish or close the contact or group session first.".into();
            self.friends.confirm_forget_identity = false;
            cx.notify();
            return;
        }
        let operation = match action {
            Action::SaveIdentity => Some(IdentityOperation::Save),
            Action::RestoreIdentity => Some(IdentityOperation::Restore),
            Action::ConfirmForgetIdentity if self.friends.confirm_forget_identity => {
                Some(IdentityOperation::Forget)
            }
            _ => None,
        };
        self.friends.confirm_forget_identity = matches!(action, Action::AskForgetIdentity);
        if let Some(operation) = operation {
            match self.contacts.service.begin_identity(operation) {
                Ok(pending) => self.friends.identity_pending = Some(pending),
                Err(error) => self.friends.status = error.to_string(),
            }
        }
        cx.notify();
    }

    pub(super) fn friend_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Friends) {
            return;
        }
        if matches!(
            action,
            Action::SaveIdentity
                | Action::RestoreIdentity
                | Action::AskForgetIdentity
                | Action::ConfirmForgetIdentity
                | Action::CancelForgetIdentity
        ) {
            self.friend_identity_action(action, cx);
            return;
        }
        let friends = &mut self.friends;
        friends.status.clear();
        let own = self.contacts.public_key();
        let result = (|| -> Result<(), String> {
            match action {
                Action::Show(tab) => {
                    friends.hide(window, cx);
                    friends.tab = tab;
                    if tab == Tab::Group {
                        friends.unread = false;
                    }
                }
                Action::SaveFriend => {
                    let link = live_link(&self.ws, self.ws.active.0)
                        .ok_or("Select a live IRC connection before saving a nickname.")?;
                    friends.store.add_friend(
                        &link.endpoint,
                        link.tls,
                        &friends.nick.read(cx).value(),
                        mapping(link),
                    )?;
                    friends.refresh()?;
                    friends.nick.update(cx, |s, cx| s.set_value("", window, cx));
                    friends.status = "Nickname saved locally for this endpoint.".into();
                }
                Action::ForgetFriend(id) => {
                    friends.store.forget_friend(id)?;
                    friends.refresh()?;
                }
                Action::CopyKey => {
                    cx.write_to_clipboard(ClipboardItem::new_string(own.clone()));
                    friends.status =
                        "Current public key copied. Compare all of it privately.".into();
                }
                Action::TrustDevice => {
                    friends.store.trust_device(
                        &friends.label.read(cx).value(),
                        &friends.key.read(cx).value(),
                        &own,
                    )?;
                    friends.refresh()?;
                    for input in [&friends.label, &friends.key] {
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    friends.status = "Device key saved locally for this exact key.".into();
                }
                Action::ForgetDevice(id) => {
                    let in_room = friends.book.devices.iter().any(|device| {
                        device.id == id && friends.participants.contains(&device.key)
                    });
                    friends.store.forget_device(id)?;
                    if let Some(device) = friends.book.devices.iter().find(|d| d.id == id) {
                        self.contacts.revoke_device(&device.key)?;
                    }
                    if in_room && friends.indicator().is_some() {
                        friends.end(window, cx);
                    }
                    friends.refresh()?;
                }
                Action::SelectGuest(id) if matches!(friends.room, Room::Idle) => {
                    if let Some(index) = friends.selected.iter().position(|&guest| guest == id) {
                        friends.selected.remove(index);
                    } else if friends.selected.len() == 3 {
                        return Err("A room supports up to three guests.".into());
                    } else if friends
                        .book
                        .devices
                        .iter()
                        .any(|device| device.id == id && device.key != own)
                    {
                        friends.selected.push(id);
                    }
                }
                Action::Host if matches!(friends.room, Room::Idle) => {
                    friends.refresh()?;
                    let keys: Vec<_> = friends
                        .selected
                        .iter()
                        .filter_map(|id| {
                            friends
                                .book
                                .devices
                                .iter()
                                .find(|device| device.id == *id)
                                .map(|device| device.key.clone())
                        })
                        .collect();
                    friends.group().host(&keys).map_err(|e| e.to_string())?;
                    friends.participants = std::iter::once(own).chain(keys).collect();
                    friends.room = Room::Connecting;
                    friends.hide(window, cx);
                }
                Action::Inspect if matches!(friends.room, Room::Idle) => {
                    let invitation = friends.invitation.read(cx).value();
                    let review = friends
                        .group()
                        .inspect(&invitation)
                        .map_err(|e| e.to_string());
                    friends.hide(window, cx);
                    friends.refresh()?;
                    friends.room = Room::Review(review?);
                }
                Action::Join if matches!(friends.room, Room::Review(_)) => {
                    friends.refresh()?;
                    let Room::Review(review) = &friends.room else {
                        unreachable!()
                    };
                    let keys = review.participants();
                    friends.check_pins(&keys, &own)?;
                    let Room::Review(review) = std::mem::replace(&mut friends.room, Room::Idle)
                    else {
                        unreachable!()
                    };
                    friends.group().join(review).map_err(|e| e.to_string())?;
                    friends.participants = keys;
                    friends.room = Room::Connecting;
                }
                Action::CancelReview => friends.hide(window, cx),
                Action::CopyInvite(index) => {
                    let Room::Waiting(invitations) = &friends.room else {
                        return Err("The room invitations are no longer available.".into());
                    };
                    let (_, invite) = invitations.get(index).ok_or("Unknown room invitation.")?;
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        invite.expose_secret().to_owned(),
                    ));
                    friends.status =
                        "Share privately with that guest, then clear clipboard history.".into();
                }
                Action::Send if matches!(friends.room, Room::Ready) => {
                    let text = friends.message.read(cx).value().trim().to_owned();
                    friends.group().send(text).map_err(|e| e.to_string())?;
                    friends
                        .message
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
                Action::End if friends.indicator().is_some() => friends.end(window, cx),
                _ => return Err("The room changed. Review its current state.".into()),
            }
            Ok(())
        })();
        if let Err(error) = result {
            friends.status = error;
        }
        cx.notify();
    }

    pub(super) fn friends_panel(&self, cx: &Context<Self>) -> Div {
        let p = &self.friends;
        let t = &self.ws.theme;
        let button =
            |label, action, primary| self.panel_action(label, Choice::Friend(action), primary, cx);
        let panel = col().flex_none().gap_2().child(
            row()
                .gap_2()
                .child(button(
                    "Friend list",
                    Action::Show(Tab::Friends),
                    p.tab == Tab::Friends,
                ))
                .child(button(
                    "Trusted devices",
                    Action::Show(Tab::Devices),
                    p.tab == Tab::Devices,
                ))
                .child(button(
                    "Group chat",
                    Action::Show(Tab::Group),
                    p.tab == Tab::Group,
                )),
        );
        let panel = match p.tab {
            Tab::Friends => {
                let active = live_link(&self.ws, self.ws.active.0);
                panel
                    .child(self.panel_note("Presence comes from shared joined channels on your live IRC connections. IRC nicknames can change hands. Saving one never trusts a device."))
                    .child(self.panel_note(active.map_or_else(
                        || "Select a live IRC connection to add a nickname.".into(),
                        |link| format!("Save for {} ({})", link.endpoint, link_security(link.tls)),
                    )))
                    .when(active.is_some(), |panel| panel
                        .child(self.panel_field("IRC nickname", None, &p.nick))
                        .child(button("Save friend locally", Action::SaveFriend, true)))
                    .children(p.book.friends.iter().map(|friend| {
                        col().id(("ritz-friend", friend.id as usize)).flex_none().gap_1()
                            .child(tag(friend.nick.clone(), t.accent))
                            .child(self.panel_note(format!(
                                "{} ({}) · {}", friend.endpoint, link_security(friend.tls),
                                friend_presence(&self.ws, friend),
                            )))
                            .child(button("Forget friend", Action::ForgetFriend(friend.id), false))
                    }))
            }
            Tab::Devices => panel
                .when(!p.status.is_empty(), |s| s.child(self.panel_note(p.status.clone()).text_color(rgb(t.warning))))
                .child(self.panel_note("Compare the entire key through a separate authenticated channel. Device pins stay in this profile; verify a changed key again."))
                .child(self.panel_note(self.contacts.public_key()).text_color(rgb(t.secondary)))
                .child(button("Copy my current key", Action::CopyKey, false))
                .child(self.identity_controls(cx))
                .child(self.panel_field("Device label", None, &p.label))
                .child(self.panel_field("Independently verified public key", None, &p.key))
                .child(button("Key matches · save locally", Action::TrustDevice, true))
                .children(p.book.devices.iter().map(|device| {
                    col().id(("ritz-device", device.id as usize)).flex_none().gap_1()
                        .child(tag(device.label.clone(), t.accent))
                        .child(self.panel_note(device.key.clone()))
                        .child(button("Forget device", Action::ForgetDevice(device.id), false))
                })),
            Tab::Group => self.ritz_room(panel, cx),
        };
        panel.when(p.tab != Tab::Devices && !p.status.is_empty(), |panel| {
            panel.child(self.panel_note(p.status.clone()).text_color(rgb(t.warning)))
        })
    }

    fn identity_controls(&self, cx: &Context<Self>) -> Div {
        let p = &self.friends;
        let button =
            |label, action, primary| self.panel_action(label, Choice::Friend(action), primary, cx);
        let panel = col().flex_none().gap_1().child(self.panel_note(if p.identity_saved {
            "Using an identity saved in the system vault. Restore it manually after restarting."
        } else {
            "Using a temporary key. To keep it, save it in the system vault for this profile and restore it manually after restarting."
        }));
        if p.identity_pending.is_some() {
            panel.child(self.panel_note("Waiting for the system vault…"))
        } else if !self.identity_controls_available() {
            panel.child(
                self.panel_note(
                    "Finish or close Contacts and Group chat before changing identity.",
                ),
            )
        } else if p.confirm_forget_identity {
            panel
                .child(self.panel_note("Delete this profile’s saved identity from the vault and start using a new temporary key? Contacts must verify the new key."))
                .child(button("Delete saved identity", Action::ConfirmForgetIdentity, true))
                .child(button("Cancel", Action::CancelForgetIdentity, false))
        } else {
            panel.child(
                row()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .child(button(
                        "Save my current identity",
                        Action::SaveIdentity,
                        false,
                    ))
                    .child(button(
                        "Restore saved identity",
                        Action::RestoreIdentity,
                        false,
                    ))
                    .child(button(
                        "Forget saved identity…",
                        Action::AskForgetIdentity,
                        false,
                    )),
            )
        }
    }

    fn ritz_room(&self, panel: Div, cx: &Context<Self>) -> Div {
        let p = &self.friends;
        let t = &self.ws.theme;
        let own = self.contacts.public_key();
        let button =
            |label, action, primary| self.panel_action(label, Choice::Friend(action), primary, cx);
        let panel = panel.child(self.panel_note(
            "Tailcat encrypts each host–guest link. The room host reads and relays every message and vouches for senders. Everyone reviews the fixed roster. The network relay can see IP addresses.",
        ));
        match &p.room {
            Room::Idle => panel
                .child(self.panel_note("Host with two or three verified guest devices. Share each invitation privately with its intended guest. Keep invitations out of IRC."))
                .children(p.book.devices.iter().filter(|device| device.key != own).map(|device| {
                    let selected = p.selected.contains(&device.id);
                    col().id(("ritz-guest", device.id as usize)).flex_none().gap_1()
                        .child(tag(device.label.clone(), t.accent))
                        .child(self.panel_note(device.key.clone()))
                        .child(button(if selected { "Remove from roster" } else { "Select guest" },
                            Action::SelectGuest(device.id), selected))
                }))
                .when(p.selected.len() >= 2, |panel| {
                    panel.child(button("Host this roster · connect", Action::Host, true))
                })
                .child(self.panel_field("Private group invitation", Some("Masked"), &p.invitation))
                .child(button("Inspect group invitation", Action::Inspect, false)),
            Room::Review(review) => {
                let keys = review.participants();
                let missing = p.check_pins(&keys, &own).is_err();
                panel
                    .children(self.room_roster(&keys, &own))
                    .when(missing, |panel| panel.child(self.panel_note(
                        "An unpinned key is listed. Verify it separately and save it under Trusted devices before joining.",
                    )))
                    .when(!missing, |panel| panel.child(button("Accept roster · connect", Action::Join, true)))
                    .child(button("Decline", Action::CancelReview, false))
            }
            Room::Connecting => panel
                .children(self.room_roster(&p.participants, &own))
                .child(self.panel_note("Waiting for every guest to consent and connect…"))
                .child(button("Cancel group", Action::End, false)),
            Room::Waiting(invitations) => panel
                .children(self.room_roster(&p.participants, &own))
                .child(self.panel_note("Each guest needs their own invitation and the verified roster keys. Invitations expire after two minutes."))
                .children(invitations.iter().enumerate().map(|(index, (key, _))| {
                    row().id(("ritz-invitation", index)).flex_none().gap_2()
                        .child(div().flex_1().child(p.book.device(key).map_or(key, |d| &d.label).clone()))
                        .child(button("Copy guest invitation", Action::CopyInvite(index), true))
                }))
                .child(button("Cancel group", Action::End, false)),
            Room::Ending => panel.child(self.panel_note("Closing the room…")),
            Room::Ready => panel
                .children(self.room_roster(&p.participants, &own))
                .child(col().id("ritz-group-lines").flex_none().h(px(126.)).overflow_y_scroll()
                    .bg(rgb(t.bg)).p_2().gap_1()
                    .children(p.lines.iter().rev().map(|(sender, text)| {
                        let name = if sender == &own { "You" } else {
                            p.book.device(sender).map_or(sender.as_str(), |d| d.label.as_str())
                        };
                        row().flex_none().gap_2().child(tag(name.to_owned(), t.accent))
                            .child(div().flex_1().min_w_0().child(text.clone()))
                    })))
                .child(self.panel_field("Group message", Some("Newest first · Enter to send"), &p.message))
                .child(row().gap_2().child(button("Send to room", Action::Send, true))
                    .child(button("End group", Action::End, false))),
        }
    }

    fn room_roster(&self, keys: &[String], own: &str) -> Vec<Div> {
        keys.iter()
            .enumerate()
            .map(|(index, key)| {
                let name = if key == own {
                    "You"
                } else {
                    self.friends
                        .book
                        .device(key)
                        .map_or("Unpinned", |device| device.label.as_str())
                };
                col()
                    .flex_none()
                    .child(tag(
                        format!("{} · {name}", if index == 0 { "Host" } else { "Guest" }),
                        self.ws.theme.accent,
                    ))
                    .child(self.panel_note(key.clone()))
            })
            .collect()
    }
}

fn mapping(link: &Link) -> &str {
    link.session
        .support
        .get("CASEMAPPING")
        .map_or("rfc1459", String::as_str)
}

fn live_link(workspace: &Workspace, index: usize) -> Option<&Link> {
    workspace
        .links
        .get(index)
        .filter(|link| link.session.online && link.running())
}

fn link_security(tls: bool) -> &'static str {
    if tls { "TLS" } else { "plain IRC" }
}

fn friend_presence(workspace: &Workspace, friend: &Friend) -> &'static str {
    let mut connected = false;
    for (network, link) in workspace.links.iter().enumerate() {
        if live_link(workspace, network).is_none()
            || link.tls != friend.tls
            || !link.endpoint.eq_ignore_ascii_case(&friend.endpoint)
        {
            continue;
        }
        connected = true;
        let prefixes = link
            .session
            .support
            .get("PREFIX")
            .and_then(|value| value.split_once(')').map(|(_, symbols)| symbols))
            .unwrap_or("@+");
        if link
            .session
            .buffers
            .iter()
            .enumerate()
            .any(|(channel, buffer)| {
                workspace.channel_joined((network, channel))
                    && buffer.users.iter().any(|member| {
                        let nick = member.trim_start_matches(|c| prefixes.contains(c));
                        same_nick(nick, &friend.nick, mapping(link))
                    })
            })
        {
            return "Seen in a shared channel";
        }
    }
    if connected {
        "Not seen in joined channels"
    } else {
        "No live connection to this endpoint"
    }
}
