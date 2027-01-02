//! Optional directed mailbox. Opening the panel performs no I/O.
use super::{Action, Context, Iarsee, Rooms, Stage, Window, keys};
use adapter::*;
use handoff::{Decision, Invitation, Package};

pub(super) mod adapter;
mod custody;
mod handoff;
mod onboarding;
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
        if self.visible()
            && let Some(host) = self.host.as_mut()
        {
            host.reset();
        }
        self.owner = None;
        self.host = None;
        self.slot = Default::default();
        self.invitation = None;
        self.package = None;
        self.copy = None;
        self.snapshot = None;
        self.screen = Screen::Closed;
        self.notice = None;
        self.generation += 1;
    }

    fn choices(&self) -> Vec<Choice> {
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
                    vec![Back, Run]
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
                Some(onboarding::Reply::Failed)=>self.fail("Could not verify local setup. Check the saved device and profile before continuing. A write may have completed."),
                Some(onboarding::Reply::Public(public))=>self.screen=Screen::Exchange(public),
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
            Some(Event::Candidate(scope)) => {
                self.screen = Screen::Compare(*scope, matches!(work.step, Step::Inspect(true)));
            }
            Some(Event::Loaded(snapshot)) => {
                if let Some(Decision::Export(bytes))=self.slot.take()
                    && snapshot.published && let Some(id)=snapshot.floor.checked_add(1) {
                    self.package=Some(Package{id,bytes});
                    self.notice=Some("Public package ready. Copy it for the verified sender.");
                }
                self.snapshot = Some(*snapshot);
                self.screen = Screen::Manage;
            }
            Some(Event::Reviewed(review)) => self.screen = Screen::Removal(*review),
            Some(Event::Unavailable) => self.fail("Endpoint unavailable. Check local provisioning and restore the saved device."),
            Some(Event::NeedsNewSession) => self.fail("Private session unavailable. Arrange a new verified session. Keep the existing store."),
            Some(Event::Changed) => self.fail("Identity or store changed. Compare the route again."),
            Some(Event::Full) => self.fail("Capacity reached. Reopen to review older local receipts."),
            Some(Event::Uncertain) => self.fail(UNSURE),
            Some(Event::MissingInput) => self.fail("Fresh invitation or reviewed package unavailable. Reopen after local provisioning."),
            Some(Event::Reconcile) => self.fail("Storage outcome uncertain. The host must reconcile the independent revision before reuse. Never roll it back."),
        }
    }

    fn act(&mut self, op: Op, owner: Option<Pin>, paste: impl FnOnce() -> Option<Text>) {
        use Choice::*;
        let Op::Choose(generation, choice) = op else {
            if !self.visible() {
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
        self.notice = None;
        let Some(owner) = owner.filter(|p| Some(*p) == self.owner) else {
            self.close();
            return;
        };
        match choice {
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
                self.invitation = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| Invitation::parse(paste()?, s.scope.route));
                if self.invitation.is_none() {
                    self.notice = Some(
                        "Use a fresh loopback invitation for this service and mailbox TLS identity.",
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
            Plan(call) => self.screen = Screen::Network(call),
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
                            .is_some_and(|i| self.slot.put(Decision::Contact(call, i.text))) =>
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
