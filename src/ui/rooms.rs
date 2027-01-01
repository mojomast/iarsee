//! Native LAN rooms have their own inputs and transient state.
use super::*;
use crate::native::{Event, Panel, Service, inspect_card, inspect_invite};
use std::{collections::VecDeque, net::Ipv4Addr};

mod apps;
mod identity;
mod view;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Home,
    Create,
    Join,
    SaveIdentity,
    RestoreIdentity,
    CopyCard,
    ReviewGuest,
    ReviewHost,
    ConfirmGuest,
    ConfirmHost,
    Edit,
    CopyInvite,
    Send,
    Tab(Option<Panel>),
    Allow(Panel, bool),
    SelectColor(u8),
    Paint(u8, u8),
    AddItem,
    ToggleItem(u8),
    ClearItem(u8),
    Cancel,
    Leave,
}

enum Stage {
    Home,
    Create,
    Join,
    ReviewGuest {
        name: String,
        ip: Ipv4Addr,
        card: String,
        fingerprint: String,
    },
    ReviewHost {
        name: String,
        invite: String,
        preview: String,
    },
    StartingHost,
    Waiting(String),
    Connecting,
    Chat(String),
}

impl Stage {
    fn active(&self) -> bool {
        matches!(
            self,
            Self::StartingHost | Self::Waiting(_) | Self::Connecting | Self::Chat(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Delivery {
    Queued,
    Sent,
    Delivered,
}

enum LineSource {
    Peer,
    Local { id: u64, delivery: Delivery },
}

struct RoomLine {
    source: LineSource,
    text: String,
}

pub(super) struct Rooms {
    service: Service,
    identity: identity::Identity,
    stage: Stage,
    name: Entity<InputState>,
    ip: Entity<InputState>,
    card: Entity<InputState>,
    invite: Entity<InputState>,
    message: Entity<InputState>,
    apps: apps::Apps,
    lines: VecDeque<RoomLine>,
    status: Option<String>,
}

impl Rooms {
    pub(super) fn new(
        runtime: &tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&message, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.overlay == Some(Overlay::Rooms)
                && matches!(this.rooms.stage, Stage::Chat(_))
                && this.rooms.apps.tab.is_none()
            {
                this.room_action(Action::Send, window, cx);
            }
        })
        .detach();
        Self {
            service: Service::new(runtime),
            identity: identity::Identity::new(runtime),
            stage: Stage::Home,
            name: cx.new(|cx| InputState::new(window, cx)),
            ip: cx.new(|cx| InputState::new(window, cx)),
            card: cx.new(|cx| InputState::new(window, cx)),
            invite: cx.new(|cx| InputState::new(window, cx).masked(true)),
            message,
            apps: apps::Apps::new(window, cx),
            lines: VecDeque::new(),
            status: None,
        }
    }

    fn clear_inputs(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        for input in [&self.name, &self.ip, &self.card, &self.message] {
            input.update(cx, |state, cx| *state = InputState::new(window, cx));
        }
        self.invite.update(cx, |state, cx| {
            *state = InputState::new(window, cx).masked(true);
        });
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.identity.discard_result();
        if self.stage.active() {
            self.service.leave();
        }
        self.reset(window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.stage = Stage::Home;
        self.lines.clear();
        self.status = None;
        self.apps.reset(window, cx);
        self.clear_inputs(window, cx);
    }

    fn line(&mut self, source: LineSource, text: String) {
        if self.lines.len() == 128 {
            self.lines.pop_front();
        }
        self.lines.push_back(RoomLine { source, text });
    }

    fn delivery(&mut self, id: u64, next: Delivery) {
        for line in self.lines.iter_mut().rev() {
            if let LineSource::Local {
                id: line_id,
                delivery,
            } = &mut line.source
                && *line_id == id
            {
                *delivery = (*delivery).max(next);
                break;
            }
        }
    }

    fn name(&self, cx: &Context<Iarsee>) -> Result<String, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Enter a display name for this room.".into());
        }
        Ok(name)
    }

    fn action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<(), String> {
        if self.identity.busy().is_some() {
            return Ok(());
        }
        match (action, &self.stage) {
            (Action::SaveIdentity, Stage::Home) => {
                self.identity
                    .start(identity::Operation::Save, &self.service)?;
            }
            (Action::RestoreIdentity, Stage::Home) => {
                self.identity
                    .start(identity::Operation::Restore, &self.service)?;
            }
            (Action::Home | Action::Create | Action::Join, stage) if !stage.active() => {
                self.reset(window, cx);
                self.stage = match action {
                    Action::Create => Stage::Create,
                    Action::Join => Stage::Join,
                    _ => Stage::Home,
                };
                if !matches!(self.stage, Stage::Home) {
                    self.name.update(cx, |state, cx| state.focus(window, cx));
                }
            }
            (Action::CopyCard, Stage::Join) => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.service.card()?));
                self.status = Some("Public device card copied.".into());
            }
            (Action::ReviewGuest, Stage::Create) => {
                let name = self.name(cx)?;
                let ip = self
                    .ip
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "Enter this device’s LAN IPv4 address, without a port.")?;
                let card = self.card.read(cx).value().trim().to_owned();
                let fingerprint = inspect_card(&card)?;
                self.stage = Stage::ReviewGuest {
                    name,
                    ip,
                    card,
                    fingerprint,
                };
            }
            (Action::ReviewHost, Stage::Join) => {
                let name = self.name(cx)?;
                let invite = self.invite.read(cx).value().trim().to_owned();
                let preview = inspect_invite(&invite)?;
                self.stage = Stage::ReviewHost {
                    name,
                    invite,
                    preview,
                };
            }
            (Action::ConfirmGuest, Stage::ReviewGuest { name, ip, card, .. }) => {
                self.service.host(name, &ip.to_string(), card)?;
                self.stage = Stage::StartingHost;
                self.clear_inputs(window, cx);
            }
            (Action::ConfirmHost, Stage::ReviewHost { name, invite, .. }) => {
                self.service.join(name, invite)?;
                self.stage = Stage::Connecting;
                self.clear_inputs(window, cx);
            }
            (Action::Edit, Stage::ReviewGuest { .. } | Stage::ReviewHost { .. }) => {
                self.stage = if matches!(self.stage, Stage::ReviewGuest { .. }) {
                    self.card.update(cx, |state, cx| state.focus(window, cx));
                    Stage::Create
                } else {
                    self.invite.update(cx, |state, cx| state.focus(window, cx));
                    Stage::Join
                };
            }
            (Action::CopyInvite, Stage::Waiting(invite)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(invite.clone()));
                self.status = Some("Invitation copied. Share it privately with your guest.".into());
            }
            (Action::Send, Stage::Chat(_)) if self.apps.tab.is_none() => {
                let text = self.message.read(cx).value().trim().to_owned();
                if !text.is_empty() {
                    let id = self.service.send(&text)?;
                    self.line(
                        LineSource::Local {
                            id,
                            delivery: Delivery::Queued,
                        },
                        text,
                    );
                    self.message.update(cx, |state, cx| {
                        *state = InputState::new(window, cx);
                        state.focus(window, cx);
                    });
                }
            }
            (
                Action::Tab(_)
                | Action::Allow(..)
                | Action::SelectColor(_)
                | Action::Paint(..)
                | Action::AddItem
                | Action::ToggleItem(_)
                | Action::ClearItem(_),
                Stage::Chat(_),
            ) => self.apps.action(action, &mut self.service, window, cx)?,
            (Action::Cancel, Stage::Home | Stage::Chat(_)) => {}
            (Action::Cancel, _) => {
                self.hide(window, cx);
                self.status = Some("Room cancelled.".into());
            }
            (Action::Leave, Stage::Chat(_)) => {
                self.hide(window, cx);
                self.status = Some("You left the room.".into());
            }
            _ => {}
        }
        Ok(())
    }
}

