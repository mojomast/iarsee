//! Native LAN rooms have their own inputs and transient state.
use super::*;
use crate::native::{EndReason, Event, Panel, Service, Snapshot, inspect_card, inspect_invite};
use crate::peers::identity::copies::{self, Content, Request, Slot};
use iarsee_delivery::{
    Binding,
    transcript::{Line, Source},
};
use iarsee_workspaces::{Application as Tool, BundledTemplate, Panel as WorkspacePanel};
use identity::Recovery;
use std::{collections::VecDeque, net::Ipv4Addr};
use zeroize::Zeroizing;

mod apps;
mod companion;
mod custom;
mod groups;
mod identity;
mod keys;
mod mailbox;
mod outbox;
mod personal;
mod studio;
mod template;
pub(crate) use keys::bind_room_keys;
mod view;

const CHAT_PAGE: usize = 8;
const CHAT_LIMIT: usize = 128;
const RECEIPTS_FULL: &str = "Send paused at 64 unconfirmed messages. Your draft is still here. Try again after a receipt arrives.";

const PRESETS: [BundledTemplate; 4] = [
    BundledTemplate::Classic,
    BundledTemplate::CreativeStudio,
    BundledTemplate::Developer,
    BundledTemplate::Friends,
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
    SaveChat,
    Outbox(outbox::Op),
    Groups(groups::Op),
    Mailbox(mailbox::Op),
    Layout(personal::Op),
    Recover(Slot),
    RevealCopy,
    ChatPage(usize),
    DeleteCopy,
    ConfirmDeleteCopy,
    ReviewUnconfirmed,
    ReviewChat,
    HostAgain,
    JoinAgain,
    PreviousChat,
    Preset(BundledTemplate),
    WorkspaceOptions,
    LiveStudio,
    CopyTemplate,
    ReviewTemplate,
    UseTemplate(BundledTemplate),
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
    Companion(Panel, [u8; 16]),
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
    Template {
        joining: bool,
        suggestion: BundledTemplate,
    },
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
        reason: EndReason,
        reviewing: bool,
    },
}

#[derive(Clone, Copy)]
enum Sharing {
    Off,
    Pending,
    Active,
}

impl Sharing {
    fn with_studio(self, phase: Option<iarsee_native::studio::Phase>, pending: bool) -> Self {
        match (self, phase, pending) {
            (Self::Active, _, _) | (_, Some(iarsee_native::studio::Phase::Active), _) => {
                Self::Active
            }
            (_, Some(_), _) | (_, _, true) => Self::Pending,
            _ => self,
        }
    }

    fn from_snapshot(snapshot: &Snapshot, changing: bool) -> Self {
        if snapshot.board.is_some() || snapshot.list.is_some() {
            Self::Active
        } else if changing
            || snapshot.board_allowed
            || snapshot.list_allowed
            || snapshot.pending(Panel::Board)
            || snapshot.pending(Panel::List)
        {
            Self::Pending
        } else {
            Self::Off
        }
    }
}

impl Stage {
    // Only static, content-free labels may leave the Rooms panel.
    fn shell_status(&self, sharing: Sharing, unread: bool) -> Option<&'static str> {
        match self {
            Self::Chat(_) if unread => Some(match sharing {
                Sharing::Off => "Unread · Connected · Chat only",
                Sharing::Pending => "Unread · Connected · App sharing pending",
                Sharing::Active => "Unread · Connected · Sharing apps",
            }),
            Self::Chat(_) => Some(match sharing {
                Sharing::Off => "Connected · Chat only",
                Sharing::Pending => "Connected · App sharing pending",
                Sharing::Active => "Connected · Sharing apps",
            }),
            Self::Disconnected { .. } if unread => Some("Unread · Disconnected"),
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
    Sending,
    Sent,
    Delivered,
}

impl Delivery {
    fn label(self, disconnected: bool) -> &'static str {
        match (self, disconnected) {
            (Self::Delivered, _) => "Delivered to device",
            (Self::Queued | Self::Sending, true) => "Submission unconfirmed",
            (Self::Sent, true) => "Sent · Delivery unconfirmed",
            (Self::Queued, false) => "Queued · Waiting to send",
            (Self::Sending, false) => "Sending · Write in progress",
            (Self::Sent, false) => "Sent · Awaiting device receipt",
        }
    }
}

enum LineSource {
    Peer,
    Local { id: u64, delivery: Delivery },
}

struct RoomLine {
    source: LineSource,
    text: String,
}

impl RoomLine {
    fn snapshot(&self) -> Line {
        let source = match self.source {
            LineSource::Peer => Source::Peer,
            LineSource::Local {
                delivery: Delivery::Delivered,
                ..
            } => Source::LocalDelivered,
            LineSource::Local {
                delivery: Delivery::Queued | Delivery::Sending,
                ..
            } => Source::LocalQueued,
            LineSource::Local {
                delivery: Delivery::Sent,
                ..
            } => Source::LocalUnconfirmed,
        };
        Line {
            source,
            text: Zeroizing::new(self.text.clone()),
        }
    }

    fn unconfirmed(&self) -> Option<Delivery> {
        match self.source {
            LineSource::Local { delivery, .. } if delivery != Delivery::Delivered => Some(delivery),
            _ => None,
        }
    }
}

// Keep room for incoming chat even if the UI has not drained receipts yet.
fn can_queue_line(lines: &VecDeque<RoomLine>) -> bool {
    lines
        .iter()
        .filter(|line| line.unconfirmed().is_some())
        .count()
        < CHAT_LIMIT / 2
}

fn retain_line(lines: &mut VecDeque<RoomLine>, source: LineSource, text: String) {
    if lines.len() == CHAT_LIMIT {
        // Admission reserves at least half the transcript for ordinary history.
        let oldest = lines
            .iter()
            .position(|line| line.unconfirmed().is_none())
            .expect("room for confirmed or incoming lines");
        lines.remove(oldest);
    }
    lines.push_back(RoomLine { source, text });
}

