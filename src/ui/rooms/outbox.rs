//! Explicit, one-message exchanges. The live chat never enqueues a line.
use super::*;
use crate::{
    native::exchange::{Exchange, Observation, Report},
    peers::identity::outbox as store,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use iarsee_delivery::schedule::{Reason, State as ScheduleState};
use iarsee_delivery::{Checkpoint, Delivery as Queue, OutboundStatus};
use iarsee_native::exchange::{HostContext, Lease, PreparedHost, Retry, RetryRevoker};
use keys::{Field, Target};
use ring::rand::{SecureRandom, SystemRandom};
use std::{pin::Pin, time::Duration};
use tokio::{
    sync::oneshot::{self, error::TryRecvError},
    task::JoinHandle,
};

mod view;

const PREFIX: &str = "iarsee-outbox-v1.";
const WRONG: &str = "Use a setup code from the other device in this live room.";
const INVALID: &str = "Could not verify this outbox. Nothing was replaced.";
const UNCERTAIN: &str = "Reopen the outbox to check what was saved before trying again.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Op {
    Setup,
    Generate,
    Import,
    CopyCode,
    Create,
    Open,
    Reveal,
    Remember,
    Forget,
    QueueText,
    RetryWrite,
    ReviewForget,
    ForgetWrite,
    History,
    Page(usize),
    Toggle,
    PlanHost,
    AllowRetry,
    PrepareAgain,
    ConfirmHost(u8),
    Host,
    Join,
    CopyCard,
    Review,
    Connect,
    CopyInvitation,
    Delete,
    ConfirmDelete,
}

impl Op {
    fn needs_storage_slot(self) -> bool {
        !matches!(self, Self::ReviewForget | Self::ForgetWrite)
    }

    pub(super) fn at_top(self, screen: Option<&Screen>) -> bool {
        matches!(
            self,
            Self::CopyCard | Self::Generate | Self::Page(_) | Self::QueueText | Self::Remember
        ) || (self == Self::Forget && screen.is_some())
            || (self == Self::History
                && matches!(screen, Some(Screen(State::Ready(loaded))) if loaded.page.is_some()))
    }
}

// Owned by the current device in this process. Only Reveal records a manual
// comparison. The user can opt in only after the matching text view opens.
#[derive(Default)]
pub(super) enum OfflineReview {
    #[default]
    Required,
    Compared(Binding),
    Remembered(Binding),
}

impl OfflineReview {
    pub(super) fn forget(&mut self) {
        *self = Self::Required;
    }

    pub(super) fn remembered(&self) -> Option<Binding> {
        match self {
            Self::Remembered(binding) => Some(*binding),
            _ => None,
        }
    }

    // A live session digest differs from the stable outbox ID. Check both
    // endpoints here; the leased store independently checks the whole ID.
    fn for_open(&self, stage: &Stage, session: Option<Binding>) -> Option<Binding> {
        let saved = self.remembered()?;
        if matches!(stage, Stage::Home)
            || session.is_some_and(|live| {
                live.local_pin == saved.local_pin && live.peer_pin == saved.peer_pin
            })
        {
            Some(saved)
        } else {
            None
        }
    }

    fn check(&mut self, actual: Binding, pin: Option<[u8; 32]>) -> bool {
        let valid = matches!(self, Self::Compared(b) | Self::Remembered(b) if *b == actual)
            && pin == Some(actual.local_pin);
        if !valid {
            self.forget();
        }
        valid
    }

    fn remember(&mut self, actual: Binding, pin: Option<[u8; 32]>) -> bool {
        if self.check(actual, pin) && matches!(self, Self::Compared(_)) {
            *self = Self::Remembered(actual);
            return true;
        }
        false
    }

    fn close(&mut self, in_flight: bool) {
        if in_flight || matches!(self, Self::Compared(_)) {
            self.forget();
        }
    }

    fn accept_result(&mut self, result: &Result<Reply, String>, pin: Option<[u8; 32]>) -> bool {
        match result {
            Ok(Reply::Preview(state)) => self.check(state.binding, pin),
            Ok(Reply::Loaded(loaded)) => self.check(loaded.state.binding, pin),
            Ok(Reply::Queued(loaded)) => pin == Some(loaded.state.binding.local_pin),
            Ok(Reply::Exchanged(_)) => true,
            Ok(Reply::Changed(state)) => {
                self.forget();
                pin == Some(state.binding.local_pin)
            }
            Ok(Reply::RetryWrite(write)) => {
                self.forget();
                pin == Some(write.binding.local_pin)
            }
            Err(_) | Ok(Reply::Deleted | Reply::Created | Reply::Inspect(_)) => {
                self.forget();
                true
            }
        }
    }
}

// The random conversation ID survives subsequent invitations. The other
// fields scope initial import to the intended recipient and this live chat.
fn generate(session: Binding) -> Result<(Binding, String), String> {
    let mut room = [0; 32];
    SystemRandom::new()
        .fill(&mut room)
        .map_err(|_| "Could not create an outbox ID.")?;
    let payload = [session.room, session.peer_pin, session.local_pin, room].concat();
    Ok((
        Binding { room, ..session },
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(payload)),
    ))
}

fn import(session: Binding, code: &str) -> Result<Binding, String> {
    let encoded = code
        .strip_prefix(PREFIX)
        .filter(|s| s.len() == 171)
        .ok_or(WRONG)?;
    let mut bytes = [0; 128];
    if URL_SAFE_NO_PAD
        .decode_slice(encoded, &mut bytes)
        .map_err(|_| WRONG)?
        != bytes.len()
        || bytes[..32] != session.room
        || bytes[32..64] != session.local_pin
        || bytes[64..96] != session.peer_pin
    {
        return Err(WRONG.into());
    }
    let room: [u8; 32] = bytes[96..].try_into().map_err(|_| WRONG)?;
    if room == [0; 32] || room == session.room {
        return Err(WRONG.into());
    }
    Ok(Binding { room, ..session })
}

struct Loaded {
    queue: Queue,
    lease: Lease,
    state: Checkpoint,
    digest: [u8; 32],
    send: bool,
    page: Option<usize>,
}

impl Loaded {
    fn read(queue: Queue, lease: Lease) -> Result<Box<Self>, String> {
        let state = Self::snapshot(&queue)?;
        Ok(Box::new(Self {
            queue,
            lease,
            digest: state.content_digest().map_err(|_| INVALID)?,
            state,
            send: false,
            page: None,
        }))
    }

    fn snapshot(queue: &Queue) -> Result<Checkpoint, String> {
        let state = queue.checkpoint().map_err(|_| INVALID)?;
        if state.draft.is_some()
            || state
                .pending
                .iter()
                .map(|m| &m.body)
                .chain(state.inbound_replay.iter().map(|m| &m.body))
                .any(|body| {
                    !std::str::from_utf8(body.as_bytes())
                        .is_ok_and(|s| iarsee_room_core::printable(s, 4096))
                })
        {
            return Err(INVALID.into());
        }
        Ok(state)
    }
}

fn pages(state: &Checkpoint) -> usize {
    (state.pending.len() + state.inbound_replay.len()).div_ceil(CHAT_PAGE)
}

fn history_order(page: usize, pages: usize) -> Vec<Target> {
    let mut order = Vec::new();
    if page > 0 {
        order.push(Target::Button(Action::Outbox(Op::Page(page - 1))));
    }
    if page + 1 < pages {
        order.push(Target::Button(Action::Outbox(Op::Page(page + 1))));
    }
    order
}

// Keep the recovery copy independent of the worker so Stop waiting cannot
// destroy it. A retry reopens the original binding under a fresh lease.
#[derive(Clone)]
pub(super) struct LocalWrite {
    binding: Binding,
    sequence: u64,
    revision: u64,
    digest: [u8; 32],
    attempt: iarsee_delivery::Attempt,
    text: Zeroizing<String>,
}

impl LocalWrite {
    fn forget(copy: &mut Option<Self>, pin: [u8; 32]) -> Result<(), String> {
        if copy.take_if(|w| w.binding.local_pin == pin).is_none() {
            return Err(INVALID.into());
        }
        Ok(())
    }

    fn saved(&self, state: &Checkpoint) -> Option<OutboundStatus> {
        if state.binding != self.binding {
            return None;
        }
        state
            .enqueue_status(self.sequence, self.attempt, self.text.as_bytes(), false)
            .ok()
    }

    fn unchanged(&self, loaded: &Loaded) -> bool {
        let state = &loaded.state;
        state.binding == self.binding
            && state.revision == self.revision
            && state.next_sequence == self.sequence
            && loaded.digest == self.digest
    }

