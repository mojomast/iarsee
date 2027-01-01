//! Native LAN rooms have their own inputs and transient state.
use super::*;
use crate::native::{Event, Panel, Service, Snapshot, inspect_card, inspect_invite};
use crate::peers::identity::draft::Request;
use iarsee_delivery::Binding;
use iarsee_workspaces::{Application as Tool, BundledTemplate, Panel as WorkspacePanel};
use identity::Recovery;
use std::{collections::VecDeque, net::Ipv4Addr};
use zeroize::Zeroizing;

mod apps;
mod identity;
mod keys;
pub(crate) use keys::bind_room_keys;
mod view;

const PRESETS: [BundledTemplate; 3] = [
    BundledTemplate::Classic,
    BundledTemplate::CreativeStudio,
    BundledTemplate::Developer,
];

fn first_tool(preset: BundledTemplate) -> Option<Panel> {
    preset
        .template()
        .shared()
        .layout
        .primary
        .iter()
        .find_map(|entry| match entry {
            WorkspacePanel::Application(Tool::PixelBoard) => Some(Panel::Board),
            WorkspacePanel::Application(Tool::Checklist) => Some(Panel::List),
            _ => None,
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Home,
    Create,
    Join,
    SaveIdentity,
    RestoreIdentity,
    SaveDraft,
    RecoverDraft,
    RevealDraft,
    DeleteDraft,
    ConfirmDeleteDraft,
    Preset(BundledTemplate),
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
    Discard,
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
    Disconnected {
        peer: String,
        reason: String,
    },
}

#[derive(Clone, Copy)]
enum Sharing {
    Off,
    Pending,
    Active,
}

impl Sharing {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        if snapshot.board.is_some() || snapshot.list.is_some() {
            Self::Active
        } else if snapshot.board_allowed || snapshot.list_allowed {
            Self::Pending
        } else {
            Self::Off
        }
    }
}

impl Stage {
    // Only static, content-free labels may leave the Rooms panel.
    fn shell_status(&self, sharing: Sharing) -> Option<&'static str> {
        match self {
            Self::Chat(_) => Some(match sharing {
                Sharing::Off => "Connected · Chat only",
                Sharing::Pending => "Connected · App sharing pending",
                Sharing::Active => "Connected · Sharing apps",
            }),
            Self::Disconnected { .. } => Some("Disconnected"),
            _ => None,
        }
    }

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
    binding: Option<Binding>,
    stage: Stage,
    name: Entity<InputState>,
    ip: Entity<InputState>,
    card: Entity<InputState>,
    invite: Entity<InputState>,
    message: Entity<InputState>,
    apps: apps::Apps,
    sharing: Sharing,
    lines: VecDeque<RoomLine>,
    status: Option<String>,
    keyboard: Option<keys::Target>,
    preset: BundledTemplate,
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
        let rooms = Self {
            service: Service::new(runtime),
            identity: identity::Identity::new(runtime),
            binding: None,
            stage: Stage::Home,
            name: cx.new(|cx| InputState::new(window, cx)),
            ip: cx.new(|cx| InputState::new(window, cx)),
            card: cx.new(|cx| InputState::new(window, cx)),
            invite: cx.new(|cx| InputState::new(window, cx).masked(true)),
            message,
            apps: apps::Apps::new(window, cx),
            sharing: Sharing::Off,
            lines: VecDeque::new(),
            status: None,
            keyboard: None,
            preset: BundledTemplate::Classic,
        };
        rooms.subscribe_room_fields(window, cx);
        rooms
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
        self.keyboard = None;
        if matches!(self.stage, Stage::Chat(_) | Stage::Disconnected { .. }) {
            self.apps.tab = None;
            return;
        }
        self.discard(window, cx);
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if self.stage.active() {
            self.service.leave();
        }
        self.reset(window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.identity.discard_result();
        self.binding = None;
        self.preset = BundledTemplate::Classic;
        self.stage = Stage::Home;
        self.lines.clear();
        self.status = None;
        self.keyboard = None;
        self.apps.reset(window, cx);
        self.sharing = Sharing::Off;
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
        if matches!(self.stage, Stage::Home) && self.identity.busy().is_some() {
            if action == Action::Cancel {
                self.identity.discard_result();
            }
            return Ok(());
        }
        if let Some(recovery) = &self.identity.recovery {
            match (action, recovery) {
                (Action::RevealDraft, Recovery::Review(b)) => {
                    self.identity.draft(&self.service, Request::Reveal(*b))?;
                }
                (Action::DeleteDraft, Recovery::Visible(b, text)) => {
                    self.identity.recovery = Some(Recovery::ConfirmDelete(*b, text.clone()));
                }
                (Action::ConfirmDeleteDraft, Recovery::ConfirmDelete(b, text)) => {
                    self.identity
                        .draft(&self.service, Request::Delete(*b, text.clone()))?;
                }
                (Action::Cancel, _) => self.identity.discard_result(),
                _ => {}
            }
            return Ok(());
        }
        match (action, &self.stage) {
            (Action::RecoverDraft, Stage::Home) => {
                self.identity.draft(&self.service, Request::Inspect)?;
            }
            (Action::SaveDraft, Stage::Chat(_) | Stage::Disconnected { .. })
                if self.apps.tab.is_none() =>
            {
                let binding = self.binding.ok_or("No authenticated room is available.")?;
                let value = self.message.read(cx).value();
                if !iarsee_room_core::printable(&value, 4096) {
                    return Err(
                        "Enter a draft of 1–4096 UTF-8 bytes without control characters.".into(),
                    );
                }
                self.identity.draft(
                    &self.service,
                    Request::Save(binding, Zeroizing::new(value.to_string())),
                )?;
            }
            (Action::Preset(preset), Stage::Create | Stage::Join) => self.preset = preset,
            (Action::SaveIdentity, Stage::Home) => {
                self.identity
                    .start(identity::Operation::Save, &self.service)?;
            }
            (Action::RestoreIdentity, Stage::Home) => {
                self.identity
                    .start(identity::Operation::Restore, &self.service)?;
            }
            (Action::Create | Action::Join, Stage::Chat(_)) => {
                return Err("Leave the current room before starting another.".into());
            }
            (Action::Create | Action::Join, Stage::Disconnected { .. }) => {
                return Err("Discard the disconnected room before starting another.".into());
            }
            (Action::Create | Action::Join, Stage::Home) => {
                self.reset(window, cx);
                self.stage = if action == Action::Create {
                    Stage::Create
                } else {
                    Stage::Join
                };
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
                    Stage::Create
                } else {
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
            (Action::Cancel, Stage::Home | Stage::Chat(_) | Stage::Disconnected { .. }) => {}
            (Action::Cancel, _) => {
                self.discard(window, cx);
                self.status = Some("Room cancelled.".into());
            }
            (Action::Leave, Stage::Chat(_)) => {
                self.discard(window, cx);
                self.status = Some("You left the room.".into());
            }
            (Action::Discard, Stage::Disconnected { .. }) => {
                self.discard(window, cx);
            }
            _ => {}
        }
        Ok(())
    }
}

impl Iarsee {
    fn room_visible(&self) -> bool {
        self.overlay == Some(Overlay::Rooms) && self.ws.results.is_none()
    }

    pub(super) fn hidden_room_status(&self) -> Option<&'static str> {
        if self.room_visible() {
            return None;
        }
        self.rooms.stage.shell_status(self.rooms.sharing)
    }

    pub(super) fn room_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.room_visible() {
            return;
        }
        if action == Action::Home {
            return;
        }
        let order_before = self.rooms.focus_order();
        let stage = std::mem::discriminant(&self.rooms.stage);
        let tab = self.rooms.apps.tab;
        self.rooms.status = None;
        if let Err(error) = self.rooms.action(action, window, cx) {
            self.rooms.status = Some(error);
        }
        if stage != std::mem::discriminant(&self.rooms.stage)
            || tab != self.rooms.apps.tab
            || self.rooms.status.is_some()
        {
            self.dialog_scroll = ScrollHandle::default();
        }
        self.update_room_focus(action, &order_before, window, cx);
        cx.notify();
    }

    pub(super) fn poll_rooms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.room_visible();
        let rooms = &mut self.rooms;
        let initial_stage = std::mem::discriminant(&rooms.stage);
        let current = visible
            && (matches!(rooms.stage, Stage::Home)
                || (rooms.identity.saving_draft()
                    && matches!(rooms.stage, Stage::Chat(_) | Stage::Disconnected { .. })));
        let awaited = rooms.identity.busy().is_some();
        let stored = rooms
            .identity
            .poll(&mut rooms.service, &mut rooms.status, current);
        let mut changed = stored;
        if stored && current && awaited {
            self.dialog_scroll = ScrollHandle::default();
            if matches!(rooms.stage, Stage::Home) {
                rooms.keyboard = None;
                window.focus(&self.panel_focus, cx);
            }
        }
        while let Some(event) = rooms.service.poll() {
            match (event, &rooms.stage) {
                (Event::Invitation(invite), Stage::StartingHost) => {
                    rooms.stage = Stage::Waiting(invite);
                    rooms.keyboard = None;
                }
                (Event::Connected(name), Stage::Waiting(_) | Stage::Connecting) => {
                    rooms.binding = rooms
                        .service
                        .session_binding()
                        .map(crate::peers::identity::draft::binding);
                    rooms.stage = Stage::Chat(name);
                    rooms.apps.tab = first_tool(rooms.preset);
                    rooms.status = None;
                    rooms.keyboard = None;
                    if visible && rooms.apps.tab.is_none() {
                        rooms
                            .message
                            .update(cx, |state, cx| state.focus(window, cx));
                    }
                }
                (Event::Text(text), Stage::Chat(_)) => rooms.line(LineSource::Peer, text),
                (Event::Submitted(id), Stage::Chat(_)) => rooms.delivery(id, Delivery::Sent),
                (Event::Acknowledged(id), Stage::Chat(_)) => {
                    rooms.delivery(id, Delivery::Delivered)
                }
                (Event::Apps(snapshot), Stage::Chat(_)) => {
                    rooms.sharing = Sharing::from_snapshot(&snapshot);
                    rooms.apps.apply(*snapshot, window, cx);
                    let draft = keys::Target::Input(keys::Field::Item);
                    if visible
                        && rooms.keyboard == Some(draft)
                        && !rooms.focus_order().contains(&draft)
                    {
                        rooms.keyboard = None;
                        window.focus(&self.panel_focus, cx);
                    }
                }
                (Event::Ended(reason), Stage::Chat(peer)) => {
                    rooms.stage = Stage::Disconnected {
                        peer: peer.clone(),
                        reason,
                    };
                    rooms.status = None;
                    rooms.keyboard = None;
                    rooms.apps.reset(window, cx);
                    rooms.sharing = Sharing::Off;
                    if visible {
                        window.focus(&self.panel_focus, cx);
                    }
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
        if visible && initial_stage != std::mem::discriminant(&rooms.stage) {
            self.dialog_scroll = ScrollHandle::default();
        }
        if changed {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PRESETS, Panel, Sharing, Snapshot, Stage, first_tool};

    #[test]
    fn presets_only_select_the_initial_tab() {
        assert_eq!(
            PRESETS.map(first_tool),
            [None, Some(Panel::Board), Some(Panel::List)]
        );
        for preset in PRESETS {
            assert!(preset.template().shared().permission_requests.is_empty());
        }
    }

    #[test]
    fn shell_reports_only_connection_and_sharing_state() {
        let chat = Stage::Chat("private name".into());
        let mut snapshot = Snapshot::default();
        let status = |snapshot: &Snapshot| chat.shell_status(Sharing::from_snapshot(snapshot));
        assert_eq!(status(&snapshot), Some("Connected · Chat only"));
        snapshot.board_allowed = true;
        assert_eq!(status(&snapshot), Some("Connected · App sharing pending"));
        snapshot.board = Some([0; 256]);
        assert_eq!(status(&snapshot), Some("Connected · Sharing apps"));
        snapshot.board = None;
        snapshot.list_allowed = true;
        snapshot.list = Some(vec![Some(("private item".into(), false))]);
        assert_eq!(status(&snapshot), Some("Connected · Sharing apps"));

        let ended = Stage::Disconnected {
            peer: "private name".into(),
            reason: "private reason".into(),
        };
        assert_eq!(ended.shell_status(Sharing::Active), Some("Disconnected"));
        assert_eq!(Stage::Home.shell_status(Sharing::Off), None);
        assert_eq!(
            Stage::Waiting("invite".into()).shell_status(Sharing::Off),
            None
        );
    }
}