impl Iarsee {
    pub(super) fn room_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Rooms) {
            return;
        }
        self.rooms.status = None;
        if let Err(error) = self.rooms.action(action, window, cx) {
            self.rooms.status = Some(error);
        }
        cx.notify();
    }

    pub(super) fn poll_rooms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rooms = &mut self.rooms;
        let idle_home_visible =
            self.overlay == Some(Overlay::Rooms) && matches!(rooms.stage, Stage::Home);
        let mut changed =
            rooms
                .identity
                .poll(&mut rooms.service, &mut rooms.status, idle_home_visible);
        while let Some(event) = rooms.service.poll() {
            match (event, &rooms.stage) {
                (Event::Invitation(invite), Stage::StartingHost) => {
                    rooms.stage = Stage::Waiting(invite);
                }
                (Event::Connected(name), Stage::Waiting(_) | Stage::Connecting) => {
                    rooms.stage = Stage::Chat(name);
                    rooms.status = None;
                    rooms
                        .message
                        .update(cx, |state, cx| state.focus(window, cx));
                }
                (Event::Text(text), Stage::Chat(_)) => rooms.line(LineSource::Peer, text),
                (Event::Submitted(id), Stage::Chat(_)) => rooms.delivery(id, Delivery::Sent),
                (Event::Acknowledged(id), Stage::Chat(_)) => {
                    rooms.delivery(id, Delivery::Delivered)
                }
                (Event::Apps(snapshot), Stage::Chat(_)) => {
                    rooms.apps.apply(*snapshot, window, cx);
                }
                (Event::Ended(reason), stage) if stage.active() => {
                    rooms.reset(window, cx);
                    rooms.status = Some(if reason.is_empty() {
                        "Room ended.".into()
                    } else {
                        reason
                    });
                }
                _ => continue,
            }
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
}
