//! A/B boundary. Only the host may produce projections. Bind every ticket to
//! the open device/session and revalidate its pin, roster, permissions, review
//! token, expiry and processing state atomically at execution. Never infer
//! authority from a button, role label, clipboard data or a comparison click.
use iarsee_room_core::group_status::{GroupStatus, RecoveryAction};
use zeroize::Zeroizing;

#[path = "setup.rs"]
pub mod setup;

pub type Fingerprint = [u8; 32];
pub type Private = Zeroizing<String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub group: [u8; 32],
    pub epoch: u64,
    pub revision: u64,
    pub local: Fingerprint,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Member,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Admin => "Administrator",
            Self::Member => "Member",
        }
    }
}

pub struct Member {
    pub name: String,
    /// Exact BasicCredential identity, independent of the display label.
    pub identity: Vec<u8>,
    pub device: Fingerprint,
    pub role: Role,
    // Per-target hints, already filtered for self and last admin.
    pub change_role: bool,
    pub remove: bool,
}

pub struct Entry {
    pub name: String,
    pub pin: Pin,
}

pub struct Message {
    pub sender: Fingerprint,
    pub sender_identity: Vec<u8>,
    pub name: String,
    pub body: Private,
    pub source: Source,
}

pub struct Source {
    pub recovered: bool,
    pub unconfirmed: bool,
}

pub struct Room {
    pub entry: Entry,
    pub status: GroupStatus,
    pub members: Vec<Member>,
    pub invite: bool,
    pub leave: bool,
    pub write: bool,
    pub mailbox: Option<Mailbox>,
    /// Bounded, authenticated, newest first. Include original author pins.
    pub recent: Vec<Message>,
    pub truncated: bool,
}

/// Explicit recovery choices supplied by the independently maintained host
/// journal. No delivery state is inferred from an empty window.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mailbox {
    pub retry: Option<u64>,
    pub inbox: bool,
    pub queued: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Join,
    Invite,
}

pub struct Review {
    pub entry: Entry,
    pub peer: Member,
    pub direction: Direction,
    /// Host-issued, single-use reference to the exact inspected material.
    pub token: [u8; 32],
    pub offered: Role,
}

pub enum Projection {
    Index {
        local: Fingerprint,
        card: Option<Private>,
        allow_setup: bool,
        saved: Vec<Entry>,
    },
    Review(Review),
    Invitation {
        entry: Entry,
        recipient: Fingerprint,
        code: Private,
    },
    Room(Room),
    Departed(Entry),
    Removed(Entry),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    SetRole(Fingerprint, Role),
    Remove(Fingerprint),
    Leave,
}

pub enum Intent {
    Load,
    Create {
        local: Fingerprint,
        name: Private,
    },
    InspectInvitation {
        local: Fingerprint,
        code: Private,
    },
    InspectCard(Private),
    Confirm {
        direction: Direction,
        token: [u8; 32],
        peer: Fingerprint,
        offered: Role,
    },
    Resume,
    Refresh,
    Reconnect,
    CatchUp,
    Receive,
    Inbox,
    Retry(u64),
    Change(Change),
    Send(Private),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    pub generation: u64,
    pub pin: Option<Pin>,
}

pub struct Request {
    pub ticket: Ticket,
    pub intent: Intent,
}

pub struct Event {
    pub ticket: Ticket,
    pub result: Result<Projection, Refusal>,
}

pub enum Refusal {
    Unavailable,
    Locked,
    Changed,
    InvalidInvitation,
    InvalidCard,
    Denied,
    LastAdmin,
    Expired,
    Offline,
    Gap,
    Removed,
    UnknownOutcome,
    Witness,
    SyncRequired,
    NoMessage,
    Busy,
}

impl Refusal {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Unavailable => {
                "Group host unavailable. Reopening requires an unlocked MLS vault, independent checkpoint review and a paired live ordering service. Direct LAN rooms remain available."
            }
            Self::Locked => "Unlock your saved device, then reload groups.",
            Self::Changed => "The group or device changed. Reload and compare fingerprints again.",
            Self::InvalidInvitation => {
                "Invitation rejected. Ask an administrator for a fresh invitation for this device."
            }
            Self::InvalidCard => {
                "Card rejected. Ask the recipient to copy their current group device card."
            }
            Self::Denied => {
                "Permission refused. Reload the roster and ask an administrator to review your role."
            }
            Self::LastAdmin => "Assign another administrator before leaving or changing this role.",
            Self::Expired => "Review expired. Start again with fresh invitation or device details.",
            Self::Offline => {
                "Connection unavailable. Check the network and reopen the saved group."
            }
            Self::Gap => {
                "History has a gap. Reopen and catch up, or request a new session if history is unavailable."
            }
            Self::Removed => {
                "This device is no longer a member. Request a fresh invitation and verify both devices again."
            }
            Self::UnknownOutcome => {
                "Outcome unknown. Do not repeat the action. Reopen and check history and membership first."
            }
            Self::Witness => {
                "Independent anchor unavailable or inconsistent. Reconcile the registered checkpoint with its custodian before reopening."
            }
            Self::SyncRequired => {
                "Membership or the pending message changed. Reload and sync before trying a new action."
            }
            Self::NoMessage => {
                "No queued message. Reopen and check again after the sender has submitted one."
            }
            Self::Busy => "Group service busy. Wait for outstanding work to finish and reload.",
        }
    }
}

