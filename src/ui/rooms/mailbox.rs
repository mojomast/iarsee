//! Optional directed mailbox. Opening the panel performs no I/O.
use super::{Action, Context, Iarsee, Rooms, Stage, Window, keys};
use adapter::*;

pub(super) mod adapter;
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
}

const UNSURE: &str = "Outcome uncertain. A write or network request may have completed. Reopen the protected store before another attempt.";

impl Panel {
    /// Attach only the trusted persistent endpoint owner. A change discards
    /// all comparisons, approvals, pending channels and visible private text.
    pub(super) fn connect(&mut self, host: Box<dyn Endpoint>) {
        self.close();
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
        self.snapshot = None;
        self.screen = Screen::Closed;
        self.notice = None;
        self.generation += 1;
    }

    fn choices(&self) -> Vec<Choice> {
        use Choice::*;
        if self.host.is_none() || self.owner.is_none() {
            return vec![];
        }
        match &self.screen {
            Screen::Closed => vec![],
            Screen::Start => vec![Resume, Setup],
            Screen::Waiting(_) => vec![Check, Stop],
            Screen::Compare(..) => vec![Back, Verify],
            Screen::Draft(_) => vec![Back, Queue],
            Screen::Network(_) => vec![Back, Run],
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
                    Contents::Send(None) => choices.push(Paste),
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
        self.screen = Screen::Recover;
        self.snapshot = None;
        self.notice = Some(note);
    }

    fn start(&mut self, intent: Intent) {
        if let Some(host) = self.host.as_deref_mut() {
            if !matches!(intent, Intent::PrepareRemoval(..)) {
                self.snapshot = None;
            }
            self.screen = Screen::Waiting(Pending::start(host, intent));
        }
    }

    fn check(&mut self, owner: Pin) {
        let Screen::Waiting(work) = &mut self.screen else {
            return;
        };
        match work.check(owner, self.snapshot.as_ref()) {
            None => self.notice = Some("Still working. Check again or stop waiting."),
            Some(Event::Candidate(scope)) => {
                self.screen = Screen::Compare(scope, matches!(work.step, Step::Inspect(true)));
            }
            Some(Event::Loaded(snapshot)) => {
                self.snapshot = Some(snapshot);
                self.screen = Screen::Manage;
            }
            Some(Event::Reviewed(review)) => self.screen = Screen::Removal(review),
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
            self.owner = None;
            self.fail("Device changed. Close and restore the original saved device.");
            return;
        };
        match choice {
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
                    Screen::Draft(text) => self.start(Intent::SealLocally(scope, text)),
                    Screen::Network(call) => self.start(Intent::Once(scope, call)),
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
        Ok(())
    }
}