    fn retry(self) -> Reply {
        match store::open(self.binding.local_pin, self.binding, false)
            .and_then(|(queue, lease)| Loaded::read(queue, lease))
        {
            Ok(loaded) if !self.unchanged(&loaded) && self.saved(&loaded.state).is_none() => {
                Reply::Changed(Box::new(loaded.state))
            }
            Ok(loaded) => self.commit(loaded),
            Err(_) => Reply::RetryWrite(self),
        }
    }

    fn commit(self, mut loaded: Box<Loaded>) -> Reply {
        if self.saved(&loaded.state).is_some() {
            loaded.send = false;
            return Reply::Queued(loaded);
        }
        if !self.unchanged(&loaded) {
            return Reply::RetryWrite(self);
        }
        let result = loaded
            .queue
            .enqueue(self.sequence, self.attempt, self.text.as_bytes(), false);
        if matches!(result, Ok(OutboundStatus::Queued))
            && let Ok(state) = Loaded::snapshot(&loaded.queue)
            && self.saved(&state) == Some(OutboundStatus::Queued)
            && let Ok(digest) = state.content_digest()
        {
            loaded.digest = digest;
            loaded.state = state;
            loaded.send = false;
            Reply::Queued(loaded)
        } else {
            Reply::RetryWrite(self)
        }
    }
}

enum Reply {
    Created,
    Inspect(Binding),
    Preview(Box<Checkpoint>),
    Loaded(Box<Loaded>),
    Queued(Box<Loaded>),
    Changed(Box<Checkpoint>),
    RetryWrite(LocalWrite),
    Deleted,
    Exchanged(Report),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Storage,
    ReceiveOnly,
    SendFirst,
}

impl Work {
    fn exchange_notice(self, result: Result<Report, String>) -> String {
        match result {
            Ok(report) => {
                let sent = if report.sent {
                    "Delivered to device · One message acknowledged. No read receipt."
                } else {
                    "No outgoing text."
                };
                let received = if report.duplicate {
                    "Already received this message."
                } else if report.received {
                    "One new message saved."
                } else {
                    "No new messages."
                };
                format!("{sent} {received} Open the protected outbox to review.")
            }
            Err(error) if self == Self::SendFirst => format!(
                "Needs attention · {error} Check pending and received messages before another exchange."
            ),
            Err(error) => format!("Receive-only exchange failed. {error} {UNCERTAIN}"),
        }
    }

    fn stop_exchange(
        self,
        result: &mut oneshot::Receiver<Result<Reply, String>>,
        interrupted: impl FnOnce() -> Option<String>,
    ) -> String {
        // Close first: a concurrent send either succeeded before close, or
        // observes the closed receiver. Never reopen a cancelled text view.
        result.close();
        match result.try_recv() {
            Ok(Ok(Reply::Exchanged(report))) => self.exchange_notice(Ok(report)),
            Ok(Err(error)) => self.exchange_notice(Err(error)),
            _ => interrupted().map_or_else(
                || self.stopped().into(),
                |reason| self.exchange_notice(Err(reason)),
            ),
        }
    }

    fn stopped(self) -> &'static str {
        match self {
            Self::Storage => "Stopped waiting. A storage operation may still finish.",
            Self::ReceiveOnly => {
                "Stopped receiving. Check the outbox for incoming text. No outgoing text was selected."
            }
            Self::SendFirst => {
                "Stopped waiting. A message may have arrived. Review the protected outbox before retrying."
            }
        }
    }
}

struct Job {
    task: JoinHandle<()>,
    result: oneshot::Receiver<Result<Reply, String>>,
    invitation: Option<oneshot::Receiver<String>>,
    code: Option<String>,
    work: Work,
    observation: Option<Observation>,
}

impl Drop for Job {
    fn drop(&mut self) {
        // A blocking commit already in progress can finish. Dropping the
        // receiver prevents late results from reviving a closed panel.
        self.task.abort();
    }
}

enum Endpoint {
    Host(Ipv4Addr, String),
    Guest(String),
}

struct Link {
    exchange: Exchange,
    reviewed: Checkpoint,
    send: bool,
    host: bool,
    endpoint: Option<(Endpoint, String)>,
}

const RETRY_WINDOW: Duration = Duration::from_secs(600);

// The UI holds the only cancellation guard. No invitation or send permission
// survives this screen. The reviewed text is for display only.
struct Scheduled {
    guard: RetryRevoker,
    binding: Binding,
    sequence: u64,
    text: Zeroizing<String>,
    ip: Ipv4Addr,
    card: String,
    number: u8,
    phase: HostPhase,
}

enum HostPhase {
    Attempt(Box<HostJob>),
    Waiting { retry: Retry, due: bool },
}

type HostWork = Pin<Box<dyn Future<Output = Result<Report, String>> + Send>>;

fn reopen(binding: Binding) -> impl Fn() -> Result<(Queue, Lease), String> + Clone {
    move || store::open(binding.local_pin, binding, false)
}

struct Confirmation {
    host: PreparedHost,
    start: oneshot::Sender<HostWork>,
}

struct HostJob {
    // Never abort this owner: it must finish even if the panel disappears.
    task: JoinHandle<()>,
    confirm_by: std::time::Instant,
    ready: oneshot::Receiver<Confirmation>,
    confirm: Option<Confirmation>,
    observation: Option<Observation>,
    invitation: Option<oneshot::Receiver<String>>,
    code: Option<String>,
    result: oneshot::Receiver<Result<(Retry, String), String>>,
}

impl HostJob {
    fn available_code(&self) -> Option<&str> {
        self.code.as_deref().filter(|_| {
            self.observation
                .as_ref()
                .is_some_and(Observation::listening)
        })
    }

    fn prepare(
        runtime: &tokio::runtime::Handle,
        mut retry: Retry,
        open: impl Fn() -> Result<(Queue, Lease), String> + Clone + Send + 'static,
        context: HostContext,
        initial: Option<(Queue, Lease)>,
    ) -> Box<Self> {
        let (prepared, ready) = oneshot::channel();
        let (done, result) = oneshot::channel();
        let confirm_by = std::time::Instant::now()
            + RETRY_WINDOW
                .saturating_sub(retry.elapsed())
                .min(Duration::from_secs(120));
        let task = runtime.spawn(async move {
            let prepare_store = open.clone();
            let setup = tokio::task::spawn_blocking(move || {
                let (queue, lease) = match initial {
                    Some(pair) => pair,
                    None => prepare_store()?,
                };
                let host = retry
                    .prepare_host(context, queue, lease)?
                    .ok_or("Retry unavailable. Check the original outbox and its receipts.")?;
                Ok::<_, String>((retry, host))
            })
            .await;
            let (retry, host) = match setup {
                Ok(Ok(pair)) => pair,
                Ok(Err(error)) => {
                    let _ = done.send(Err(error));
                    return;
                }
                Err(_) => return,
            };
            let (start, decision) = oneshot::channel();
            // A closed receiver drops the prepared lease and the sender.
            let _ = prepared.send(Confirmation { host, start });
            let report = match decision.await {
                Ok(work) => work.await,
                Err(_) => Err("Host confirmation cancelled.".into()),
            };
            let notice = Work::SendFirst.exchange_notice(report);
            let finished = finish_attempt(retry, open).await;
            let _ = done.send(match finished {
                Ok(retry) => Ok((retry, notice)),
                Err(error) => Err(format!("{notice} {error}")),
            });
        });
        Box::new(Self {
            task,
            confirm_by,
            ready,
            confirm: None,
            observation: None,
            invitation: None,
            code: None,
            result,
        })
    }

    fn confirm(
        &mut self,
        service: &Service,
        binding: Binding,
        ip: Ipv4Addr,
        card: String,
    ) -> Result<(), String> {
        if std::time::Instant::now() >= self.confirm_by {
            return Err("Host confirmation expired.".into());
        }
        let Confirmation { host, start } = self.confirm.take().ok_or(INVALID)?;
        let (tx, rx) = oneshot::channel();
        self.observation = Some(host.observe());
        let work = host.host(service, binding, ip, card, tx)?;
        start.send(Box::pin(work)).map_err(|_| UNCERTAIN)?;
        self.invitation = Some(rx);
        Ok(())
    }
}

