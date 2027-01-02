//! Optional directed mailbox. Opening the panel performs no I/O.
use super::{Action, Context, Iarsee, Rooms, Stage, Window, keys};
use adapter::*;
use handoff::{Decision, Invitation, Package};
use settings::{Contact, Settings};
pub(in crate::ui) use settings::{Mode, Page};

pub(super) mod adapter;
mod custody;
mod handoff;
mod onboarding;
pub(super) mod settings;
mod sync;
#[cfg(test)]
mod tests;
mod view;
pub(super) mod worker;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Op {
    Open,
    Choose(u64, Choice),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Choice {
    LoadPreferences,
    SavePreferences,
    SetMode(Mode),
    PageTo(Page),
    Pause,
    Unpause,
    ToggleReminder,
    Select(Role),
    Create,
    LocalCard,
    OpenLocal,
    CopyCard,
    PastePeer,
    CopyRegistration,
    PasteService,
    Pair,
    PasteInvite,
    PastePackage,
    CopyPackage,
    Setup,
    Resume,
    Verify,
    Check,
    Stop,
    Paste,
    Queue,
    Publish,
    ReviewChange,
    ConfirmChange,
    Plan(Call),
    Run,
    Supervise,
    Older(usize),
    Remove,
    Back,
}

#[derive(Default)]
enum Screen {
    #[default]
    Closed,
    Start,
    Create(Role),
    Local(onboarding::Pending),
    Exchange(Box<onboarding::Public>),
    Waiting(Pending),
    Compare(Scope, bool),
    Manage,
    Draft(Text),
    Network(Call),
    Transition(Evidence),
    Removal(Review),
    Recover,
}

#[derive(Default)]
pub(super) struct Panel {
    runtime: Option<tokio::runtime::Handle>,
    preference_job: Option<settings::PreferenceJob>,
    preference_revision: Option<(Pin, u64)>,
    settings: Settings,
    approval: Option<settings::Preview>,
    contact: Contact,
    host: Option<Box<dyn Endpoint>>,
    generation: u64,
    owner: Option<Pin>,
    screen: Screen,
    snapshot: Option<Snapshot>,
    notice: Option<&'static str>,
    slot: handoff::Slot,
    invitation: Option<Invitation>,
    package: Option<Package>,
    copy: Option<String>,
}

const UNSURE: &str = "Outcome uncertain. A write or network request may have completed. Reopen the protected store before another attempt.";

impl Panel {
    /// Attach only the trusted persistent endpoint owner. A change discards
    /// all comparisons, approvals, pending channels and visible private text.
    pub(super) fn connect(&mut self, host: Box<dyn Endpoint>) {
        if self.visible() {
            self.close();
        }
        self.host = Some(host);
    }

    pub(super) fn visible(&self) -> bool {
        !matches!(self.screen, Screen::Closed)
    }

    pub(super) fn close(&mut self) {
        self.preference_job = None;
        // Signal cancellation before releasing the worker and its lease.
        self.screen = Screen::Closed;
        if let Some(host) = self.host.as_mut() {
            host.reset();
        }
        self.settings.page = Page::Main;
        self.approval = None;
        self.contact = Contact::default();
        self.owner = None;
        self.host = None;
        self.slot = Default::default();
        self.invitation = None;
        self.package = None;
        self.copy = None;
        self.snapshot = None;
        self.notice = None;
        self.generation += 1;
    }

    fn choices(&self) -> Vec<Choice> {
        self.controls()
    }

