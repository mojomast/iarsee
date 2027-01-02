//! Owner-scoped policy. Only preferences may cross launches; a snapshot,
//! invitation, worker result or approval is never part of these settings.
use super::{Choice, Invitation, Panel, Screen, adapter::*, worker};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::ui) enum Mode {
    #[default]
    Off,
    LocalOnly,
    ReceiveOnly,
    Manual,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::ui) struct Preferences {
    pub mode: Mode,
    pub paused: bool,
    pub warn_last_slot: bool,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::LocalOnly => "Local only",
            Self::ReceiveOnly => "Receive only",
            Self::Manual => "Manual",
        }
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Self::Off => {
                "Mailbox access is disabled. Existing profiles, queued messages and receipts stay in storage."
            }
            Self::LocalOnly => {
                "Set up, inspect, seal and review locally. All service requests are blocked, including loopback."
            }
            Self::ReceiveOnly => {
                "Review incoming messages and acknowledgements one request at a time. Sender setup, queuing and submission are blocked."
            }
            Self::Manual => {
                "Use the paired role. Each service request needs a fresh invitation and separate approval."
            }
        }
    }
}

impl Preferences {
    pub fn allows(self, role: Role, call: Call) -> bool {
        if self.paused {
            return false;
        }
        match (role, call) {
            (Role::Sender, Call::Put(_) | Call::RetrySameWire(_)) => self.mode == Mode::Manual,
            (Role::Recipient, Call::PeekAndAccept | Call::RecoverHead(_) | Call::SendAck(_)) => {
                matches!(self.mode, Mode::Manual | Mode::ReceiveOnly)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::ui) enum Page {
    #[default]
    Main,
    Settings,
    Route,
    Health,
    Retention,
}

/// Content-free summary for the coordinator. No addresses, IDs or keys.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::ui) struct Status {
    pub preferences: Preferences,
    pub busy: bool,
    pub needs_review: bool,
    pub at_capacity: bool,
}

#[derive(Default)]
pub(super) struct Settings {
    owner: Option<Pin>,
    pub prefs: Preferences,
    pub page: Page,
}

pub(super) fn location(address: SocketAddr) -> Option<&'static str> {
    match address.ip() {
        _ if address.port() == 0 => None,
        ip if ip.is_loopback() => Some("Local · loopback"),
        IpAddr::V4(ip) if ip.is_private() => Some("Private LAN"),
        _ => None,
    }
}

/// Bind the displayed destination and requested operation to the immutable
/// invitation. The worker independently checks freshness and transport pins.
pub(super) struct Preview {
    call: Call,
    scope: Scope,
    digest: Pin,
    address: SocketAddr,
}

impl Panel {
    /// Install independently loaded preferences before opening, or replace
    /// them when the coordinator revokes access. This never starts a worker.
    pub(super) fn restore_preferences(&mut self, owner: Pin, prefs: Preferences) {
        if self.visible() {
            self.close();
        }
        self.settings = Settings {
            owner: Some(owner),
            prefs: Preferences {
                paused: prefs.paused && prefs.mode != Mode::Off,
                ..prefs
            },
            page: Page::Main,
        };
    }

    pub(super) fn preferences(&self, owner: Pin) -> Preferences {
        if self.settings.owner == Some(owner) {
            self.settings.prefs
        } else {
            Preferences::default()
        }
    }

    pub(super) fn status(&self, owner: Pin) -> Status {
        let mut status = Status {
            preferences: self.preferences(owner),
            ..Status::default()
        };
        if self.owner != Some(owner) {
            return status;
        }
        status.busy = matches!(self.screen, Screen::Local(_) | Screen::Waiting(_));
        status.needs_review = matches!(
            self.screen,
            Screen::Recover | Screen::Compare(..) | Screen::Network(_)
        );
        if let Some(snapshot) = &self.snapshot {
            match &snapshot.contents {
                Contents::Send(Some((_, Outgoing::Uncertain))) => status.needs_review = true,
                Contents::Inbox(rows, state) => {
                    status.at_capacity = rows.len() >= ITEMS;
                    status.needs_review |= matches!(
                        state,
                        Receive::Interrupted(_) | Receive::AckUncertain(_) | Receive::AckPending(_)
                    );
                }
                _ => {}
            }
        }
        status
    }