async fn finish_attempt(
    mut retry: Retry,
    open: impl FnOnce() -> Result<(Queue, Lease), String> + Send + 'static,
) -> Result<Retry, String> {
    // A cancelled native storage task may still own the lease. Wait only
    // for local cleanup; never retry a failed open or start another exchange.
    tokio::time::timeout(Duration::from_secs(10), async {
        while retry.schedule().is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| UNCERTAIN)?;
    tokio::task::spawn_blocking(move || {
        let (queue, lease) = open()?;
        let finished = retry.finish_host(&queue);
        drop(queue);
        drop(lease);
        finished?;
        Ok(retry)
    })
    .await
    .map_err(|_| UNCERTAIN)?
}

fn retry_due(retry: &mut Retry) -> Result<bool, String> {
    let schedule = retry.schedule()?;
    let evidence = schedule.evidence();
    if !evidence.offered || evidence.peer_acknowledged || evidence.receipt_confirmed {
        return Err("No unconfirmed offer to retry.".into());
    }
    let state = schedule.state();
    retry_window(state, retry.elapsed())
}

fn retry_window(state: ScheduleState, elapsed: Duration) -> Result<bool, String> {
    match state {
        ScheduleState::Waiting { due } => Ok(elapsed >= due),
        ScheduleState::Expired => Err("Retry permission expired.".into()),
        ScheduleState::Attention(Reason::Exhausted) => Err("All six attempts used.".into()),
        _ => Err("Retry stopped. Review the original outbox.".into()),
    }
}

impl Scheduled {
    fn action(&self) -> Option<Op> {
        match &self.phase {
            HostPhase::Waiting { due: true, .. } => Some(Op::PrepareAgain),
            HostPhase::Attempt(job) if job.confirm.is_some() => Some(Op::ConfirmHost(self.number)),
            HostPhase::Attempt(job) if job.available_code().is_some() => Some(Op::CopyInvitation),
            _ => None,
        }
    }

    // Polling can reveal a button, never submit a confirmation.
    fn poll(&mut self) -> Result<bool, String> {
        let job = match &mut self.phase {
            HostPhase::Waiting { retry, due } => {
                let ready = retry_due(retry)?;
                return Ok(std::mem::replace(due, ready) != ready);
            }
            HostPhase::Attempt(job) => job,
        };
        let retired = job.code.is_some() && job.available_code().is_none();
        if retired {
            job.code = None;
        }
        match job.result.try_recv() {
            Ok(Ok((mut retry, notice))) => {
                let schedule = retry.schedule()?;
                if schedule.evidence().receipt_confirmed {
                    return Err(format!(
                        "Delivered to device · Receipt confirmed for #{}. Open the outbox to review incoming messages.",
                        self.sequence
                    ));
                }
                if schedule.evidence().peer_acknowledged {
                    return Err(format!(
                        "Peer acknowledged #{}. Local receipt unconfirmed. {notice}",
                        self.sequence
                    ));
                }
                let due = retry_due(&mut retry).map_err(|reason| format!("{notice} {reason}"))?;
                self.phase = HostPhase::Waiting { retry, due };
                Ok(true)
            }
            Ok(Err(error)) => Err(error),
            Err(TryRecvError::Closed) => Err(UNCERTAIN.into()),
            Err(TryRecvError::Empty) => {
                if job.observation.is_none() && std::time::Instant::now() >= job.confirm_by {
                    return Err("Host confirmation expired. Retry permission ended.".into());
                }
                if job.confirm.is_none()
                    && job.observation.is_none()
                    && let Ok(confirm) = job.ready.try_recv()
                {
                    job.confirm = Some(confirm);
                    return Ok(true);
                }
                if let Some(rx) = &mut job.invitation
                    && let Ok(code) = rx.try_recv()
                {
                    job.code = Some(code);
                    job.invitation = None;
                    return Ok(true);
                }
                Ok(retired)
            }
        }
    }
}

enum State {
    Setup(Binding),
    Create(Binding, Option<String>),
    Review(Binding),
    // In a room retain only the offline snapshot, never a writable queue or lease.
    Preview(Box<Checkpoint>, usize),
    // A concurrent change invalidated the local save's reviewed revision.
    // Expose only this newly authenticated queue, with no send or write path.
    Changed(Box<Checkpoint>, usize),
    Ready(Box<Loaded>),
    Plan(Box<Loaded>),
    Scheduled(Box<Scheduled>),
    RetryWrite(LocalWrite),
    Link(Box<Link>),
    ForgetCopy,
    Job(Job),
    Delete(Binding, u64, [u8; 32]),
}

pub(super) struct Screen(State);

impl Screen {
    fn opened_binding(&self) -> Option<Binding> {
        match &self.0 {
            State::Ready(loaded) => Some(loaded.state.binding),
            State::Preview(state, _) => Some(state.binding),
            _ => None,
        }
    }

    pub(super) fn review_control(&self, review: &OfflineReview) -> Option<Op> {
        let binding = self.opened_binding()?;
        match review {
            OfflineReview::Compared(b) if *b == binding => Some(Op::Remember),
            OfflineReview::Remembered(b) if *b == binding => Some(Op::Forget),
            _ => None,
        }
    }

    pub(super) fn cancel_label(&self, in_room: bool) -> &'static str {
        match &self.0 {
            State::Scheduled(_) => "Cancel retries",
            State::Job(job) if job.work != Work::Storage => "Cancel exchange",
            State::Job(_) => "Stop waiting",
            _ if in_room => "Back to current chat",
            _ => "Close outbox",
        }
    }

    pub(super) fn order(&self) -> Vec<Target> {
        use Op::*;
        use Target::{Button, Input};
        let b = |op| Button(Action::Outbox(op));
        let mut order = match &self.0 {
            State::Setup(_) => vec![b(Generate), Input(Field::Invite), b(Import)],
            State::Create(_, Some(_)) => vec![b(CopyCode), b(Create)],
            State::Create(_, None) => vec![b(Create)],
            State::Review(_) => vec![b(Reveal)],
            State::Preview(state, page) => history_order(*page, pages(state)),
            State::Changed(state, page) => {
                let mut order = history_order(*page, pages(state));
                order.push(b(ForgetWrite));
                order
            }
            State::RetryWrite(_) => vec![b(RetryWrite), b(ForgetWrite)],
            State::Ready(loaded) => {
                let mut order = Vec::new();
                if let Some(page) = loaded.page {
                    order.push(b(History));
                    order.extend(history_order(page, pages(&loaded.state)));
                } else {
                    order.extend([Input(Field::Name), b(QueueText)]);
                    if !loaded.state.pending.is_empty() {
                        order.push(b(Toggle));
                    }
                    order.extend([b(Host), b(Join)]);
                    if loaded.send && !loaded.state.pending.is_empty() {
                        order.push(b(PlanHost));
                    }
                    if pages(&loaded.state) > 0 {
                        order.push(b(History));
                    }
                    order.push(b(Delete));
                }
                order
            }
            State::Plan(_) => vec![Input(Field::Ip), Input(Field::Card), b(AllowRetry)],
            State::Scheduled(plan) => {
                let mut order = vec![Button(Action::Cancel)];
                order.extend(plan.action().map(b));
                return order;
            }
            State::Link(link) if link.endpoint.is_some() => vec![b(Connect)],
            State::Link(link) if link.host => vec![Input(Field::Ip), Input(Field::Card), b(Review)],
            State::Link(_) => vec![b(CopyCard), Input(Field::Invite), b(Review)],
            State::Job(job) if job.code.is_some() => vec![b(CopyInvitation)],
            State::Job(_) => Vec::new(),
            State::ForgetCopy => return vec![Button(Action::Cancel), b(ForgetWrite)],
            State::Delete(..) => return vec![Button(Action::Cancel), b(ConfirmDelete)],
        };
        order.push(Button(Action::Cancel));
        order
    }
}

impl Rooms {
    // A cancelled worker owns its own request. Dropping the UI recovery copy
    // must remain possible while that worker still holds the storage slot.
    pub(super) fn can_forget_copy(&self) -> bool {
        matches!(self.stage, Stage::Home)
            && self.outbox.is_none()
            && self.layout_review.is_none()
            && self.identity.recovery.is_none()
            && self.identity.busy().is_none()
            && self.identity.saved(&self.service)
            && self
                .unconfirmed_save
                .as_ref()
                .is_some_and(|write| Some(write.binding.local_pin) == self.service.device_pin())
    }

    fn show_outbox(&mut self, state: State) {
        self.outbox = Some(Box::new(Screen(state)));
    }

    fn outbox_work(&mut self, work: impl FnOnce() -> Result<Reply, String> + Send + 'static) {
        let (tx, result) = oneshot::channel();
        let task = self.runtime.spawn_blocking(move || {
            let _ = tx.send(work());
        });
        self.show_outbox(State::Job(Job {
            task,
            result,
            invitation: None,
            code: None,
            work: Work::Storage,
            observation: None,
        }));
    }

    fn exchange(&mut self, exchange: Exchange, endpoint: Endpoint, send: bool) {
        let (tx, result) = oneshot::channel();
        let (sender, invitation) = oneshot::channel();
        let observation = exchange.observe();
        let task = self.runtime.spawn(async move {
            let report = match endpoint {
                Endpoint::Host(ip, card) => exchange.host(ip, card, sender).await,
                Endpoint::Guest(invite) => exchange.join(invite).await,
            };
            let _ = tx.send(report.map(Reply::Exchanged));
        });
        self.show_outbox(State::Job(Job {
            task,
            result,
            invitation: Some(invitation),
            observation: Some(observation),
            code: None,
            work: if send {
                Work::SendFirst
            } else {
                Work::ReceiveOnly
            },
        }));
    }