    fn workflow(&self) -> Vec<Choice> {
        use Choice::*;
        if self.owner.is_none() {
            return vec![];
        }
        match &self.screen {
            Screen::Closed => vec![],
            Screen::Start if self.host.is_none() => vec![
                OpenLocal,
                LocalCard,
                Select(Role::Sender),
                Select(Role::Recipient),
            ],
            Screen::Start => vec![Resume, Setup],
            Screen::Local(_) => vec![Check, Stop],
            Screen::Create(_) => vec![Back, Create],
            Screen::Exchange(public) => {
                let mut actions = vec![Back, CopyCard, PastePeer];
                if public.peer.is_some() {
                    actions.extend([CopyRegistration, PasteService]);
                }
                if public.service.is_some() {
                    actions.push(Pair);
                }
                actions
            }
            Screen::Waiting(_) => vec![Check, Stop],
            Screen::Compare(..) => vec![Back, Verify],
            Screen::Draft(_) => {
                if self.package.is_some() {
                    vec![Back, Queue]
                } else {
                    vec![Back]
                }
            }
            Screen::Network(_) => {
                if self.invitation.is_some() {
                    let mut actions = vec![Back, Run];
                    if self.runtime.is_some()
                        && matches!(self.screen, Screen::Network(Call::PeekAndAccept))
                        && self.approved(Call::PeekAndAccept)
                        && self.snapshot.as_ref().is_some_and(sync::eligible)
                    {
                        actions.push(Supervise);
                    }
                    actions
                } else {
                    vec![Back, PasteInvite]
                }
            }
            Screen::Transition(_) => vec![Back, ConfirmChange],
            Screen::Removal(_) => vec![Back, Remove],
            Screen::Recover => vec![Resume],
            Screen::Manage => {
                let Some(s) = &self.snapshot else {
                    return vec![];
                };
                let mut choices = vec![Resume];
                if s.transition.is_some()
                    && !matches!(s.contents, Contents::Inbox(_, Receive::AckPending(_)))
                {
                    choices.push(ReviewChange);
                }
                match &s.contents {
                    Contents::Send(None) => {
                        choices.push(PastePackage);
                        if self.package.is_some() {
                            choices.push(Paste);
                        }
                    }
                    Contents::Send(Some((id, Outgoing::Queued))) => {
                        choices.push(Plan(Call::Put(*id)))
                    }
                    Contents::Send(Some((id, Outgoing::Uncertain))) => {
                        choices.push(Plan(Call::RetrySameWire(*id)))
                    }
                    Contents::Send(Some((_, Outgoing::Pending))) => {}
                    Contents::Inbox(_, Receive::AckPending(id)) => {
                        choices.push(Plan(Call::SendAck(*id)));
                    }
                    Contents::Inbox(_, Receive::Interrupted(_)) => {}
                    Contents::Inbox(rows, state) => {
                        if s.published || *state == Receive::Unpublished {
                            choices.push(Publish);
                        }
                        if s.published && self.package.is_some() {
                            choices.push(CopyPackage);
                        }
                        if s.published && rows.len() < ITEMS {
                            choices.push(Plan(Call::PeekAndAccept));
                        }
                        if let Some(latest) = rows.last() {
                            choices.push(Plan(Call::RecoverHead(latest.id)));
                        }
                        choices.extend((1..rows.len()).map(Older));
                    }
                }
                choices
            }
        }
    }

    pub(super) fn order(&self) -> Vec<keys::Target> {
        if !self.visible() {
            return vec![];
        }
        self.choices()
            .into_iter()
            .map(|c| keys::Target::Button(Action::Mailbox(Op::Choose(self.generation, c))))
            .chain([keys::Target::Button(Action::Cancel)])
            .collect()
    }

    fn fail(&mut self, note: &'static str) {
        self.contact.finish(false);
        self.approval = None;
        self.settings.page = Page::Main;
        self.screen = if self.host.is_some() {
            Screen::Recover
        } else {
            Screen::Start
        };
        self.invitation = None;
        self.package = None;
        self.slot.take();
        self.snapshot = None;
        self.notice = Some(note);
    }

    fn start(&mut self, intent: Intent) {
        if self.settings.prefs.mode == Mode::Off || self.settings.prefs.paused {
            return;
        }
        if let Intent::Once(scope, call) = &intent {
            if !self.settings.prefs.allows(scope.route.local, *call)
                || self.owner != Some(scope.route.desktop)
            {
                self.fail("Request blocked. Review the active mailbox mode and local identity.");
                return;
            }
            self.contact = Contact::Waiting(*call);
        }
        self.approval = None;
        self.settings.page = Page::Main;
        if let Some(host) = self.host.as_deref_mut() {
            self.invitation = None;
            self.package = None;
            if !matches!(intent, Intent::PrepareRemoval(..)) {
                self.snapshot = None;
            }
            self.screen = Screen::Waiting(Pending::start(host, intent));
        }
    }