fn record_delivery(lines: &mut VecDeque<RoomLine>, id: u64, next: Delivery) -> bool {
    for line in lines.iter_mut().rev() {
        if let LineSource::Local {
            id: line_id,
            delivery,
        } = &mut line.source
            && *line_id == id
        {
            if next <= *delivery {
                return false;
            }
            *delivery = next;
            return true;
        }
    }
    false
}

// Keep page boundaries stable while live text and receipts continue to arrive.
struct ChatReview {
    lines: Vec<Line>,
    page: usize,
}

impl ChatReview {
    fn open(lines: &VecDeque<RoomLine>, unread: &mut bool) -> Option<Self> {
        if lines.is_empty() {
            return None;
        }
        let lines: Vec<_> = lines.iter().map(RoomLine::snapshot).collect();
        let page = review_start(&lines, unread);
        Some(Self { lines, page })
    }

    fn navigate(&mut self, action: Action) {
        if let Action::ChatPage(page) = action
            && page < self.lines.len().div_ceil(CHAT_PAGE)
        {
            self.page = page;
        }
    }
}

// Only an explicit review consumes the local hint. Newer outgoing messages
// may have pushed even the newest peer message beyond the first page.
fn review_start(lines: &[Line], unread: &mut bool) -> usize {
    if std::mem::take(unread) {
        return lines
            .iter()
            .rev()
            .position(|line| line.source == Source::Peer)
            .unwrap_or(0)
            / CHAT_PAGE;
    }
    0
}

// Never reuse the previous session's local message IDs or composer. In
// particular a receipt for message 1 in a new session cannot settle an old 1.
struct PreviousChat {
    lines: Vec<Line>,
    draft: Zeroizing<String>,
    page: Option<usize>,
    unread: bool,
}

impl PreviousChat {
    fn capture(lines: &mut VecDeque<RoomLine>, draft: &str, unread: bool) -> Option<Self> {
        if lines.is_empty() && draft.is_empty() {
            return None;
        }
        Some(Self {
            lines: lines.drain(..).map(|line| line.snapshot()).collect(),
            draft: Zeroizing::new(draft.to_owned()),
            page: None,
            unread,
        })
    }
}

pub(super) struct Rooms {
    service: Service,
    runtime: tokio::runtime::Handle,
    outbox: Option<Box<outbox::Screen>>,
    groups: groups::Panel,
    mailbox: mailbox::Panel,
    unconfirmed_save: Option<outbox::LocalWrite>,
    layout_review: Option<personal::Review>,
    preferred_view: Option<([u8; 32], BundledTemplate)>,
    identity: identity::Identity,
    binding: Option<Binding>,
    retry_peer: Option<String>,
    previous: Option<PreviousChat>,
    chat_review: Option<ChatReview>,
    stage: Stage,
    name: Entity<InputState>,
    ip: Entity<InputState>,
    card: Entity<InputState>,
    invite: Entity<InputState>,
    message: Entity<InputState>,
    apps: apps::Apps,
    studio: Option<iarsee_native::studio::Snapshot>,
    studio_open: bool,
    studio_pending: bool,
    custom: custom::Custom,
    workspace_open: bool,
    suggestion: Option<iarsee_workspaces::Template>,
    unread: bool,
    lines: VecDeque<RoomLine>,
    status: Option<String>,
    keyboard: Option<keys::Target>,
    inline_controls: keys::InlineControls,
    preset: BundledTemplate,
}

fn check_definition_access(
    stage: &Stage,
    protected_view_open: bool,
    saved_owner: Option<[u8; 32]>,
    owner: [u8; 32],
) -> Result<(), String> {
    if !matches!(stage, Stage::Home) || protected_view_open {
        return Err("Finish the current LAN Rooms activity first.".into());
    }
    if saved_owner != Some(owner) {
        return Err("Save or restore the matching device in LAN Rooms first.".into());
    }
    Ok(())
}

impl Rooms {
    fn sharing(&self) -> Sharing {
        self.apps
            .sharing()
            .with_studio(self.studio.as_ref().map(|s| s.phase), self.studio_pending)
    }

    // The coordinator rechecks this on completion, including while its own
    // worker still holds the storage slot.
    pub(super) fn definition_owner(&self) -> Option<[u8; 32]> {
        self.identity.saved_owner(&self.service)
    }

    // The caller keeps the blocking worker gated until reservation succeeds.
    pub(super) fn reserve_definition_job(
        &mut self,
        owner: [u8; 32],
        job: tokio::task::AbortHandle,
    ) -> Result<(), String> {
        check_definition_access(
            &self.stage,
            self.outbox.is_some()
                || self.groups.visible()
                || self.mailbox.visible()
                || self.layout_review.is_some()
                || self.identity.recovery.is_some(),
            self.definition_owner(),
            owner,
        )?;
        self.identity.reserve_definition_job(job)
    }

    fn can_retry(&self) -> bool {
        matches!(
            self.stage,
            Stage::Disconnected {
                reason: EndReason::Interrupted,
                reviewing: false,
                ..
            }
        ) && self.binding.is_some()
            && self.service.retry_attempts_left() > 0
            && self.service.interrupted_binding().map(copies::binding) == self.binding
    }

    fn previous_view(&self) -> Option<(&PreviousChat, usize)> {
        let previous = self.previous.as_ref()?;
        Some((previous, previous.page?))
    }

    fn can_review_chat(&self) -> bool {
        !self.lines.is_empty()
            && self.chat_review.is_none()
            && self.previous_view().is_none()
            && self.outbox.is_none()
            && self.apps.tab.is_none()
            && matches!(
                self.stage,
                Stage::Chat(_)
                    | Stage::Disconnected {
                        reviewing: false,
                        ..
                    }
            )
    }