    pub(super) fn close_outbox(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if let Some(mut screen) = self.outbox.take() {
            self.identity
                .offline_review
                .close(matches!(&screen.0, State::Job(_) | State::Scheduled(_)));
            self.status = match &mut screen.0 {
                State::Scheduled(plan) => {
                    plan.guard.revoke();
                    match &mut plan.phase {
                        HostPhase::Attempt(job) => {
                            if !job.task.is_finished()
                                && self.identity.busy().is_none()
                                && self.identity.background_notice().is_none()
                            {
                                self.identity
                                    .track_cancelled_outbox(job.task.abort_handle());
                            }
                            Some(match job.result.try_recv() {
                                Ok(Ok((_, notice))) | Ok(Err(notice)) => notice,
                                _ if job.observation.is_none() && plan.number == 1 =>
                                    "Preparation cancelled. This attempt sent nothing.".into(),
                                _ if job.observation.is_none() =>
                                    "Preparation cancelled. This attempt sent nothing. Earlier delivery remains unconfirmed.".into(),
                                _ => job
                                    .observation
                                    .as_ref()
                                    .and_then(Observation::interrupted)
                                    .unwrap_or_else(|| Work::SendFirst.stopped().into()),
                            })
                        }
                        HostPhase::Waiting { .. } => {
                            Some("Retries cancelled. Earlier delivery remains unconfirmed.".into())
                        }
                    }
                }
                State::Job(job)
                    if job.work != Work::Storage && self.identity.saved(&self.service) =>
                {
                    Some(job.work.stop_exchange(&mut job.result, || {
                        job.observation.as_ref().and_then(Observation::interrupted)
                    }))
                }
                State::Job(job) => {
                    if job.work == Work::Storage {
                        self.identity
                            .track_cancelled_outbox(job.task.abort_handle());
                    }
                    if self.unconfirmed_save.is_some() {
                        Some("Save unconfirmed. Reopen the same outbox this launch to check the text.".into())
                    } else {
                        Some(job.work.stopped().into())
                    }
                }
                State::RetryWrite(_) => Some(format!("Local save unconfirmed. {UNCERTAIN}")),
                _ => None,
            };
            self.clear_setup(window, cx);
            self.keyboard = None;
        }
    }

    // One explicit Open (remembered) or Reveal (manual). The store checks
    // the entire expected binding under its lease. Never retry on mismatch.
    fn open_checked(&mut self, pin: [u8; 32], expected: Binding) {
        let preview = !matches!(self.stage, Stage::Home);
        self.outbox_work(move || {
            let (queue, lease) = store::open(pin, expected, false)?;
            if preview {
                return Loaded::snapshot(&queue).map(Box::new).map(Reply::Preview);
            }
            Loaded::read(queue, lease).map(Reply::Loaded)
        });
    }

    fn host_context(&mut self, binding: Binding) -> Result<HostContext, String> {
        if !matches!(self.stage, Stage::Home)
            || self.unconfirmed_save.is_some()
            || !self.identity.saved(&self.service)
            || !self
                .identity
                .offline_review
                .check(binding, self.service.device_pin())
        {
            return Err("Reopen the outbox and compare both devices before retrying.".into());
        }
        HostContext::capture(&self.service, binding)
    }