    fn check(&mut self, owner: Pin) {
        if let Screen::Local(work) = &self.screen {
            match work.check(){
                None=>self.notice=Some("Local storage is still working. Check again shortly."),
                Some(onboarding::Reply::Failed)=>self.fail("Local setup failed. Check your saved device and unlock storage. A write may have completed; try Exchange public endpoints or Open paired profile before creating anything."),
                Some(onboarding::Reply::Public(public))=>{
                    if public.local.role==Role::Sender && self.settings.prefs.mode==Mode::ReceiveOnly {
                        self.fail("This endpoint is a sender. Choose Local only or Manual to continue setup.");
                    } else {
                        self.screen=Screen::Exchange(public);
                    }
                }
                Some(onboarding::Reply::Connected{host,slot,setup})=>{
                    self.host=Some(host);
                    self.slot=slot;
                    self.start(Intent::Inspect{owner,setup});
                }
            }
            return;
        }
        let Screen::Waiting(work) = &mut self.screen else {
            return;
        };
        match work.check(owner, self.snapshot.as_ref()) {
            None => self.notice = Some("Still working. Check again or stop waiting."),
            Some(Event::Candidate(scope))
                if scope.route.local==Role::Sender && self.settings.prefs.mode==Mode::ReceiveOnly =>
            {
                self.fail("This paired profile sends only. Choose Local only to inspect it or Manual to review a submission.");
            }
            Some(Event::Candidate(scope)) => {
                self.screen = Screen::Compare(*scope, matches!(work.step, Step::Inspect(true)));
            }
            Some(Event::Loaded(snapshot)) => {
                self.contact.finish(true);
                if let Some(Decision::Export(bytes))=self.slot.take()
                    && snapshot.published && let Some(id)=snapshot.floor.checked_add(1) {
                    self.package=Some(Package{id,bytes});
                    self.notice=Some("Public package ready. Copy it for the verified sender.");
                }
                self.snapshot = Some(*snapshot);
                self.screen = Screen::Manage;
            }
            Some(Event::Reviewed(review)) => self.screen = Screen::Removal(*review),
            Some(Event::Unavailable) => self.fail("Local worker unavailable. Close the panel, restore the original saved device and open its paired profile again."),
            Some(Event::NeedsNewSession) => self.fail("This package cannot be opened again. Reopen the profile and independently review replacement with your peer. Do not acknowledge an interrupted opening."),
            Some(Event::Changed) => self.fail("Review expired or the route, message or store changed. Reopen and compare all fingerprints. Stop if any differ."),
            Some(Event::Full) => self.fail("Capacity reached. Reopen and check Retention. If the sender cannot retire more packages, stop and arrange a new profile."),
            Some(Event::Uncertain) => self.fail(UNSURE),
            Some(Event::MissingInput) => self.fail("Missing or reused invitation or package. Reopen, request a fresh code from its issuer and check the route."),
            Some(Event::Reconcile) => self.fail("Storage outcome uncertain. The host must reconcile the independent revision before reuse. Never roll it back."),
        }
    }