/// Queue only. Err means refused before submission. Deliver one terminal
/// Event (including timeout/unknown outcome) on the UI thread for each Ok.
pub trait Backend {
    fn submit(&mut self, request: Request) -> Result<(), Refusal>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Create,
    Join,
    Invite,
    Compose,
}

impl Form {
    pub fn label(self) -> &'static str {
        match self {
            Self::Create => "Group name",
            Self::Join => "Private invitation",
            Self::Invite => "Recipient’s group device card",
            Self::Compose => "Message to the group",
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::Create => 80,
            Self::Compose => 4096,
            Self::Join | Self::Invite => 65536,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    Form(Form),
    Members(usize),
    Confirm(Change),
    History(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Setup(setup::Action),
    Load,
    Saved(usize),
    Resume,
    Copy,
    Edit(Form),
    Focus,
    Submit,
    ConfirmReview,
    Refresh,
    Reconnect,
    CatchUp,
    Receive,
    Inbox,
    Retry(u64),
    Show(Page),
    Apply(Change),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Open,
    Act(u64, Click),
}

pub struct Control(pub &'static str, pub Op);
pub const PAGE: usize = 4;

// Constrain the kind of reply as well as its ticket. Inspection can never
// become admission, even if a host accidentally routes a room snapshot here.
enum Expected {
    Index,
    Created(Fingerprint),
    Review(Direction, Fingerprint),
    Issued(Fingerprint),
    Room,
    Left,
}

impl Expected {
    fn for_request(intent: &Intent, pin: Option<Pin>) -> Self {
        match intent {
            Intent::Load => Self::Index,
            Intent::Create { local, .. } => Self::Created(*local),
            Intent::InspectInvitation { local, .. } => Self::Review(Direction::Join, *local),
            Intent::InspectCard(_) => Self::Review(
                Direction::Invite,
                pin.expect("card review in a group").local,
            ),
            Intent::Confirm {
                direction: Direction::Invite,
                peer,
                ..
            } => Self::Issued(*peer),
            Intent::Change(Change::Leave) => Self::Left,
            _ => Self::Room,
        }
    }

    fn accepts(&self, next: &Projection) -> bool {
        match (self, next) {
            (Self::Index, Projection::Index { local, saved, .. }) => {
                saved.iter().all(|e| e.pin.local == *local)
            }
            (Self::Created(local), Projection::Room(room)) => room.entry.pin.local == *local,
            (Self::Review(direction, local), Projection::Review(r)) => {
                r.direction == *direction && r.entry.pin.local == *local && r.peer.device != *local
            }
            (Self::Issued(peer), Projection::Invitation { recipient, .. }) => peer == recipient,
            (Self::Left, Projection::Departed(_)) | (Self::Room, Projection::Room(_)) => true,
            (_, Projection::Removed(_)) => !matches!(
                self,
                Self::Index | Self::Created(_) | Self::Review(Direction::Join, _)
            ),
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct Model {
    pub setup: Option<setup::Draft>,
    pub projection: Option<Projection>,
    pub page: Page,
    pub saved: usize,
    pub notice: Option<&'static str>,
    generation: u64,
    pending: Option<(Ticket, Expected)>,
    requires_reload: bool,
    open: bool,
}

impl Model {
    pub fn visible(&self) -> bool {
        self.open
    }
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    pub fn close(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    pub fn controls(&self) -> Vec<Control> {
        use Click::*;
        let mut buttons = vec![];
        if !self.open || self.waiting() {
            return buttons;
        }
        let mut add = |label, click| buttons.push(Control(label, Op::Act(self.generation, click)));
        if let Some(draft) = &self.setup {
            draft.controls(&mut add);
            return buttons;
        }
        if matches!(self.projection, None | Some(Projection::Index { .. }))
            && self.page == Page::Main
            && !self.requires_reload
        {
            add("Set up private group", Setup(setup::Action::Start));
        }
        match (&self.projection, self.page) {
            (None, _) => add("Retry group service", Load),
            (_, Page::Form(form)) => {
                add(
                    match form {
                        Form::Create => "Create group",
                        Form::Join => "Review invitation",
                        Form::Invite => "Review device",
                        Form::Compose => "Send to group",
                    },
                    Submit,
                );
                add("Edit field", Focus);
                add("Discard and go back", Show(Page::Main));
            }
            (_, Page::Confirm(change)) => {
                add("Go back", Show(Page::Main));
                add(
                    match change {
                        Change::SetRole(..) => "Confirm role change",
                        Change::Remove(_) => "Confirm removal",
                        Change::Leave => "Confirm departure",
                    },
                    Apply(change),
                );
            }
            (
                Some(Projection::Index {
                    saved,
                    card,
                    allow_setup,
                    ..
                }),
                _,
            ) => {
                if *allow_setup {
                    add("Create a group", Edit(Form::Create));
                    add("Join with invitation", Edit(Form::Join));
                }
                if card.is_some() {
                    add("Copy group card", Copy);
                }
                if self.saved > 0 {
                    add("Previous group", Saved(self.saved - 1));
                }
                if self.saved + 1 < saved.len() {
                    add("Next group", Saved(self.saved + 1));
                }
                if !saved.is_empty() {
                    add("Reopen and check membership", Resume);
                }
                add("Reload groups", Load);
            }
            (Some(Projection::Review(review)), _) => {
                add("Discard review", Load);
                add(
                    match review.direction {
                        Direction::Join => "Fingerprints match · Join",
                        Direction::Invite => "Fingerprints match · Issue invitation",
                    },
                    ConfirmReview,
                );
            }
            (Some(Projection::Invitation { .. }), _) => {
                add("Copy private invitation", Copy);
                add("Return to group", Refresh);
                add("All groups", Load);
            }
            (Some(Projection::Room(room)), Page::Main) => {
                if room.status.can_send() {
                    if room.write {
                        add("Write message", Edit(Form::Compose));
                    }
                    if let Some(mailbox) = room.mailbox {
                        if let Some(id) = mailbox.retry {
                            add("Recover pending send", Retry(id));
                        }
                        if mailbox.inbox {
                            add("Recover inbox", Inbox);
                        } else if mailbox.queued {
                            add("Receive next message", Receive);
                        }
                    }
                    if room.invite {
                        add("Invite a device", Edit(Form::Invite));
                    }
                    if room.recent.len() > PAGE {
                        add("Older messages", Show(Page::History(1)));
                    }
                }
                if !room.members.is_empty() {
                    add("Review members", Show(Page::Members(0)));
                }
                match room.status.recovery_action() {
                    Some(RecoveryAction::CatchUp) => add("Catch up", CatchUp),
                    Some(RecoveryAction::Reconnect) => add("Reconnect", Reconnect),
                    _ => {}
                }
                add(
                    if room.mailbox.is_some() {
                        "Sync membership"
                    } else {
                        "Check for updates"
                    },
                    Refresh,
                );
                if room.status.can_send() && room.leave {
                    add("Leave group…", Show(Page::Confirm(Change::Leave)));
                }
                add("All groups", Load);
            }
            (Some(Projection::Room(room)), Page::Members(i)) => {
                let m = &room.members[i];
                if i > 0 {
                    add("Previous member", Show(Page::Members(i - 1)));
                }
                if i + 1 < room.members.len() {
                    add("Next member", Show(Page::Members(i + 1)));
                }
                if room.status.can_send() && m.device != room.entry.pin.local {
                    if m.change_role {
                        let (label, role) = match m.role {
                            Role::Admin => ("Make member…", Role::Member),
                            _ => ("Make administrator…", Role::Admin),
                        };
                        add(label, Show(Page::Confirm(Change::SetRole(m.device, role))));
                    }
                    if m.remove {
                        add(
                            "Remove device…",
                            Show(Page::Confirm(Change::Remove(m.device))),
                        );
                    }
                }
                add("Back to group", Show(Page::Main));
            }
            (Some(Projection::Room(room)), Page::History(i)) => {
                add(
                    "Newer messages",
                    Show(if i == 1 {
                        Page::Main
                    } else {
                        Page::History(i - 1)
                    }),
                );
                if (i + 1) * PAGE < room.recent.len() {
                    add("Older messages", Show(Page::History(i + 1)));
                }
                if i > 1 {
                    add("Latest", Show(Page::Main));
                }
            }
            _ => add("All groups", Load),
        }
        buttons
    }

    pub fn allows(&self, op: Op) -> bool {
        if !self.open {
            return op == Op::Open;
        }
        self.controls().iter().any(|c| c.1 == op)
    }

    fn refuse(&mut self, reason: Refusal) {
        self.close();
        self.open = true;
        self.requires_reload = matches!(reason, Refusal::UnknownOutcome);
        self.notice = Some(reason.message());
    }

    pub fn invalidate(&mut self, reason: Refusal) {
        self.refuse(reason);
    }

    pub fn receive(&mut self, event: Event) -> bool {
        let Some((ticket, expected)) = &self.pending else {
            return false;
        };
        if *ticket != event.ticket {
            return false;
        }
        if event
            .result
            .as_ref()
            .is_ok_and(|next| !expected.accepts(next))
        {
            self.refuse(Refusal::Changed);
            return true;
        }
        let old = event.ticket.pin;
        self.close();
        self.open = true;
        match event.result {
            Err(reason) => self.refuse(reason),
            Ok(mut next) => {
                if let Some(pin) = old {
                    let current = match &next {
                        Projection::Room(r) => Some(r.entry.pin),
                        Projection::Review(r) => Some(r.entry.pin),
                        Projection::Invitation { entry, .. }
                        | Projection::Removed(entry)
                        | Projection::Departed(entry) => Some(entry.pin),
                        Projection::Index { .. } => None,
                    };
                    if !current.is_some_and(|p| {
                        p.group == pin.group
                            && p.local == pin.local
                            && p.epoch >= pin.epoch
                            && p.revision >= pin.revision
                    }) {
                        self.refuse(Refusal::Changed);
                        return true;
                    }
                }
                if let Projection::Room(room) = next {
                    next = if room.status == GroupStatus::Removed {
                        Projection::Removed(room.entry)
                    } else {
                        Projection::Room(room)
                    };
                }
                self.projection = Some(next);
            }
        }
        true
    }

    /// Returns clipboard content only on the explicit copy action.
    pub fn act(
        &mut self,
        op: Op,
        input: Private,
        backend: Option<&mut (dyn Backend + 'static)>,
    ) -> Option<String> {
        if !self.allows(op) {
            return None;
        }
        let click = match op {
            Op::Open => Click::Load,
            Op::Act(_, c) => c,
        };
        self.notice = None;
        if click == Click::Focus {
            return None;
        }
        self.generation += 1;
        let view = self.projection.as_ref();
        let mut pin = match view {
            Some(Projection::Room(r)) => Some(r.entry.pin),
            Some(Projection::Review(r)) => Some(r.entry.pin),
            Some(Projection::Invitation { entry, .. }) => Some(entry.pin),
            _ => None,
        };
        let intent = match (click, view) {
            (Click::Load, _) => {
                pin = None;
                Intent::Load
            }
            (Click::Edit(form), _) => {
                self.page = Page::Form(form);
                return None;
            }
            (Click::Show(page), _) => {
                self.page = page;
                return None;
            }
            (Click::Saved(i), _) => {
                self.saved = i;
                return None;
            }
            (Click::Resume, Some(Projection::Index { saved, .. })) => {
                pin = Some(saved[self.saved].pin);
                Intent::Resume
            }
            (
                Click::Copy,
                Some(
                    Projection::Index {
                        card: Some(code), ..
                    }
                    | Projection::Invitation { code, .. },
                ),
            ) => {
                self.notice = Some(
                    "Clipboard history may retain a copy. Share only through a trusted channel.",
                );
                return Some(code.to_string());
            }
            (Click::ConfirmReview, Some(Projection::Review(r))) => Intent::Confirm {
                direction: r.direction,
                token: r.token,
                peer: r.peer.device,
                offered: r.offered,
            },
            (Click::Submit, _) => {
                let Page::Form(form) = self.page else {
                    return None;
                };
                if !iarsee_room_core::printable(&input, form.limit()) {
                    self.notice = Some("Enter one non-empty line within the size limit.");
                    return None;
                }
                match (form, view) {
                    (Form::Create, Some(Projection::Index { local, .. })) => Intent::Create {
                        local: *local,
                        name: input,
                    },
                    (Form::Join, Some(Projection::Index { local, .. })) => {
                        Intent::InspectInvitation {
                            local: *local,
                            code: input,
                        }
                    }
                    (Form::Invite, _) => Intent::InspectCard(input),
                    (Form::Compose, _) => Intent::Send(input),
                    _ => return None,
                }
            }
            (Click::Apply(change), _) => Intent::Change(change),
            (Click::Refresh, _) => Intent::Refresh,
            (Click::Reconnect, _) => Intent::Reconnect,
            (Click::CatchUp, _) => Intent::CatchUp,
            (Click::Receive, _) => Intent::Receive,
            (Click::Inbox, _) => Intent::Inbox,
            (Click::Retry(id), _) => Intent::Retry(id),
            _ => return None,
        };
        self.close();
        self.open = true;
        let ticket = Ticket {
            generation: self.generation,
            pin,
        };
        let expected = Expected::for_request(&intent, pin);
        match backend
            .ok_or(Refusal::Unavailable)
            .and_then(|b| b.submit(Request { ticket, intent }))
        {
            Ok(()) => self.pending = Some((ticket, expected)),
            Err(reason) => self.refuse(reason),
        }
        None
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