    pub(super) fn outbox_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<(), String> {
        use Op::*;
        if action == Action::Cancel {
            self.close_outbox(window, cx);
            return Ok(());
        }
        let Action::Outbox(op) = action else {
            return Ok(());
        };
        if op == Forget {
            if matches!(self.outbox.as_deref(), Some(Screen(State::Scheduled(_)))) {
                self.close_outbox(window, cx);
            }
            self.identity.offline_review.forget();
            self.status = Some("Forgot the outbox comparison. Check both devices and the outbox ID on the next open.".into());
            return Ok(());
        }
        if !self.identity.saved(&self.service)
            || self.identity.busy().is_some()
            || (self.identity.background_notice().is_some() && op.needs_storage_slot())
        {
            if matches!(self.outbox.as_deref(), Some(Screen(State::Scheduled(_)))) {
                self.close_outbox(window, cx);
            }
            self.identity.offline_review.forget();
            return Err("Finish saving or restoring this device first.".into());
        }
        let pin = self.service.device_pin().ok_or(INVALID)?;
        if !self.focus_order().contains(&Target::Button(action)) {
            return Ok(());
        }
        if let Some(Screen(State::Scheduled(plan))) = self.outbox.as_deref() {
            let binding = plan.binding;
            let context = match self.host_context(binding) {
                Ok(context) => context,
                Err(error) => {
                    self.close_outbox(window, cx);
                    return Err(error);
                }
            };
            let Some(Screen(State::Scheduled(plan))) = self.outbox.as_deref_mut() else {
                return Err(INVALID.into());
            };
            match (op, &mut plan.phase) {
                (ConfirmHost(n), HostPhase::Attempt(job)) if n == plan.number => {
                    if let Err(error) =
                        job.confirm(&self.service, binding, plan.ip, plan.card.clone())
                    {
                        self.close_outbox(window, cx);
                        return Err(error);
                    }
                }
                (CopyInvitation, HostPhase::Attempt(job)) => {
                    let code = job
                        .available_code()
                        .ok_or("Invitation no longer available.")?;
                    inspect_invite(code)?;
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()));
                    self.status = Some("Copied one-use invitation. Share privately.".into());
                }
                (PrepareAgain, HostPhase::Waiting { retry, due: true }) => {
                    if !retry_due(retry)? {
                        return Ok(());
                    }
                    let Screen(State::Scheduled(mut plan)) = *self.outbox.take().ok_or(INVALID)?
                    else {
                        return Err(INVALID.into());
                    };
                    let HostPhase::Waiting { retry, .. } = plan.phase else {
                        return Err(INVALID.into());
                    };
                    plan.number += 1;
                    plan.phase = HostPhase::Attempt(HostJob::prepare(
                        &self.runtime,
                        retry,
                        reopen(binding),
                        context,
                        None,
                    ));
                    self.show_outbox(State::Scheduled(plan));
                }
                _ => {}
            }
            return Ok(());
        }
        if op == Remember {
            if let Some(binding) = self.outbox.as_deref().and_then(Screen::opened_binding)
                && self.identity.offline_review.remember(binding, Some(pin))
            {
                self.status = Some("Remembered this outbox for this launch only.".into());
            }
            return Ok(());
        }
        let copy = |text: String, cx: &mut Context<Iarsee>| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            Some("Copied. Share privately; clipboard history may keep a copy.".to_owned())
        };
        let screen = self.outbox.as_deref_mut().map(|s| &mut s.0);
        match (op, screen) {
            (Setup, None) => {
                self.identity.offline_review.forget();
                let session = self
                    .service
                    .session_binding()
                    .map(copies::binding)
                    .ok_or(INVALID)?;
                self.clear_setup(window, cx);
                self.show_outbox(State::Setup(session));
            }
            (Generate | Import, Some(State::Setup(session))) => {
                let (binding, code) = if op == Generate {
                    let (binding, code) = generate(*session)?;
                    (binding, Some(code))
                } else {
                    (import(*session, self.invite.read(cx).value().trim())?, None)
                };
                self.clear_setup(window, cx);
                self.show_outbox(State::Create(binding, code));
            }
            (CopyCode, Some(State::Create(_, Some(code)))) => self.status = copy(code.clone(), cx),
            (Create, Some(State::Create(binding, _))) => {
                let binding = *binding;
                if self.service.session_binding().map(copies::binding) != self.binding
                    || self.binding.is_none()
                {
                    return Err(WRONG.into());
                }
                self.outbox_work(move || {
                    store::open(pin, binding, true)?;
                    Ok(Reply::Created)
                });
            }
            (Open, None) => {
                self.clear_setup(window, cx);
                if let Some(expected) = self
                    .identity
                    .offline_review
                    .for_open(&self.stage, self.binding)
                    && self.identity.offline_review.check(expected, Some(pin))
                {
                    self.open_checked(pin, expected);
                } else {
                    self.identity.offline_review.forget();
                    self.outbox_work(move || store::inspect(pin).map(Reply::Inspect));
                }
            }
            (Reveal, Some(State::Review(binding))) => {
                let binding = *binding;
                self.identity.offline_review = OfflineReview::Compared(binding);
                self.open_checked(pin, binding);
            }
            (Page(page), Some(State::Preview(state, current) | State::Changed(state, current)))
                if page < pages(state) =>
            {
                *current = page
            }
            (Page(page), Some(State::Ready(loaded))) if page < pages(&loaded.state) => {
                loaded.page = Some(page)
            }
            (History, Some(State::Ready(loaded))) => {
                loaded.page = loaded.page.is_none().then_some(0)
            }
            (Toggle, Some(State::Ready(loaded))) => loaded.send = !loaded.send,
            (PlanHost, Some(State::Ready(loaded)))
                if loaded.send && !loaded.state.pending.is_empty() =>
            {
                if !self.name.read(cx).value().is_empty() {
                    self.status = Some("Queue or clear the unsaved text first.".into());
                    return Ok(());
                }
                let binding = loaded.state.binding;
                self.host_context(binding)?;
                let Screen(State::Ready(loaded)) = *self.outbox.take().ok_or(INVALID)? else {
                    return Err(INVALID.into());
                };
                self.clear_setup(window, cx);
                self.show_outbox(State::Plan(loaded));
            }
            (AllowRetry, Some(State::Plan(loaded))) => {
                let binding = loaded.state.binding;
                let context = self.host_context(binding)?;
                let Ok(ip) = self.ip.read(cx).value().trim().parse::<Ipv4Addr>() else {
                    self.status = Some("Enter your LAN IPv4 address.".into());
                    return Ok(());
                };
                let card = self.card.read(cx).value().trim().to_owned();
                if let Err(error) = context.review_card(&card) {
                    self.status = Some(error);
                    return Ok(());
                }
                let Screen(State::Plan(loaded)) = *self.outbox.take().ok_or(INVALID)? else {
                    return Err(INVALID.into());
                };
                let Loaded {
                    queue,
                    lease,
                    state,
                    ..
                } = *loaded;
                let front = state.pending.first().ok_or(INVALID)?;
                let sequence = front.sequence;
                let text = Zeroizing::new(
                    std::str::from_utf8(front.body.as_bytes())
                        .map_err(|_| INVALID)?
                        .to_owned(),
                );
                let retry = Retry::opt_in(binding, state, RETRY_WINDOW)?;
                let guard = retry.revoker();
                self.clear_setup(window, cx);
                self.show_outbox(State::Scheduled(Box::new(Scheduled {
                    guard,
                    binding,
                    sequence,
                    text,
                    ip,
                    card,
                    number: 1,
                    phase: HostPhase::Attempt(HostJob::prepare(
                        &self.runtime,
                        retry,
                        reopen(binding),
                        context,
                        Some((queue, lease)),
                    )),
                })));
            }
            (Delete, Some(State::Ready(loaded))) => {
                let (binding, revision, digest) =
                    (loaded.state.binding, loaded.state.revision, loaded.digest);
                if !self.name.read(cx).value().trim().is_empty() {
                    return Err("Queue or clear the unsaved text first.".into());
                }
                self.clear_setup(window, cx);
                self.show_outbox(State::Delete(binding, revision, digest));
            }
            (ConfirmDelete, Some(State::Delete(binding, revision, digest))) => {
                let (binding, revision, digest) = (*binding, *revision, *digest);
                self.identity.offline_review.forget();
                self.outbox_work(move || {
                    store::delete(pin, binding, revision, digest).map(|()| Reply::Deleted)
                });
            }
            (ReviewForget, None)
                if matches!(self.stage, Stage::Home)
                    && self
                        .unconfirmed_save
                        .as_ref()
                        .is_some_and(|w| w.binding.local_pin == pin) =>
            {
                self.show_outbox(State::ForgetCopy);
            }
            (ForgetWrite, Some(State::RetryWrite(_) | State::Changed(..) | State::ForgetCopy)) => {
                LocalWrite::forget(&mut self.unconfirmed_save, pin)?;
                self.close_outbox(window, cx);
                self.status = Some(
                    "Forgot the in-memory copy. Check the outbox before entering the text again."
                        .into(),
                );
            }
            (RetryWrite, Some(State::RetryWrite(write))) if write.binding.local_pin == pin => {
                let Some(screen) = self.outbox.take() else {
                    return Err(INVALID.into());
                };
                let State::RetryWrite(write) = screen.0 else {
                    return Err(INVALID.into());
                };
                self.outbox_work(move || Ok(write.retry()));
            }
            (QueueText | Host | Join, Some(State::Ready(loaded))) => {
                let text = Zeroizing::new(self.name.read(cx).value().to_string());
                let mut attempt = [0; 16];
                if op == QueueText {
                    if self.unconfirmed_save.is_some() {
                        return Err(
                            "Resolve the previous local save before starting another.".into()
                        );
                    }
                    if text.trim().is_empty() || !iarsee_room_core::printable(&text, 4096) {
                        return Err("Queue 1–4096 UTF-8 bytes without control characters.".into());
                    }
                    if loaded.state.pending.len() >= iarsee_delivery::MAX_PENDING {
                        return Err(
                            "Outbox full. Exchange the first message before adding another.".into(),
                        );
                    }
                    SystemRandom::new()
                        .fill(&mut attempt)
                        .map_err(|_| "Could not allocate a message ID.")?;
                } else if !text.is_empty() {
                    return Err("Queue or clear the unsaved text first.".into());
                }
                let Some(screen) = self.outbox.take() else {
                    return Err(INVALID.into());
                };
                let State::Ready(loaded) = screen.0 else {
                    return Err(INVALID.into());
                };
                if op == QueueText {
                    let write = LocalWrite {
                        binding: loaded.state.binding,
                        sequence: loaded.state.next_sequence,
                        revision: loaded.state.revision,
                        digest: loaded.digest,
                        attempt,
                        text,
                    };
                    self.unconfirmed_save = Some(write.clone());
                    self.outbox_work(move || Ok(write.commit(loaded)));
                } else {
                    self.clear_setup(window, cx);
                    let Loaded {
                        queue,
                        lease,
                        state,
                        send,
                        ..
                    } = *loaded;
                    let exchange = Exchange::new(&self.service, queue, lease, &state, send)?;
                    self.show_outbox(State::Link(Box::new(Link {
                        exchange,
                        reviewed: state,
                        send,
                        host: op == Host,
                        endpoint: None,
                    })));
                }
            }
            (CopyCard, Some(State::Link(_))) => self.status = copy(self.service.card()?, cx),
            (Review, Some(State::Link(link))) => {
                link.endpoint = Some(if link.host {
                    let ip = self
                        .ip
                        .read(cx)
                        .value()
                        .trim()
                        .parse()
                        .map_err(|_| "Enter your LAN IPv4 address.")?;
                    let card = self.card.read(cx).value().trim().to_owned();
                    let guest = link.exchange.review_card(&card)?;
                    (
                        Endpoint::Host(ip, card),
                        format!("Your address: {ip} · Guest: {guest}"),
                    )
                } else {
                    let invite = self.invite.read(cx).value().trim().to_owned();
                    let host = link.exchange.review_invite(&invite)?;
                    (Endpoint::Guest(invite), format!("Host: {host}"))
                });
                self.clear_setup(window, cx);
            }
            (Connect, Some(State::Link(_))) => {
                let Some(screen) = self.outbox.take() else {
                    return Err(INVALID.into());
                };
                let State::Link(link) = screen.0 else {
                    return Err(INVALID.into());
                };
                let (endpoint, _) = link.endpoint.ok_or(INVALID)?;
                self.exchange(link.exchange, endpoint, link.send);
            }
            (CopyInvitation, Some(State::Job(job))) => {
                let code = job.code.as_ref().ok_or(INVALID)?;
                inspect_invite(code)?;
                self.status = copy(code.clone(), cx)
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn poll_outbox(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> bool {
        if self.unconfirmed_save.as_ref().is_some_and(|w| {
            !self.identity.saved(&self.service)
                || self.service.device_pin() != Some(w.binding.local_pin)
        }) {
            self.unconfirmed_save = None;
        }
        let Some(screen) = self.outbox.as_deref_mut() else {
            return false;
        };
        if !visible || !self.identity.saved(&self.service) {
            self.close_outbox(window, cx);
            return true;
        }
        if let State::Scheduled(plan) = &mut screen.0 {
            let binding = plan.binding;
            if self.identity.busy().is_some()
                || self.identity.background_notice().is_some()
                || self.host_context(binding).is_err()
            {
                self.close_outbox(window, cx);
                return true;
            }
            let Some(Screen(State::Scheduled(plan))) = self.outbox.as_deref_mut() else {
                return false;
            };
            return match plan.poll() {
                Ok(changed) => {
                    if changed && plan.action() != Some(Op::CopyInvitation) {
                        self.status = None;
                    }
                    changed
                }
                Err(notice) => {
                    self.close_outbox(window, cx);
                    self.status = Some(notice);
                    true
                }
            };
        }
        let State::Job(job) = &mut screen.0 else {
            return false;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Closed) => Err(UNCERTAIN.into()),
            Err(TryRecvError::Empty) => {
                if let Some(rx) = &mut job.invitation
                    && let Ok(code) = rx.try_recv()
                {
                    job.code = Some(code);
                    job.invitation = None;
                    return true;
                }
                return false;
            }
        };
        let work = job.work;
        self.outbox = None;
        let remembered = self.identity.offline_review.remembered().is_some();
        if !self
            .identity
            .offline_review
            .accept_result(&result, self.service.device_pin())
        {
            self.status = Some(INVALID.into());
            return true;
        }
        self.status = Some(match result {
            Ok(Reply::Created) => {
                "Protected outbox created. Review it here or leave chat to queue and exchange messages in LAN Rooms.".into()
            }
            Ok(Reply::Deleted) => "Local outbox and vault key deleted.".into(),
            Ok(Reply::Inspect(binding)) => {
                self.show_outbox(State::Review(binding));
                "Check both fingerprints before opening your outbox.".into()
            }
            Ok(Reply::Changed(state)) => {
                self.show_outbox(State::Changed(state, 0));
                "Outbox changed. Retry stopped before writing. Review the queue and your in-memory copy.".into()
            }
            Ok(Reply::Preview(state)) => {
                self.show_outbox(State::Preview(state, 0));
                "Open the outbox outside a room to queue or exchange messages.".into()
            }
            Ok(Reply::Loaded(loaded) | Reply::Queued(loaded)) => {
                self.clear_setup(window, cx);
                match &self.unconfirmed_save {
                    None => {
                        self.show_outbox(State::Ready(loaded));
                        "Offline · Opening the outbox sends nothing.".into()
                    }
                    Some(write) => match write.saved(&loaded.state) {
                        Some(status) => {
                            self.unconfirmed_save = None;
                            self.show_outbox(State::Ready(loaded));
                            match status {
                                OutboundStatus::Queued => "Queued locally · Nothing sent. The next exchange starts in receive-only mode.",
                                OutboundStatus::Submitted => "Save confirmed · Delivery is unconfirmed. Review the original pending message.",
                                OutboundStatus::Acknowledged => "Save confirmed · Delivered to the other device. No read receipt.",
                            }.into()
                        }
                        None if write.unchanged(&loaded) => {
                            self.identity.offline_review.forget();
                            self.show_outbox(State::RetryWrite(write.clone()));
                            "Needs attention · The previous local save is unconfirmed. Nothing was retried.".into()
                        }
                        None => {
                            self.identity.offline_review.forget();
                            self.show_outbox(State::Changed(Box::new(loaded.state), 0));
                            "Needs attention · Outbox changed. Retry is blocked. Review the queue before forgetting the in-memory copy.".into()
                        }
                    }
                }
            }
            Ok(Reply::RetryWrite(write)) => {
                self.show_outbox(State::RetryWrite(write));
                "Needs attention · Could not confirm the local save. This operation only checks or queues text. Check delivery before retrying.".into()
            }
            Ok(Reply::Exchanged(report)) => work.exchange_notice(Ok(report)),
            Err(error) if work != Work::Storage => work.exchange_notice(Err(error)),
            Err(error) if remembered => format!("{error} Comparison forgotten. Open again to check the fingerprints and outbox ID."),
            Err(error) => error,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Binding, OfflineReview, Op, PREFIX, Reply, Screen, Stage, State, Target, Work,
        generate, history_order, import,
    };

    const OUTBOX: Binding = Binding {
        room: [1; 32],
        local_pin: [2; 32],
        peer_pin: [3; 32],
    };

    #[test]
    fn only_a_due_waiting_schedule_exposes_another_preparation() {
        use super::{Duration, Reason, ScheduleState, retry_window};
        let due = Duration::from_secs(8);
        let waiting = ScheduleState::Waiting { due };
        assert_eq!(retry_window(waiting, Duration::ZERO), Ok(false));
        assert_eq!(retry_window(waiting, due), Ok(true));
        for blocked in [
            ScheduleState::ReceiveOnly,
            ScheduleState::InFlight,
            ScheduleState::Acknowledged,
            ScheduleState::Cancelled,
            ScheduleState::Expired,
            ScheduleState::Attention(Reason::ReceiptUnconfirmed),
            ScheduleState::Attention(Reason::ReviewChanged),
            ScheduleState::Attention(Reason::Exhausted),
        ] {
            assert!(retry_window(blocked, due).is_err());
        }
    }

    #[tokio::test]
    async fn confirmed_host_loopback_delivers_only_the_reviewed_front_and_stops_on_receipt() {
        use super::{
            Duration, Exchange, HostContext, HostJob, HostPhase, Ipv4Addr, Lease, OutboundStatus,
            Queue, Retry, Scheduled, Service, Zeroizing,
        };
        use iarsee_private_store::Store;
        use std::{fs::File, path::Path};

        fn fixture(
            root: &Path,
            binding: Binding,
            key: [u8; 32],
            texts: &[&[u8]],
        ) -> impl Fn() -> Result<(Queue, Lease), String> + Clone + use<> {
            let path = root.join("queue");
            let marker = root.join("lock");
            let mut db = Queue::open(Store::open(&path, key).unwrap(), binding, true).unwrap();
            for (index, body) in texts.iter().enumerate() {
                let seq = index as u64 + 1;
                db.enqueue(seq, [seq as u8; 16], body, false).unwrap();
            }
            drop(db);
            move || {
                let file = File::create(&marker).unwrap();
                file.try_lock().unwrap();
                let store = Store::open_existing(&path, key).unwrap();
                Ok((Queue::open(store, binding, false).unwrap(), file.into()))
            }
        }

        async fn next_change(plan: &mut Scheduled) -> Result<(), String> {
            while !plan.poll()? {
                tokio::task::yield_now().await;
            }
            Ok(())
        }

        tokio::time::timeout(Duration::from_secs(30), async {
            let runtime = tokio::runtime::Handle::current();
            let host = Service::new(&runtime);
            let guest = Service::new(&runtime);
            let binding = Binding {
                local_pin: host.device_pin().unwrap(),
                peer_pin: guest.device_pin().unwrap(),
                ..OUTBOX
            };
            let mirrored = Binding {
                local_pin: binding.peer_pin,
                peer_pin: binding.local_pin,
                ..binding
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
            let a = tempfile::tempdir_in(&root).unwrap();
            let b = tempfile::tempdir_in(&root).unwrap();
            let sender = fixture(a.path(), binding, [61; 32], &[b"first", b"later"]);
            let receiver = fixture(b.path(), mirrored, [62; 32], &[b"local only"]);
            let (queue, lease) = sender().unwrap();
            let retry =
                Retry::opt_in(binding, queue.checkpoint().unwrap(), super::RETRY_WINDOW).unwrap();
            let context = HostContext::capture(&host, binding).unwrap();
            let card = guest.card().unwrap();
            context.review_card(&card).unwrap();
            let mut plan = Scheduled {
                guard: retry.revoker(),
                binding,
                sequence: 1,
                text: Zeroizing::new("first".to_owned()),
                ip: Ipv4Addr::LOCALHOST,
                card,
                number: 1,
                phase: HostPhase::Attempt(HostJob::prepare(
                    &runtime,
                    retry,
                    sender.clone(),
                    context,
                    Some((queue, lease)),
                )),
            };
            next_change(&mut plan).await.unwrap();
            assert!(plan.action() == Some(Op::ConfirmHost(1)));
            assert!(!plan.poll().unwrap());
            let HostPhase::Attempt(job) = &mut plan.phase else {
                panic!()
            };
            assert!(job.invitation.is_none());
            job.confirm(&host, binding, plan.ip, plan.card.clone())
                .unwrap();
            assert!(
                job.confirm(&host, binding, plan.ip, plan.card.clone())
                    .is_err()
            );
            next_change(&mut plan).await.unwrap();
            assert!(plan.action() == Some(Op::CopyInvitation));
            let HostPhase::Attempt(job) = &mut plan.phase else {
                panic!()
            };
            let invite = job.available_code().unwrap().to_owned();
            assert!(job.invitation.is_none());
            let (queue, lease) = receiver().unwrap();
            let review = queue.checkpoint().unwrap();
            let client = Exchange::new(&guest, queue, lease, &review, false).unwrap();
            assert!(
                client
                    .review_invite(&invite)
                    .unwrap()
                    .starts_with("127.0.0.1:")
            );
            let report = client.join(invite).await.unwrap();
            assert!(report.received && !report.sent && !report.duplicate);

            // The listener can retire before the receipt worker completes.
            assert!(plan.action().is_none());
            let notice = match next_change(&mut plan).await {
                Ok(()) => {
                    assert!(plan.action().is_none());
                    next_change(&mut plan).await.unwrap_err()
                }
                Err(notice) => notice,
            };
            assert!(notice.contains("Receipt confirmed for #1"));
            assert!(plan.action().is_none());
            let HostPhase::Attempt(job) = &mut plan.phase else {
                panic!()
            };
            (&mut job.task).await.unwrap();
            assert!(job.code.is_none() && job.invitation.is_none());

            let sent = sender().unwrap().0.checkpoint().unwrap();
            assert_eq!(
                sent.enqueue_status(1, [1; 16], b"first", false).unwrap(),
                OutboundStatus::Acknowledged
            );
            assert_eq!(
                sent.enqueue_status(2, [2; 16], b"later", false).unwrap(),
                OutboundStatus::Queued
            );
            assert_eq!((sent.submitted_through, sent.acknowledged_through), (1, 1));
            assert_eq!(sent.pending.len(), 1);
            assert!(sent.inbound_replay.is_empty());
            let received = receiver().unwrap().0.checkpoint().unwrap();
            assert_eq!(received.inbound_replay.len(), 1);
            assert_eq!(received.inbound_replay[0].body.as_bytes(), b"first");
            assert_eq!(received.submitted_through, 0);
            assert_eq!(received.pending[0].body.as_bytes(), b"local only");
        })
        .await
        .expect("scheduled host loopback deadline");
    }

    #[tokio::test]
    async fn manual_host_preparation_waits_for_confirmation_and_finishes_cancelled_under_lease() {
        use super::{
            HostContext, HostJob, Loaded, Queue, RETRY_WINDOW, Retry, ScheduleState, Service,
        };
        use iarsee_private_store::Store;
        use std::{fs, path::Path};
        let runtime = tokio::runtime::Handle::current();
        let service = Service::new(&runtime);
        let binding = Binding {
            local_pin: service.device_pin().unwrap(),
            ..OUTBOX
        };
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("outbox-host-test-{:032x}", rand::random::<u128>()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("queue");
        let key = [52; 32];
        let mut db = Queue::open(Store::open(&path, key).unwrap(), binding, true).unwrap();
        db.enqueue(1, [7; 16], b"first", false).unwrap();
        db.enqueue(2, [8; 16], b"later", false).unwrap();
        drop(db);
        let marker = dir.join("lock");
        let open = move || {
            let file = fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&marker)
                .unwrap();
            file.try_lock().unwrap();
            let db =
                Queue::open(Store::open_existing(&path, key).unwrap(), binding, false).unwrap();
            Ok::<_, String>((db, super::Lease::from(file)))
        };
        let (db, lease) = open().unwrap();
        let mut screen = Screen(State::Ready(Loaded::read(db, lease).unwrap()));
        let button = |op| Target::Button(Action::Outbox(op));
        assert!(!screen.order().contains(&button(Op::PlanHost)));
        let State::Ready(loaded) = &mut screen.0 else {
            panic!()
        };
        loaded.send = true;
        assert!(screen.order().contains(&button(Op::PlanHost)));
        assert!(!screen.order().contains(&button(Op::AllowRetry)));
        let State::Ready(loaded) = screen.0 else {
            panic!()
        };
        let retry = Retry::opt_in(binding, loaded.state, RETRY_WINDOW).unwrap();
        let guard = retry.revoker();
        let context = HostContext::capture(&service, binding).unwrap();
        let mut job = HostJob::prepare(
            &runtime,
            retry,
            open.clone(),
            context,
            Some((loaded.queue, loaded.lease)),
        );
        let ready = (&mut job.ready).await.unwrap();
        assert!(job.invitation.is_none() && job.observation.is_none());
        assert!(matches!(
            job.result.try_recv(),
            Err(super::TryRecvError::Empty)
        ));
        drop(guard);
        drop(ready);
        let (mut retry, _) = job.result.await.unwrap().unwrap();
        assert_eq!(retry.schedule().unwrap().state(), ScheduleState::Cancelled);
        assert!(super::retry_due(&mut retry).is_err());
        let (db, lease) = open().unwrap();
        let state = db.checkpoint().unwrap();
        assert_eq!(state.submitted_through, 0);
        assert_eq!(state.pending.len(), 2);
        drop(db);
        drop(lease);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelling_before_poll_keeps_completed_exchange_evidence_and_closes_late_results() {
        use super::{Report, oneshot};
        for work in [Work::SendFirst, Work::ReceiveOnly] {
            let (tx, mut rx) = oneshot::channel();
            let report = Report {
                sent: work == Work::SendFirst,
                received: true,
                duplicate: false,
            };
            assert!(tx.send(Ok(Reply::Exchanged(report))).is_ok());
            let partial = || Some("Partial evidence".to_owned());
            let notice = work.stop_exchange(&mut rx, partial);
            assert!(!notice.contains("Partial evidence"));
            assert!(notice.contains("One new message saved"));
            assert_eq!(
                notice.contains("Delivered to device"),
                work == Work::SendFirst
            );

            let (tx, mut rx) = oneshot::channel();
            assert!(tx.send(Err("Stop retrying.".into())).is_ok());
            assert!(
                work.stop_exchange(&mut rx, partial)
                    .contains("Stop retrying.")
            );

            let (tx, mut rx) = oneshot::channel();
            assert!(
                work.stop_exchange(&mut rx, partial)
                    .contains("Partial evidence")
            );
            assert!(tx.send(Err("late".into())).is_err());

            let (tx, mut rx) = oneshot::channel();
            assert_eq!(work.stop_exchange(&mut rx, || None), work.stopped());
            assert!(tx.send(Err("late".into())).is_err());
        }
    }

    #[test]
    fn cancelled_save_reopens_without_reusing_a_sequence_or_replacing_other_text() {
        use super::{Loaded, LocalWrite, Queue, Zeroizing};
        use iarsee_private_store::Store;
        use std::{fs, path::Path};
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("outbox-test-{:032x}", rand::random::<u128>()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("queue");
        let key = [41; 32];
        let initial = Queue::open(Store::open(&path, key).unwrap(), OUTBOX, true).unwrap();
        let request = LocalWrite {
            binding: OUTBOX,
            sequence: 1,
            revision: initial.checkpoint().unwrap().revision,
            digest: initial.checkpoint().unwrap().content_digest().unwrap(),
            attempt: [7; 16],
            text: Zeroizing::new("one local save".to_owned()),
        };
        drop(initial);
        let reopen = || {
            let lease = fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("lock"))
                .unwrap();
            lease.try_lock().unwrap();
            let store = Store::open_existing(&path, key).unwrap();
            Loaded::read(Queue::open(store, OUTBOX, false).unwrap(), lease.into()).unwrap()
        };
        // Cancellation before commit: retained text is available, no automatic save.
        let first = reopen();
        assert!(first.state.pending.is_empty());
        assert!(request.saved(&first.state).is_none());
        // Lost completion after commit: the same retry only confirms the original.
        drop(request.clone().commit(first));
        let Reply::Queued(confirmed) = request.clone().commit(reopen()) else {
            panic!()
        };
        assert!(!confirmed.send);
        assert_eq!(confirmed.state.revision, request.revision + 1);
        assert_eq!(confirmed.state.pending.len(), 1);
        assert_eq!(
            request.saved(&confirmed.state),
            Some(super::OutboundStatus::Queued)
        );
        // A second valid queue can have identical counters but different text.
        let mut fork =
            Queue::open(Store::open(&dir.join("fork"), key).unwrap(), OUTBOX, true).unwrap();
        fork.enqueue(1, request.attempt, b"different earlier text", false)
            .unwrap();
        let state = fork.checkpoint().unwrap();
        assert_eq!(state.revision, confirmed.state.revision);
        assert_eq!(state.next_sequence, confirmed.state.next_sequence);
        let next = LocalWrite {
            sequence: state.next_sequence,
            revision: state.revision,
            digest: state.content_digest().unwrap(),
            attempt: [9; 16],
            ..request.clone()
        };
        drop(fork);
        assert!(!next.unchanged(&confirmed));
        assert!(matches!(next.commit(confirmed), Reply::RetryWrite(_)));
        for changed in [
            LocalWrite {
                attempt: [8; 16],
                ..request.clone()
            },
            LocalWrite {
                text: Zeroizing::new("changed".to_owned()),
                ..request.clone()
            },
            LocalWrite {
                binding: Binding {
                    room: [9; 32],
                    ..OUTBOX
                },
                ..request.clone()
            },
            LocalWrite {
                sequence: 2,
                ..request.clone()
            },
        ] {
            assert!(matches!(changed.commit(reopen()), Reply::RetryWrite(_)));
        }
        let mut other = reopen();
        assert_eq!(other.state.pending.len(), 1);
        other.queue.mark_submitted(1).unwrap();
        assert_eq!(
            request.saved(&other.queue.checkpoint().unwrap()),
            Some(super::OutboundStatus::Submitted)
        );
        other.queue.acknowledge(1).unwrap();
        drop(other);
        let latest = reopen();
        let delivered = &latest.state;
        assert_eq!(
            request.saved(delivered),
            Some(super::OutboundStatus::Acknowledged)
        );
        let mismatch = LocalWrite {
            attempt: [6; 16],
            ..request.clone()
        };
        assert!(mismatch.saved(delivered).is_none());
        assert!(!mismatch.unchanged(&latest));
        assert!(delivered.pending.is_empty());
        drop(latest);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn remembered_preview_requires_the_same_pair_in_a_chat() {
        let review = OfflineReview::Remembered(OUTBOX);
        let stage = Stage::Chat("display label".into());
        let live = Binding {
            room: [5; 32],
            ..OUTBOX
        };
        assert_eq!(review.for_open(&Stage::Home, None), Some(OUTBOX));
        assert_eq!(review.for_open(&stage, Some(live)), Some(OUTBOX));
        assert_eq!(review.for_open(&stage, None), None);
        for other in [
            Binding {
                peer_pin: [7; 32],
                ..live
            },
            Binding {
                local_pin: [8; 32],
                ..live
            },
        ] {
            assert_eq!(review.for_open(&stage, Some(other)), None);
        }
    }

    #[test]
    fn manual_open_needs_a_separate_opt_in_and_forget_requires_a_new_comparison() {
        let pin = Some(OUTBOX.local_pin);
        let mut review = OfflineReview::default();
        assert!(!review.remember(OUTBOX, pin));
        review = OfflineReview::Compared(OUTBOX);
        assert!(review.remembered().is_none());
        for screen in [
            Screen(State::Review(OUTBOX)),
            Screen(State::Setup(OUTBOX)),
            Screen(State::Create(OUTBOX, None)),
            Screen(State::Delete(OUTBOX, 1, [0; 32])),
        ] {
            assert!(screen.review_control(&review).is_none());
        }
        review.close(false);
        assert!(!review.remember(OUTBOX, pin));
        review = OfflineReview::Compared(OUTBOX);
        assert!(review.remember(OUTBOX, pin));
        review.close(false);
        assert_eq!(review.remembered(), Some(OUTBOX));
        review.forget();
        assert!(!review.remember(OUTBOX, pin));
        assert!(!review.check(OUTBOX, pin));
    }

    #[test]
    fn any_binding_or_device_change_invalidates_even_if_the_original_returns() {
        let pin = Some(OUTBOX.local_pin);
        for (actual, device) in [
            (
                Binding {
                    room: [9; 32],
                    ..OUTBOX
                },
                pin,
            ),
            (
                Binding {
                    local_pin: [9; 32],
                    ..OUTBOX
                },
                Some([9; 32]),
            ),
            (
                Binding {
                    peer_pin: [9; 32],
                    ..OUTBOX
                },
                pin,
            ),
            (OUTBOX, Some([9; 32])),
            (OUTBOX, None),
        ] {
            let mut review = OfflineReview::Remembered(OUTBOX);
            assert!(!review.check(actual, device));
            assert!(review.remembered().is_none());
            assert!(!review.check(OUTBOX, pin));
        }
    }

    #[test]
    fn cancellation_deletion_and_storage_errors_drop_the_comparison() {
        let mut review = OfflineReview::Remembered(OUTBOX);
        review.close(true);
        assert!(review.remembered().is_none());
        for result in [
            Err("storage unavailable".into()),
            Ok(Reply::Deleted),
            Ok(Reply::Created),
            Ok(Reply::Inspect(OUTBOX)),
        ] {
            let mut review = OfflineReview::Remembered(OUTBOX);
            assert!(review.accept_result(&result, Some(OUTBOX.local_pin)));
            assert!(review.remembered().is_none());
        }
    }

    #[test]
    fn offline_preview_only_navigates_retained_pages() {
        let page = |n| Target::Button(Action::Outbox(Op::Page(n)));
        assert!(history_order(0, 0).is_empty());
        assert!(history_order(0, 1).is_empty());
        assert!(history_order(0, 3) == [page(1)]);
        assert!(history_order(1, 3) == [page(0), page(2)]);
        assert!(history_order(2, 3) == [page(1)]);
    }

    #[test]
    fn stopping_an_exchange_preserves_direction_and_uncertainty() {
        assert!(Work::ReceiveOnly.stopped().contains("No outgoing text"));
        assert!(Work::SendFirst.stopped().contains("may have arrived"));
        assert!(Work::Storage.stopped().contains("may still finish"));
    }

    #[test]
    fn only_the_other_device_in_the_same_live_chat_can_import_the_code() {
        let a = Binding {
            room: [1; 32],
            local_pin: [2; 32],
            peer_pin: [3; 32],
        };
        let b = Binding {
            room: a.room,
            local_pin: a.peer_pin,
            peer_pin: a.local_pin,
        };
        let (created, code) = generate(a).unwrap();
        let joined = import(b, &code).unwrap();
        assert!(created.room == joined.room && created.room != a.room);
        assert!(created.local_pin == joined.peer_pin && created.peer_pin == joined.local_pin);
        assert!(generate(a).unwrap().0.room != created.room);
        assert!(import(a, &code).is_err());
        assert!(import(Binding { room: [4; 32], ..b }, &code).is_err());
        assert!(
            import(
                Binding {
                    local_pin: [4; 32],
                    ..b
                },
                &code
            )
            .is_err()
        );
        assert!(
            import(
                Binding {
                    peer_pin: [4; 32],
                    ..b
                },
                &code
            )
            .is_err()
        );
        assert!(import(b, &code[1..]).is_err());
        assert!(import(b, &format!("{code}X")).is_err());
        assert!(import(b, &format!("{PREFIX}{}", "!".repeat(171))).is_err());
    }

    #[test]
    fn memory_only_forget_requires_confirmation_without_access_to_storage() {
        let screen = Screen(State::ForgetCopy);
        assert!(screen.opened_binding().is_none());
        assert!(
            screen.order()
                == [
                    Target::Button(Action::Cancel),
                    Target::Button(Action::Outbox(Op::ForgetWrite))
                ]
        );
    }

    #[tokio::test]
    async fn forgetting_while_cancelled_storage_is_blocked_ignores_the_late_copy() {
        use super::{Job, LocalWrite, Zeroizing, identity::Identity, oneshot};
        let mut identity = Identity::new(&tokio::runtime::Handle::current());
        let request = LocalWrite {
            binding: OUTBOX,
            revision: 1,
            digest: [4; 32],
            sequence: 1,
            attempt: [5; 16],
            text: Zeroizing::new("private synthetic text".into()),
        };
        let mut retained = Some(request.clone());
        let (started, ready) = oneshot::channel();
        let (finish, wait) = oneshot::channel::<()>();
        let (tx, result) = oneshot::channel();
        let (done, ignored) = oneshot::channel();
        let task = tokio::task::spawn_blocking(move || {
            started.send(()).unwrap();
            if wait.blocking_recv().is_ok() {
                let _ = done.send(tx.send(Ok(Reply::RetryWrite(request))).is_err());
            }
        });
        ready.await.unwrap();
        let job = Job {
            task,
            result,
            invitation: None,
            code: None,
            work: Work::Storage,
            observation: None,
        };
        identity.track_cancelled_outbox(job.task.abort_handle());
        drop(job);
        assert!(identity.background_notice().is_some());
        assert!(Op::Open.needs_storage_slot() && Op::RetryWrite.needs_storage_slot());
        assert!(!Op::ReviewForget.needs_storage_slot() && !Op::ForgetWrite.needs_storage_slot());
        assert!(LocalWrite::forget(&mut retained, OUTBOX.peer_pin).is_err());
        LocalWrite::forget(&mut retained, OUTBOX.local_pin).unwrap();
        assert!(identity.background_notice().is_some());
        finish.send(()).unwrap();
        assert!(ignored.await.unwrap());
        assert!(retained.is_none());
    }

    #[test]
    fn deleting_needs_a_separate_confirmation_and_defaults_to_cancel() {
        let b = Binding {
            room: [1; 32],
            local_pin: [2; 32],
            peer_pin: [3; 32],
        };
        let confirm = Target::Button(Action::Outbox(Op::ConfirmDelete));
        assert!(!Screen(State::Review(b)).order().contains(&confirm));
        assert!(
            Screen(State::Delete(b, 9, [0; 32])).order()
                == [Target::Button(Action::Cancel), confirm]
        );
    }
}