    fn act(&mut self, op: Op, owner: Option<Pin>, paste: impl FnOnce() -> Option<Text>) {
        use Choice::*;
        let Op::Choose(generation, choice) = op else {
            if !self.visible() {
                if let Some(pin) = owner {
                    self.restore_preferences(pin, self.preferences(pin));
                }
                self.owner = owner;
                self.screen = Screen::Start;
                self.generation += 1;
            }
            return;
        };
        if generation != self.generation || !self.choices().contains(&choice) {
            return;
        }
        self.generation += 1;
        if !matches!(choice, PageTo(_) | ToggleReminder) {
            self.notice = None;
        }
        let Some(owner) = owner.filter(|p| Some(*p) == self.owner) else {
            self.close();
            return;
        };
        match choice {
            LoadPreferences | SavePreferences => {
                self.protected_settings(owner, choice == SavePreferences)
            }
            SetMode(mode) => {
                if mode != self.settings.prefs.mode {
                    self.configure(owner, mode, false);
                } else {
                    self.settings.page = Page::Main;
                }
            }
            Pause | Unpause => self.configure(owner, self.settings.prefs.mode, choice == Pause),
            PageTo(page) => self.settings.page = page,
            ToggleReminder => {
                self.settings.prefs.warn_last_slot = !self.settings.prefs.warn_last_slot
            }
            Select(role) => self.screen = Screen::Create(role),
            Create | LocalCard | OpenLocal | Pair => {
                let request = match (choice, std::mem::take(&mut self.screen)) {
                    (Create, Screen::Create(role)) => onboarding::Request::Create(role),
                    (LocalCard, _) => onboarding::Request::Local,
                    (OpenLocal, _) => onboarding::Request::Open,
                    (Pair, Screen::Exchange(public)) => onboarding::Request::Pair(public),
                    _ => return,
                };
                if let Some(work) = onboarding::Pending::start(owner, request) {
                    self.screen = Screen::Local(work);
                } else {
                    self.fail("Setup busy. Wait for the previous local operation to finish.");
                }
            }
            CopyCard | CopyRegistration | PastePeer | PasteService => {
                if let Screen::Exchange(public) = &mut self.screen {
                    match choice {
                        CopyCard => self.copy = handoff::endpoint(&public.local),
                        CopyRegistration => self.copy = public.registration(),
                        PastePeer => {
                            public.service = None;
                            public.peer = paste()
                                .and_then(|code| handoff::parse_endpoint(&code))
                                .filter(|peer| {
                                    handoff::registration(&public.local, peer).is_some()
                                });
                            if public.peer.is_none() {
                                self.notice = Some("Use the opposite role’s public endpoint code.");
                            }
                        }
                        PasteService => {
                            public.service = paste()
                                .filter(|s| s.len() <= 8192)
                                .map(|s| s.trim().to_owned());
                            if public.route(owner).is_none() {
                                public.service = None;
                                self.notice = Some(
                                    "Use a distinct public TLS card from the service operator.",
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            PasteInvite => {
                self.approval = None;
                self.invitation = None;
                if let Some(invitation) = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| Invitation::parse(paste()?, s.scope.route))
                {
                    self.stage_invitation(invitation);
                }
                if self.invitation.is_none() {
                    self.notice = Some(
                        "Invitation refused. Check expiry, permitted network, service and mailbox TLS identity. Ask the operator for a fresh invitation.",
                    );
                }
            }
            PastePackage => {
                self.package = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| Package::parse(&paste()?, s));
                if self.package.is_none() {
                    self.notice = Some("Use a newer public package for this exact route.");
                }
            }
            CopyPackage => {
                if let (Some(package), Some(s)) = (&self.package, &self.snapshot) {
                    self.copy = package.encode(s.scope.route);
                }
            }
            Setup | Resume => self.start(Intent::Inspect {
                owner,
                setup: choice == Setup,
            }),
            Check => self.check(owner),
            Stop => self.fail(UNSURE),
            Verify => {
                if let Screen::Compare(scope, setup) = self.screen {
                    self.start(if setup {
                        Intent::Provision(scope)
                    } else {
                        Intent::Reopen(scope)
                    });
                }
            }
            Back => {
                self.approval = None;
                self.invitation = None;
                self.screen = if self.snapshot.is_some() {
                    Screen::Manage
                } else {
                    Screen::Start
                }
            }
            Paste => match paste().filter(|s| valid_text(s)) {
                Some(body) => self.screen = Screen::Draft(body),
                None => self.notice = Some("Paste nonblank message text up to 4,096 UTF-8 bytes."),
            },
            Plan(call) => {
                self.invitation = None;
                self.approval = None;
                self.screen = Screen::Network(call);
            }
            Publish => {
                if let Some(s) = &self.snapshot {
                    self.start(Intent::Publish(s.scope));
                }
            }
            ReviewChange => {
                if let Some(e) = self.snapshot.as_ref().and_then(|s| s.transition) {
                    self.screen = Screen::Transition(e);
                }
            }
            ConfirmChange => {
                if let (Screen::Transition(e), Some(s)) = (&self.screen, &self.snapshot)
                    && Some(*e) == s.transition
                {
                    self.start(Intent::Transition(s.scope, *e));
                }
            }
            Older(count) => {
                if let Some(s) = &self.snapshot {
                    self.start(Intent::PrepareRemoval(s.scope, count));
                }
            }
            Supervise => {
                let (Some(host), Some(snapshot), Some(invitation), Some(runtime)) = (
                    self.host.as_deref_mut(),
                    self.snapshot.take(),
                    self.invitation.take(),
                    self.runtime.clone(),
                ) else {
                    self.fail("Receive unavailable. Reopen the protected profile.");
                    return;
                };
                if !snapshot.scope.route.valid(owner) {
                    self.fail("The reviewed owner changed. Reopen the protected profile.");
                    return;
                }
                self.approval = None;
                self.contact = Contact::Waiting(Call::PeekAndAccept);
                self.screen = Screen::Waiting(Pending::supervised_receive(
                    host, &snapshot, invitation, runtime,
                ));
            }
            Queue | Run | Remove => {
                let Some(scope) = self.snapshot.as_ref().map(|s| s.scope) else {
                    return;
                };
                match std::mem::take(&mut self.screen) {
                    Screen::Draft(text)
                        if self
                            .package
                            .take()
                            .is_some_and(|p| self.slot.put(Decision::Seal(p))) =>
                    {
                        self.start(Intent::SealLocally(scope, text))
                    }
                    Screen::Network(call)
                        if self
                            .invitation
                            .take()
                            .is_some_and(|i| self.slot.put(Decision::Contact(call, i))) =>
                    {
                        self.start(Intent::Once(scope, call))
                    }
                    Screen::Removal(review) => self.start(Intent::ConfirmRemoval(scope, review)),
                    _ => self.fail(UNSURE),
                }
            }
        }
    }
}

impl Rooms {
    pub(super) fn mailbox_action(
        &mut self,
        op: Op,
        _window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<(), String> {
        if !matches!(self.stage, Stage::Home)
            || !self
                .focus_order()
                .contains(&keys::Target::Button(Action::Mailbox(op)))
        {
            return Ok(());
        }
        let owner = self
            .identity
            .saved_owner(&self.service)
            .filter(|_| self.identity.busy().is_none());
        self.mailbox.runtime = Some(self.runtime.clone());
        self.mailbox.act(op, owner, || {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .map(Text::new)
        });
        if let Some(public) = self.mailbox.copy.take() {
            cx.write_to_clipboard(super::ClipboardItem::new_string(public));
            self.mailbox.notice =
                Some("Public data copied. Share only through your independently verified channel.");
        }
        Ok(())
    }
}