    pub(super) fn stage_invitation(&mut self, invitation: Invitation) {
        let (Screen::Network(call), Some(snapshot)) = (&self.screen, &self.snapshot) else {
            return;
        };
        if location(invitation.address).is_none()
            || !self
                .settings
                .prefs
                .allows(snapshot.scope.route.local, *call)
        {
            return;
        }
        self.approval = Some(Preview {
            call: *call,
            scope: snapshot.scope,
            digest: worker::hash(invitation.text.as_bytes()),
            address: invitation.address,
        });
        self.invitation = Some(invitation);
    }

    pub(super) fn approved(&self, call: Call) -> bool {
        let (Some(i), Some(a), Some(s)) = (&self.invitation, &self.approval, &self.snapshot) else {
            return false;
        };
        self.settings.prefs.allows(s.scope.route.local, call)
            && a.call == call
            && a.scope == s.scope
            && a.address == i.address
            && a.digest == worker::hash(i.text.as_bytes())
    }

    pub(super) fn controls(&self) -> Vec<Choice> {
        use Choice::*;
        let prefs = self.settings.prefs;
        if self.owner.is_none() || !self.visible() {
            return vec![];
        }
        if prefs.paused {
            return vec![Unpause, SetMode(Mode::Off)];
        }
        if prefs.mode == Mode::Off || self.settings.page == Page::Settings {
            let mut actions = vec![
                SetMode(Mode::LocalOnly),
                SetMode(Mode::ReceiveOnly),
                SetMode(Mode::Manual),
            ];
            if prefs.mode != Mode::Off {
                actions.extend([SetMode(Mode::Off), PageTo(Page::Main), Pause]);
            }
            return actions;
        }
        if self.settings.page != Page::Main {
            let mut actions = vec![PageTo(Page::Main)];
            if self.settings.page == Page::Retention {
                actions.push(ToggleReminder);
            }
            if self.settings.page == Page::Health && self.host.is_some() {
                actions.push(Resume);
            }
            actions.push(Pause);
            return actions;
        }
        let mut actions = self.workflow();
        actions.retain(|choice| match *choice {
            Plan(call) => self
                .snapshot
                .as_ref()
                .is_some_and(|s| prefs.allows(s.scope.route.local, call)),
            Select(Role::Sender) | PastePackage | Paste | Queue => prefs.mode != Mode::ReceiveOnly,
            ReviewChange | ConfirmChange => {
                prefs.mode != Mode::ReceiveOnly
                    || self
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.scope.route.local == Role::Recipient)
            }
            Verify if prefs.mode == Mode::ReceiveOnly => {
                !matches!(self.screen,Screen::Compare(s,_) if s.route.local==Role::Sender)
            }
            Run => matches!(self.screen,Screen::Network(call) if self.approved(call)),
            _ => true,
        });
        if matches!(
            self.screen,
            Screen::Start | Screen::Manage | Screen::Recover
        ) {
            actions.push(PageTo(Page::Settings));
            if self.snapshot.is_some() {
                actions.push(PageTo(Page::Route));
            }
            actions.extend([PageTo(Page::Health), PageTo(Page::Retention)]);
        }
        actions.push(Pause);
        actions
    }

    pub(super) fn configure(&mut self, owner: Pin, mode: Mode, paused: bool) {
        let was_busy = self.status(owner).busy;
        // The first mode choice has no pending work. A later policy change
        // revokes every review, releases any borrowed ACK and drops drafts.
        if self.settings.prefs.mode != Mode::Off {
            self.close();
            self.owner = Some(owner);
            self.screen = Screen::Start;
        }
        self.settings.prefs.mode = mode;
        self.settings.prefs.paused = paused;
        self.settings.page = Page::Main;
        self.notice = was_busy.then_some(super::UNSURE);
    }
}

#[derive(Default)]
pub(super) enum Contact {
    #[default]
    Unknown,
    Waiting(Call),
    Finished(Call, bool),
}

impl Contact {
    pub fn finish(&mut self, completed: bool) {
        if let Self::Waiting(call) = self {
            *self = Self::Finished(*call, completed);
        }
    }
}