    fn can_review_unconfirmed(&self) -> bool {
        matches!(
            self.stage,
            Stage::Disconnected {
                reason: EndReason::Interrupted,
                ..
            }
        ) && self.binding.is_some()
            && self.lines.iter().any(|line| line.unconfirmed().is_some())
    }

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
                && this.rooms.chat_review.is_none()
                && this.rooms.previous_view().is_none()
                && this.rooms.outbox.is_none()
            {
                this.room_action(Action::Send, window, cx);
            }
        })
        .detach();
        let rooms = Self {
            service: Service::new(runtime),
            runtime: runtime.clone(),
            outbox: None,
            groups: Default::default(),
            mailbox: Default::default(),
            unconfirmed_save: None,
            layout_review: None,
            preferred_view: None,
            identity: identity::Identity::new(runtime),
            binding: None,
            retry_peer: None,
            previous: None,
            chat_review: None,
            stage: Stage::Home,
            name: cx.new(|cx| InputState::new(window, cx)),
            ip: cx.new(|cx| InputState::new(window, cx)),
            card: cx.new(|cx| InputState::new(window, cx)),
            invite: cx.new(|cx| InputState::new(window, cx).masked(true)),
            message,
            apps: apps::Apps::new(window, cx),
            studio: None,
            studio_open: false,
            studio_pending: false,
            custom: Default::default(),
            workspace_open: false,
            suggestion: None,
            unread: false,
            lines: VecDeque::new(),
            status: None,
            keyboard: None,
            inline_controls: Default::default(),
            preset: BundledTemplate::Classic,
        };
        rooms.subscribe_room_fields(window, cx);
        rooms
    }

    fn clear_setup(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        for input in [&self.name, &self.ip, &self.card] {
            input.update(cx, |state, cx| *state = InputState::new(window, cx));
        }
        self.invite.update(cx, |state, cx| {
            *state = InputState::new(window, cx).masked(true);
        });
    }

    fn clear_composer(&self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.message
            .update(cx, |state, cx| *state = InputState::new(window, cx));
    }

    fn back_to_interruption(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if let Some(peer) = self.retry_peer.take() {
            self.service.cancel_retry();
            self.clear_setup(window, cx);
            self.keyboard = None;
            self.stage = Stage::Disconnected {
                peer,
                reason: EndReason::Interrupted,
                reviewing: false,
            };
            self.status =
                Some("Reconnect cancelled. Your previous chat and draft are unchanged.".into());
        }
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.groups.close();
        self.mailbox.close();
        self.forget_studio_review();
        self.inline_controls.clear();
        self.studio_open = false;
        self.workspace_open = false;
        self.apps.close_companions();
        let closing_outbox = self.outbox.is_some();
        self.close_outbox(window, cx);
        self.identity.discard_result();
        self.keyboard = None;
        self.back_to_interruption(window, cx);
        self.chat_review = None;
        if let Some(previous) = &mut self.previous {
            previous.page = None;
        }
        if let Stage::Disconnected { reviewing, .. } = &mut self.stage {
            *reviewing = false;
        }
        if matches!(self.stage, Stage::Chat(_) | Stage::Disconnected { .. }) {
            self.apps.tab = None;
            return;
        }
        let notice = closing_outbox.then(|| self.status.take()).flatten();
        self.discard(window, cx);
        self.status = notice;
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if !matches!(self.stage, Stage::Home) {
            self.identity.offline_review.forget();
        }
        self.service.leave();
        self.reset(window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.reset_extensions();
        self.outbox = None;
        self.layout_review = None;
        self.identity.discard_result();
        self.binding = None;
        self.retry_peer = None;
        self.previous = None;
        self.chat_review = None;
        self.preset = BundledTemplate::Classic;
        self.stage = Stage::Home;
        self.unread = false;
        self.lines.clear();
        self.status = None;
        self.keyboard = None;
        self.apps.reset(window, cx);
        self.clear_setup(window, cx);
        self.clear_composer(window, cx);
    }

    fn reset_extensions(&mut self) {
        self.inline_controls.clear();
        self.custom.reset();
        self.suggestion = None;
        self.studio = None;
        self.studio_pending = false;
        self.studio_open = false;
        self.workspace_open = false;
    }

    fn initial_tab(&self) -> Option<Panel> {
        if self.custom.template().is_some() {
            self.custom.first()
        } else {
            first_tool(self.preset)
        }
    }

    fn room_controls_visible(&self) -> bool {
        self.chat_review.is_none()
            && !self.groups.visible()
            && !self.mailbox.visible()
            && self.layout_review.is_none()
            && self.outbox.is_none()
            && !self
                .previous
                .as_ref()
                .is_some_and(|chat| chat.page.is_some())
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
        if self.groups.visible()
            || self.mailbox.visible()
            || matches!(action, Action::Groups(_) | Action::Mailbox(_))
        {
            if action == Action::Cancel {
                self.groups.close();
                self.mailbox.close();
            } else if self.focus_order().contains(&keys::Target::Button(action)) {
                match action {
                    Action::Groups(op) => self.group_action(op, window, cx),
                    Action::Mailbox(op) => return self.mailbox_action(op, window, cx),
                    _ => {}
                }
            }
            return Ok(());
        }
        if let Some(review) = &mut self.chat_review {
            if action == Action::Cancel {
                self.chat_review = None;
            } else {
                review.navigate(action);
            }
            return Ok(());
        }
        if let Some(previous) = &mut self.previous
            && previous.page.is_some()
        {
            match action {
                Action::ChatPage(page) if page < previous.lines.len().div_ceil(CHAT_PAGE) => {
                    previous.page = Some(page);
                }
                Action::Cancel => previous.page = None,
                _ => {}
            }
            return Ok(());
        }
        if self.retry_peer.is_some() && action == Action::Cancel {
            self.back_to_interruption(window, cx);
            return Ok(());
        }
        if matches!(self.stage, Stage::Home) && self.identity.busy().is_some() {
            if action == Action::Cancel {
                self.identity.discard_result();
            }
            return Ok(());
        }
        if let Some(recovery) = &mut self.identity.recovery {
            match (action, recovery) {
                (Action::RevealCopy, Recovery::Review(slot, b)) => {
                    let request = Request::Reveal(*slot, *b);
                    self.identity.copy(&self.service, request)?;
                }
                (Action::ChatPage(next), Recovery::Visible(_, Content::Chat(lines), page))
                    if next < lines.len().div_ceil(CHAT_PAGE) =>
                {
                    *page = next;
                }
                (Action::DeleteCopy, Recovery::Visible(b, content, _)) => {
                    self.identity.recovery = Some(Recovery::ConfirmDelete(*b, content.clone()));
                }
                (Action::ConfirmDeleteCopy, Recovery::ConfirmDelete(b, content)) => {
                    let request = Request::Delete(*b, content.clone());
                    self.identity.copy(&self.service, request)?;
                }
                (Action::Cancel, _) => self.identity.discard_result(),
                _ => {}
            }
            return Ok(());
        }
        if self.layout_review.is_some() || matches!(action, Action::Layout(_)) {
            return self.layout_action(action);
        }
        if self.outbox.is_some() || matches!(action, Action::Outbox(_)) {
            let remembered = self.identity.offline_review.remembered().is_some();
            return self.outbox_action(action, window, cx).map_err(|error| {
                if !matches!(action, Action::Outbox(outbox::Op::QueueText)) {
                    self.identity.offline_review.forget();
                    if remembered {
                        return format!("{error} Comparison forgotten. Check the outbox details on the next open.");
                    }
                }
                error
            });
        }
        match (action, &self.stage) {
            (Action::ReviewChat, _) if self.can_review_chat() => {
                self.chat_review = ChatReview::open(&self.lines, &mut self.unread);
            }
            (
                Action::PreviousChat,
                Stage::Chat(_)
                | Stage::Disconnected {
                    reviewing: false, ..
                },
            ) if self.apps.tab.is_none() => {
                if let Some(previous) = &mut self.previous {
                    previous.page = Some(review_start(&previous.lines, &mut previous.unread));
                }
            }
            (Action::HostAgain | Action::JoinAgain, Stage::Disconnected { peer, .. })
                if self.can_retry() =>
            {
                if self.identity.busy().is_some() {
                    return Err("Wait for the protected save to finish before reconnecting.".into());
                }
                self.retry_peer = Some(peer.clone());
                self.clear_setup(window, cx);
                self.preset = BundledTemplate::Classic;
                self.stage = if action == Action::HostAgain {
                    Stage::Create
                } else {
                    Stage::Join
                };
            }
            (Action::Recover(slot), Stage::Home) => {
                self.identity.copy(&self.service, Request::Inspect(slot))?;
            }
            (
                Action::SaveChat,
                Stage::Chat(_)
                | Stage::Disconnected {
                    reviewing: false, ..
                },
            ) if self.apps.tab.is_none() => {
                let binding = self.binding.ok_or("No authenticated room is available.")?;
                if self.lines.is_empty() {
                    return Err("There are no chat messages to save.".into());
                }
                let chat = Content::Chat(self.lines.iter().map(RoomLine::snapshot).collect());
                self.identity
                    .copy(&self.service, Request::Save(binding, chat))?;
            }
            (
                Action::SaveDraft,
                Stage::Chat(_)
                | Stage::Disconnected {
                    reviewing: false, ..
                },
            ) if self.apps.tab.is_none() => {
                let binding = self.binding.ok_or("No authenticated room is available.")?;
                let value = self.message.read(cx).value();
                if !iarsee_room_core::printable(&value, 4096) {
                    return Err(
                        "Enter a draft of 1–4096 UTF-8 bytes without control characters.".into(),
                    );
                }
                self.identity.copy(
                    &self.service,
                    Request::Save(binding, Content::Draft(Zeroizing::new(value.to_string()))),
                )?;
            }
            (Action::LiveStudio, Stage::Chat(_)) => {
                self.studio_open = !self.studio_open;
                self.workspace_open = false;
            }
            (Action::WorkspaceOptions, Stage::Create | Stage::Join | Stage::Chat(_))
                if self.retry_peer.is_none() =>
            {
                self.workspace_open = !self.workspace_open;
                self.studio_open = false;
            }
            (Action::Preset(preset), Stage::Create | Stage::Join) if self.retry_peer.is_none() => {
                self.custom.reset();
                self.preset = preset
            }
            (Action::CopyTemplate, Stage::Create | Stage::Join) if self.retry_peer.is_none() => {
                let text = match self.custom.template() {
                    Some(t) => {
                        String::from_utf8(t.export_json().map_err(|_| "Invalid workspace.")?)
                            .map_err(|_| "Invalid workspace.")?
                    }
                    None => template::export(self.preset)?,
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.status = Some(format!(
                    "{} template copied as JSON. Clipboard history may keep a copy.",
                    if self.custom.template().is_some() {
                        "Custom"
                    } else {
                        self.preset.name()
                    }
                ));
            }
            (Action::ReviewTemplate, Stage::Create | Stage::Join) if self.retry_peer.is_none() => {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                self.stage = Stage::Template {
                    joining: matches!(self.stage, Stage::Join),
                    suggestion: template::review(text.as_deref().unwrap_or_default())?,
                };
            }
            (_, Stage::Template { suggestion, .. }) => {
                if action == Action::UseTemplate(*suggestion) {
                    self.custom.reset();
                }
                self.stage.finish_template(action, &mut self.preset);
            }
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
                self.preset = self.starting_view();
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
                let fingerprint = if self.retry_peer.is_some() {
                    self.service.review_retry_card(&card)?
                } else {
                    inspect_card(&card)?
                };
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
                let preview = if self.retry_peer.is_some() {
                    self.service.review_retry_invite(&invite)?
                } else {
                    inspect_invite(&invite)?
                };
                self.stage = Stage::ReviewHost {
                    name,
                    invite,
                    preview,
                };
            }
            (Action::ConfirmGuest, Stage::ReviewGuest { name, ip, card, .. }) => {
                if self.retry_peer.is_some() {
                    self.service.retry_host(name, &ip.to_string(), card)?;
                } else {
                    self.service.host(name, &ip.to_string(), card)?;
                }
                self.stage = Stage::StartingHost;
                self.clear_setup(window, cx);
            }
            (Action::ConfirmHost, Stage::ReviewHost { name, invite, .. }) => {
                if self.retry_peer.is_some() {
                    self.service.retry_join(name, invite)?;
                } else {
                    self.service.join(name, invite)?;
                }
                self.stage = Stage::Connecting;
                self.clear_setup(window, cx);
            }
            (Action::Edit, Stage::ReviewGuest { .. } | Stage::ReviewHost { .. }) => {
                self.stage = if matches!(self.stage, Stage::ReviewGuest { .. }) {
                    Stage::Create
                } else {
                    Stage::Join
                };
            }
            (Action::CopyInvite, Stage::Waiting(invite)) => {
                inspect_invite(invite)?;
                cx.write_to_clipboard(ClipboardItem::new_string(invite.clone()));
                self.status = Some("Invitation copied. Share it privately with your guest.".into());
            }
            (Action::Send, Stage::Chat(_)) if self.apps.tab.is_none() => {
                let text = self.message.read(cx).value().trim().to_owned();
                if !text.is_empty() {
                    if !can_queue_line(&self.lines) {
                        return Err(RECEIPTS_FULL.into());
                    }
                    let id = self.service.send(&text).map_err(|error| {
                        format!("Send failed. Your draft is still here. {error}")
                    })?;
                    retain_line(
                        &mut self.lines,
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
                | Action::Companion(..)
                | Action::SelectColor(_)
                | Action::Paint(..)
                | Action::AddItem
                | Action::ToggleItem(_)
                | Action::ClearItem(_),
                Stage::Chat(_),
            ) => self.apps.action(action, &mut self.service, window, cx)?,
            (Action::ReviewUnconfirmed, _) if self.can_review_unconfirmed() => {
                if let Stage::Disconnected { reviewing, .. } = &mut self.stage {
                    *reviewing = true;
                }
            }
            (Action::Cancel, Stage::Disconnected { .. }) => {
                if let Stage::Disconnected { reviewing, .. } = &mut self.stage {
                    *reviewing = false;
                }
            }
            (Action::Cancel, Stage::Home | Stage::Chat(_)) => {}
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
        let unread =
            self.rooms.unread || self.rooms.previous.as_ref().is_some_and(|chat| chat.unread);
        self.rooms.stage.shell_status(self.rooms.sharing(), unread)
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
            || matches!(action, Action::Outbox(op) if op != outbox::Op::Toggle)
            || matches!(action, Action::Layout(op) if !matches!(op, personal::Op::Select(_)))
            || matches!(
                action,
                Action::ChatPage(_)
                    | Action::DeleteCopy
                    | Action::Cancel
                    | Action::ReviewUnconfirmed
                    | Action::ReviewChat
                    | Action::PreviousChat
            )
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
        if !visible {
            rooms.apps.close_companions();
        }
        let initial_stage = std::mem::discriminant(&rooms.stage);
        let current = visible
            && (matches!(rooms.stage, Stage::Home)
                || (rooms.identity.active_copy().is_some()
                    && matches!(rooms.stage, Stage::Chat(_) | Stage::Disconnected { .. })));
        let awaited = rooms.identity.busy().is_some();
        let device_before = awaited.then(|| rooms.service.device_pin());
        let stored = rooms
            .identity
            .poll(&mut rooms.service, &mut rooms.status, current);
        if stored && device_before.is_some_and(|old| old != rooms.service.device_pin()) {
            rooms.groups.close();
            rooms.groups.host = None;
            rooms.mailbox.close();
            rooms.mailbox = Default::default();
            rooms.apps.placements = companion::Placements::default();
            rooms.preferred_view = None;
            rooms.layout_review = None;
        }
        let mut changed = rooms.poll_layout(visible) || stored;
        let owner = rooms
            .identity
            .saved_owner(&rooms.service)
            .filter(|_| visible && rooms.identity.busy().is_none());
        if rooms.mailbox.poll_preferences(owner) {
            rooms.keyboard = None;
            changed = true;
        }
        if rooms.groups.poll(rooms.service.device_pin()) {
            rooms.keyboard = None;
            self.dialog_scroll = ScrollHandle::default();
            changed = true;
        }
        let outbox_changed = rooms.poll_outbox(visible, window, cx);
        if outbox_changed {
            let keep_cancel = visible
                && rooms
                    .outbox
                    .as_ref()
                    .is_some_and(|screen| keys::retain_cancel(rooms.keyboard, &screen.order()));
            if !keep_cancel {
                self.dialog_scroll = ScrollHandle::default();
                rooms.keyboard = None;
                if visible {
                    window.focus(&self.panel_focus, cx);
                }
            }
            changed = true;
        }
        // Retire expired setup controls even when no network event arrives.
        // Keep the original binding in Rooms for offline review and saving.
        let reviewing_retry = rooms.retry_peer.is_some()
            && matches!(
                rooms.stage,
                Stage::Create | Stage::Join | Stage::ReviewGuest { .. } | Stage::ReviewHost { .. }
            );
        if (reviewing_retry || matches!(rooms.stage, Stage::Disconnected { .. }))
            && rooms.service.interrupted_binding().is_some()
            && rooms.service.retry_attempts_left() == 0
        {
            if reviewing_retry {
                rooms.back_to_interruption(window, cx);
                rooms.status =
                    Some("Reconnect expired. The previous chat and draft are unchanged.".into());
                if visible {
                    window.focus(&self.panel_focus, cx);
                }
            }
            rooms.service.leave();
            if matches!(
                rooms.keyboard,
                Some(keys::Target::Button(Action::HostAgain | Action::JoinAgain))
            ) {
                rooms.keyboard = None;
            }
            changed = true;
        }
        if stored && current && awaited {
            self.dialog_scroll = ScrollHandle::default();
            if matches!(rooms.stage, Stage::Home) {
                rooms.keyboard = None;
                window.focus(&self.panel_focus, cx);
            }
        }
        // The worker enqueues Submitted before starting another write.
        // Sample first so this drain also covers the previous submission.
        let writing = rooms.service.sending();
        while let Some(event) = rooms.service.poll() {
            match (event, &rooms.stage) {
                (Event::Invitation(invite), Stage::StartingHost) => {
                    rooms.stage = Stage::Waiting(invite);
                    rooms.keyboard = None;
                }
                (Event::Connected(name), Stage::Waiting(_) | Stage::Connecting) => {
                    let retried = rooms.retry_peer.take().is_some();
                    if retried {
                        let draft = rooms.message.read(cx).value();
                        rooms.previous =
                            PreviousChat::capture(&mut rooms.lines, &draft, rooms.unread);
                        rooms.clear_composer(window, cx);
                    }
                    rooms.binding = rooms.service.session_binding().map(copies::binding);
                    rooms.unread = false;
                    rooms.stage = Stage::Chat(name);
                    rooms.apps.tab = rooms.initial_tab();
                    rooms.workspace_open = false;
                    rooms.status = retried.then(|| {
                        "Reconnected. No messages were resent. Apps require new approvals.".into()
                    });
                    rooms.keyboard = None;
                    if visible && rooms.apps.tab.is_none() {
                        rooms
                            .message
                            .update(cx, |state, cx| state.focus(window, cx));
                    }
                }
                (Event::Text(text), Stage::Chat(_)) => {
                    retain_line(&mut rooms.lines, LineSource::Peer, text);
                    rooms.unread = true;
                }
                (Event::Submitted(id), Stage::Chat(_)) => {
                    record_delivery(&mut rooms.lines, id, Delivery::Sent);
                }
                (Event::Acknowledged(id), Stage::Chat(_)) => {
                    record_delivery(&mut rooms.lines, id, Delivery::Delivered);
                    if rooms.status.as_deref() == Some(RECEIPTS_FULL)
                        && can_queue_line(&rooms.lines)
                    {
                        rooms.status = None;
                    }
                }
                (Event::Workspace(template), Stage::Chat(_)) => {
                    // Never swap a pending review under the user's pointer.
                    if rooms.suggestion.is_none() {
                        rooms.suggestion = Some(template);
                    } else {
                        rooms.status = Some("Another workspace arrived while a review was pending. Ask your peer to resend it after review.".into());
                    }
                }
                (Event::Studio(snapshot), Stage::Chat(_)) => {
                    let key = |s: &iarsee_native::studio::Snapshot| (s.instance, s.phase);
                    if rooms.studio_open
                        && matches!(rooms.keyboard, Some(keys::Target::Inline(..)))
                        && rooms.studio.as_ref().map(key) != snapshot.as_deref().map(key)
                    {
                        rooms.keyboard = Some(keys::Target::Button(Action::LiveStudio));
                    }
                    rooms.studio_pending = rooms.service.studio_pending();
                    rooms.studio = snapshot.map(|state| *state);
                }
                (Event::StudioError(error), Stage::Chat(_)) => {
                    if visible && rooms.studio_open {
                        self.dialog_scroll.set_offset(point(px(0.), px(0.)));
                    }
                    rooms.studio_pending = rooms.service.studio_pending();
                    rooms.status = Some(error);
                }
                (Event::Apps(snapshot), Stage::Chat(_)) => {
                    rooms.apps.apply(*snapshot, window, cx);
                    if visible
                        && let Some(
                            target @ (keys::Target::Input(keys::Field::Item)
                            | keys::Target::Button(Action::Companion(..))),
                        ) = rooms.keyboard
                        && !rooms.focus_order().contains(&target)
                    {
                        rooms.keyboard = None;
                        window.focus(&self.panel_focus, cx);
                    }
                }
                (Event::Ended(reason), Stage::Chat(peer)) => {
                    if let Some(previous) = &mut rooms.previous {
                        previous.page = None;
                    }
                    rooms.stage = Stage::Disconnected {
                        peer: peer.clone(),
                        reason,
                        reviewing: false,
                    };
                    rooms.reset_extensions();
                    if !outbox_changed {
                        rooms.status = None;
                    }
                    rooms.close_outbox(window, cx);
                    rooms.keyboard = None;
                    rooms.apps.reset(window, cx);
                    if visible {
                        window.focus(&self.panel_focus, cx);
                    }
                }
                (Event::Ended(reason), stage) if stage.active() => {
                    if rooms.retry_peer.is_some() {
                        rooms.back_to_interruption(window, cx);
                        rooms.status = Some(format!(
                            "Reconnect failed. {reason} Your chat and draft are unchanged."
                        ));
                    } else {
                        rooms.reset(window, cx);
                        rooms.status = Some(reason.to_string());
                    }
                    if visible {
                        window.focus(&self.panel_focus, cx);
                    }
                }
                _ => continue,
            }
            changed = true;
        }
        if matches!(rooms.stage, Stage::Chat(_))
            && let Some(id) = writing
        {
            changed |= record_delivery(&mut rooms.lines, id, Delivery::Sending);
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
    use super::{
        Action, BundledTemplate, CHAT_PAGE, ChatReview, Delivery, EndReason, LineSource, PRESETS,
        Panel, PreviousChat, RoomLine, Sharing, Snapshot, Source, Stage, Tool, WorkspacePanel,
        can_queue_line, check_definition_access, first_tool, record_delivery, retain_line,
        review_start,
    };

    #[test]
    fn definitions_require_an_idle_room_and_the_exact_saved_owner() {
        let owner = [1; 32];
        let check = |stage, open, saved| check_definition_access(&stage, open, saved, owner);
        assert!(check(Stage::Home, false, Some(owner)).is_ok());
        assert!(check(Stage::Home, false, None).is_err());
        assert!(check(Stage::Home, false, Some([2; 32])).is_err());
        assert!(check(Stage::Home, true, Some(owner)).is_err());
        for stage in [Stage::Create, Stage::Connecting, Stage::Chat("peer".into())] {
            assert!(check(stage, false, Some(owner)).is_err());
        }
    }

    #[test]
    fn incoming_backlog_keeps_outgoing_text_until_receipt_or_interruption() {
        let mut lines = std::collections::VecDeque::new();
        for id in 1..=64 {
            assert!(can_queue_line(&lines));
            retain_line(
                &mut lines,
                LineSource::Local {
                    id,
                    delivery: Delivery::Queued,
                },
                id.to_string(),
            );
        }
        assert!(!can_queue_line(&lines));
        for n in 1..=128 {
            retain_line(&mut lines, LineSource::Peer, format!("peer {n}"));
        }
        assert_eq!(lines.len(), 128);
        assert_eq!(lines[0].text, "1");
        assert_eq!(lines[64].text, "peer 65");
        record_delivery(&mut lines, 1, Delivery::Delivered);
        record_delivery(&mut lines, 1, Delivery::Sent);
        assert!(can_queue_line(&lines));
        record_delivery(&mut lines, 2, Delivery::Sent);
        retain_line(&mut lines, LineSource::Peer, "peer 129".into());
        let old = PreviousChat::capture(&mut lines, "", true).unwrap();
        assert_eq!(old.lines[0].text.as_str(), "2");
        assert!(old.lines[0].source == Source::LocalUnconfirmed);
        assert!(old.lines[1].source == Source::LocalQueued);
        assert_eq!(old.lines.last().unwrap().text.as_str(), "peer 129");
        assert!(lines.is_empty());
    }

    #[test]
    fn reconnect_separates_old_receipts_and_unsent_text_from_new_messages() {
        let mut lines = std::collections::VecDeque::new();
        assert!(PreviousChat::capture(&mut lines, "", false).is_none());
        let only_draft = PreviousChat::capture(&mut lines, "unsent", false).unwrap();
        assert!(only_draft.lines.is_empty() && only_draft.draft.as_str() == "unsent");
        let local = |delivery| RoomLine {
            source: LineSource::Local { id: 1, delivery },
            text: "same local ID".into(),
        };
        lines.push_back(local(Delivery::Sent));
        lines.push_back(RoomLine {
            source: LineSource::Peer,
            text: "old reply".into(),
        });
        let mut old = PreviousChat::capture(&mut lines, " draft ", true).unwrap();
        assert!(lines.is_empty() && old.page.is_none());
        assert!(old.unread);
        assert_eq!(review_start(&old.lines, &mut old.unread), 0);
        assert!(!old.unread);
        lines.push_back(local(Delivery::Delivered));
        assert!(old.lines[0].source == Source::LocalUnconfirmed);
        assert!(old.lines[1].source == Source::Peer);
        assert!(old.draft.as_str() == " draft ");
        assert!(lines[0].snapshot().source == Source::LocalDelivered);
    }

    #[test]
    fn progress_cannot_downgrade_a_submission_or_receipt() {
        let mut lines = std::collections::VecDeque::from([RoomLine {
            source: LineSource::Local {
                id: 7,
                delivery: Delivery::Queued,
            },
            text: "in progress".into(),
        }]);
        assert!(!record_delivery(&mut lines, 6, Delivery::Sending));
        assert!(record_delivery(&mut lines, 7, Delivery::Sending));
        assert!(!record_delivery(&mut lines, 7, Delivery::Sending));
        assert!(lines[0].snapshot().source == Source::LocalQueued);
        assert!(record_delivery(&mut lines, 7, Delivery::Sent));
        assert!(!record_delivery(&mut lines, 7, Delivery::Sending));
        assert!(record_delivery(&mut lines, 7, Delivery::Delivered));
        assert!(!record_delivery(&mut lines, 7, Delivery::Sent));
        assert!(lines[0].snapshot().source == Source::LocalDelivered);
    }

    #[test]
    fn successive_writes_leave_only_the_second_submission_uncertain() {
        let queued = |id| RoomLine {
            source: LineSource::Local {
                id,
                delivery: Delivery::Queued,
            },
            text: format!("line {id}"),
        };
        let mut lines = std::collections::VecDeque::from([queued(1), queued(2)]);
        assert!(record_delivery(&mut lines, 1, Delivery::Sending));
        // The next progress sample was already available before draining.
        let writing = 2;
        assert!(record_delivery(&mut lines, 1, Delivery::Sent));
        assert!(record_delivery(&mut lines, writing, Delivery::Sending));
        assert!(lines[0].unconfirmed() == Some(Delivery::Sent));
        assert!(lines[1].unconfirmed() == Some(Delivery::Sending));
        let previous = PreviousChat::capture(&mut lines, "", false).unwrap();
        lines.push_back(queued(1));
        assert!(record_delivery(&mut lines, 1, Delivery::Delivered));
        assert!(previous.lines[0].source == Source::LocalUnconfirmed);
        assert!(previous.lines[1].source == Source::LocalQueued);
    }

    #[test]
    fn live_delivery_requires_a_device_receipt() {
        assert_eq!(Delivery::Queued.label(false), "Queued · Waiting to send");
        assert_eq!(
            Delivery::Sending.label(false),
            "Sending · Write in progress"
        );
        assert_eq!(
            Delivery::Sent.label(false),
            "Sent · Awaiting device receipt"
        );
        assert_eq!(Delivery::Delivered.label(false), "Delivered to device");
    }

    #[test]
    fn interrupted_messages_preserve_submission_uncertainty_and_device_receipts() {
        for (delivery, label, historical) in [
            (
                Delivery::Queued,
                "Submission unconfirmed",
                Source::LocalQueued,
            ),
            (
                Delivery::Sending,
                "Submission unconfirmed",
                Source::LocalQueued,
            ),
            (
                Delivery::Sent,
                "Sent · Delivery unconfirmed",
                Source::LocalUnconfirmed,
            ),
            (
                Delivery::Delivered,
                "Delivered to device",
                Source::LocalDelivered,
            ),
        ] {
            let line = RoomLine {
                source: LineSource::Local { id: 3, delivery },
                text: "message".into(),
            };
            assert_eq!(delivery.label(true), label);
            assert!(line.snapshot().source == historical);
            assert_eq!(
                line.unconfirmed().is_some(),
                delivery != Delivery::Delivered
            );
        }
        let peer = RoomLine {
            source: LineSource::Peer,
            text: "reply".into(),
        };
        assert!(peer.snapshot().source == Source::Peer);
        assert!(peer.unconfirmed().is_none());
    }

    #[test]
    fn presets_only_select_the_initial_tab() {
        assert_eq!(
            PRESETS.map(first_tool),
            [None, Some(Panel::Board), Some(Panel::List), None]
        );
        for preset in PRESETS {
            assert!(preset.template().shared().permission_requests.is_empty());
        }
    }

    #[test]
    fn friends_starts_in_chat_and_keeps_checklist_secondary() {
        assert_eq!(PRESETS[3], BundledTemplate::Friends);
        let template = BundledTemplate::Friends.template();
        let layout = &template.shared().layout;
        assert_eq!(layout.primary.first(), Some(&WorkspacePanel::Chat));
        assert!(
            layout
                .secondary
                .contains(&WorkspacePanel::Application(Tool::Checklist))
        );
    }

    #[test]
    fn explicit_review_finds_the_peer_and_preserves_later_unread_text() {
        let mut lines = std::collections::VecDeque::new();
        let mut unread = true;
        assert!(ChatReview::open(&lines, &mut unread).is_none());
        assert!(unread);
        lines.push_back(RoomLine {
            source: LineSource::Peer,
            text: "reply".into(),
        });
        for id in 0..CHAT_PAGE {
            lines.push_back(RoomLine {
                source: LineSource::Local {
                    id: id as u64,
                    delivery: Delivery::Sent,
                },
                text: id.to_string(),
            });
        }
        let mut review = ChatReview::open(&lines, &mut unread).unwrap();
        assert!(!unread);
        assert_eq!(review.page, 1);
        assert_eq!(ChatReview::open(&lines, &mut unread).unwrap().page, 0);
        lines.pop_front();
        lines.push_back(RoomLine {
            source: LineSource::Peer,
            text: "new".into(),
        });
        unread = true;
        review.navigate(Action::ChatPage(0));
        review.navigate(Action::ChatPage(2));
        review.navigate(Action::Send);
        assert_eq!(review.page, 0);
        assert_eq!(review.lines[0].text.as_str(), "reply");
        assert!(unread);
        let updated = ChatReview::open(&lines, &mut unread).unwrap();
        assert_eq!(updated.lines.last().unwrap().text.as_str(), "new");
        assert!(!unread);
    }

    #[test]
    fn disconnected_hint_survives_unconfirmed_message_review() {
        for reviewing in [true, false] {
            let ended = Stage::Disconnected {
                peer: "private name".into(),
                reason: EndReason::Interrupted,
                reviewing,
            };
            assert_eq!(
                ended.shell_status(Sharing::Off, true),
                Some("Unread · Disconnected")
            );
        }
    }

    #[test]
    fn studio_activity_is_visible_even_when_other_apps_are_off() {
        use Sharing::*;
        use iarsee_native::studio::Phase::{Offered, Review};
        for phase in [Review, Offered] {
            assert!(matches!(Off.with_studio(Some(phase), false), Pending));
            assert!(matches!(Active.with_studio(Some(phase), true), Active));
        }
        assert!(matches!(Off.with_studio(None, true), Pending));
        assert!(matches!(Off.with_studio(None, false), Off));
        assert!(matches!(
            Pending.with_studio(Some(iarsee_native::studio::Phase::Active), false),
            Sharing::Active
        ));
    }

    #[test]
    fn shell_reports_only_connection_sharing_and_unread_state() {
        let chat = Stage::Chat("private name".into());
        let mut snapshot = Snapshot::default();
        let status =
            |snapshot: &Snapshot| chat.shell_status(Sharing::from_snapshot(snapshot, false), false);
        assert!(matches!(
            Sharing::from_snapshot(&snapshot, true),
            Sharing::Pending
        ));
        for sharing in [Sharing::Off, Sharing::Pending, Sharing::Active] {
            let plain = chat.shell_status(sharing, false).unwrap();
            assert_eq!(
                chat.shell_status(sharing, true).unwrap(),
                format!("Unread · {plain}")
            );
        }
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
            reason: EndReason::Interrupted,
            reviewing: false,
        };
        assert_eq!(
            ended.shell_status(Sharing::Active, false),
            Some("Disconnected")
        );
        assert_eq!(Stage::Home.shell_status(Sharing::Off, true), None);
        assert_eq!(
            Stage::Waiting("invite".into()).shell_status(Sharing::Off, true),
            None
        );
    }
}
