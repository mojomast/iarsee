//! Explicit, one-message exchanges. The live chat never enqueues a line.
use super::*;
use crate::{
    native::exchange::{Exchange, Report},
    peers::identity::outbox as store,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use iarsee_delivery::{Checkpoint, Delivery as Queue, OutboundStatus};
use keys::{Field, Target};
use ring::rand::{SecureRandom, SystemRandom};
use std::fs::File;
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
    QueueText,
    RetryWrite,
    History,
    Page(usize),
    Toggle,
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
    pub(super) fn at_top(self, screen: Option<&Screen>) -> bool {
        matches!(
            self,
            Self::CopyCard | Self::Generate | Self::Page(_) | Self::QueueText
        ) || (self == Self::History
            && matches!(screen, Some(Screen(State::Ready(loaded))) if loaded.page.is_some()))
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
    lease: File,
    state: Checkpoint,
    send: bool,
    page: Option<usize>,
}

impl Loaded {
    fn read(queue: Queue, lease: File) -> Result<Box<Self>, String> {
        let state = Self::snapshot(&queue)?;
        Ok(Box::new(Self {
            queue,
            lease,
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

    fn pages(&self) -> usize {
        (self.state.pending.len() + self.state.inbound_replay.len()).div_ceil(CHAT_PAGE)
    }
}

// Retain the exact request and the lease until an ambiguous write can be
// checked. A retry must never allocate the next sequence or a second attempt.
struct LocalWrite {
    loaded: Box<Loaded>,
    attempt: iarsee_delivery::Attempt,
    text: Zeroizing<String>,
}

impl LocalWrite {
    fn commit(mut self) -> Reply {
        let loaded = &mut self.loaded;
        let result = loaded.queue.enqueue(
            loaded.state.next_sequence,
            self.attempt,
            self.text.as_bytes(),
            false,
        );
        if matches!(result, Ok(OutboundStatus::Queued))
            && let Ok(state) = Loaded::snapshot(&loaded.queue)
        {
            loaded.state = state;
            loaded.send = false;
            Reply::Loaded(self.loaded)
        } else {
            Reply::RetryWrite(self)
        }
    }
}

enum Reply {
    Created,
    Inspect(Binding),
    Loaded(Box<Loaded>),
    RetryWrite(LocalWrite),
    Deleted,
    Exchanged(Report),
}

struct Job {
    task: JoinHandle<()>,
    result: oneshot::Receiver<Result<Reply, String>>,
    invitation: Option<oneshot::Receiver<String>>,
    code: Option<String>,
    network: bool,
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

enum State {
    Setup(Binding),
    Create(Binding, Option<String>),
    Review(Binding),
    Ready(Box<Loaded>),
    RetryWrite(LocalWrite),
    Link(Box<Link>),
    Job(Job),
    Delete(Binding, u64),
}

pub(super) struct Screen(State);

impl Screen {
    pub(super) fn cancel_label(&self) -> &'static str {
        match &self.0 {
            State::Job(job) if job.network => "Cancel exchange",
            State::Job(_) => "Stop waiting",
            State::Setup(_) | State::Create(..) => "Back to chat",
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
            State::RetryWrite(_) => vec![b(RetryWrite)],
            State::Ready(loaded) => {
                let mut order = Vec::new();
                if let Some(page) = loaded.page {
                    order.push(b(History));
                    if page > 0 {
                        order.push(b(Page(page - 1)));
                    }
                    if page + 1 < loaded.pages() {
                        order.push(b(Page(page + 1)));
                    }
                } else {
                    order.extend([Input(Field::Name), b(QueueText)]);
                    if !loaded.state.pending.is_empty() {
                        order.push(b(Toggle));
                    }
                    order.extend([b(Host), b(Join)]);
                    if loaded.pages() > 0 {
                        order.push(b(History));
                    }
                    order.push(b(Delete));
                }
                order
            }
            State::Link(link) if link.endpoint.is_some() => vec![b(Connect)],
            State::Link(link) if link.host => vec![Input(Field::Ip), Input(Field::Card), b(Review)],
            State::Link(_) => vec![b(CopyCard), Input(Field::Invite), b(Review)],
            State::Job(job) if job.code.is_some() => vec![b(CopyInvitation)],
            State::Job(_) => Vec::new(),
            State::Delete(..) => return vec![Button(Action::Cancel), b(ConfirmDelete)],
        };
        order.push(Button(Action::Cancel));
        order
    }
}

impl Rooms {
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
            network: false,
        }));
    }

    fn exchange(&mut self, exchange: Exchange, endpoint: Endpoint) {
        let (tx, result) = oneshot::channel();
        let (sender, invitation) = oneshot::channel();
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
            code: None,
            network: true,
        }));
    }

    pub(super) fn close_outbox(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        if let Some(screen) = self.outbox.take() {
            if let State::Job(job) = &screen.0 {
                if !job.network {
                    self.identity
                        .track_cancelled_outbox(job.task.abort_handle());
                }
                self.status = Some(if job.network {
                    "Stopped waiting. A message may have arrived. Review the protected outbox before retrying."
                } else {
                    "Stopped waiting. A storage operation may still finish."
                }.into());
            }
            self.clear_setup(window, cx);
            self.keyboard = None;
        }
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
        if !self.identity.saved(&self.service)
            || self.identity.busy().is_some()
            || self.identity.background_notice().is_some()
        {
            return Err("Finish saving or restoring this device first.".into());
        }
        let pin = self.service.device_pin().ok_or(INVALID)?;
        if !self.focus_order().contains(&Target::Button(action)) {
            return Ok(());
        }
        let copy = |text: String, cx: &mut Context<Iarsee>| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            Some("Copied. Share privately; clipboard history may keep a copy.".to_owned())
        };
        let screen = self.outbox.as_deref_mut().map(|s| &mut s.0);
        match (op, screen) {
            (Setup, None) => {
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
                self.outbox_work(move || store::inspect(pin).map(Reply::Inspect));
            }
            (Reveal, Some(State::Review(binding))) => {
                let binding = *binding;
                self.outbox_work(move || {
                    let (queue, lease) = store::open(pin, binding, false)?;
                    Loaded::read(queue, lease).map(Reply::Loaded)
                });
            }
            (Page(page), Some(State::Ready(loaded))) if page < loaded.pages() => {
                loaded.page = Some(page)
            }
            (History, Some(State::Ready(loaded))) => {
                loaded.page = loaded.page.is_none().then_some(0)
            }
            (Toggle, Some(State::Ready(loaded))) => loaded.send = !loaded.send,
            (Delete, Some(State::Ready(loaded))) => {
                let (binding, revision) = (loaded.state.binding, loaded.state.revision);
                if !self.name.read(cx).value().trim().is_empty() {
                    return Err("Queue or clear the unsaved text first.".into());
                }
                self.clear_setup(window, cx);
                self.show_outbox(State::Delete(binding, revision));
            }
            (ConfirmDelete, Some(State::Delete(binding, revision))) => {
                let (binding, revision) = (*binding, *revision);
                self.outbox_work(move || {
                    store::delete(pin, binding, revision).map(|()| Reply::Deleted)
                });
            }
            (RetryWrite, Some(State::RetryWrite(_))) => {
                let Some(screen) = self.outbox.take() else {
                    return Err(INVALID.into());
                };
                let State::RetryWrite(write) = screen.0 else {
                    return Err(INVALID.into());
                };
                self.outbox_work(move || Ok(write.commit()));
            }
            (QueueText | Host | Join, Some(State::Ready(loaded))) => {
                let text = Zeroizing::new(self.name.read(cx).value().to_string());
                let mut attempt = [0; 16];
                if op == QueueText {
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
                        loaded,
                        attempt,
                        text,
                    };
                    self.outbox_work(move || Ok(write.commit()));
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
                self.exchange(link.exchange, endpoint);
            }
            (CopyInvitation, Some(State::Job(job))) => {
                self.status = copy(job.code.clone().ok_or(INVALID)?, cx)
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
        let Some(screen) = self.outbox.as_deref_mut() else {
            return false;
        };
        if !visible || !self.identity.saved(&self.service) {
            self.close_outbox(window, cx);
            return true;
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
        let network = job.network;
        self.outbox = None;
        self.status = Some(match result {
            Ok(Reply::Created) => {
                "Protected outbox created. Leave the live chat to open it in LAN Rooms.".into()
            }
            Ok(Reply::Deleted) => "Local outbox and vault key deleted.".into(),
            Ok(Reply::Inspect(binding)) => {
                self.show_outbox(State::Review(binding));
                "Check both fingerprints before opening your outbox.".into()
            }
            Ok(Reply::Loaded(loaded)) => {
                self.clear_setup(window, cx);
                self.show_outbox(State::Ready(loaded));
                "Offline · Opening the outbox sends nothing.".into()
            }
            Ok(Reply::RetryWrite(write)) => {
                self.show_outbox(State::RetryWrite(write));
                "Could not confirm the local save. No text was sent.".into()
            }
            Ok(Reply::Exchanged(report)) => {
                let sent = if report.sent {
                    "Peer acknowledged one message."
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
            Err(error) if network => format!("{error} Delivery may be unconfirmed. {UNCERTAIN}"),
            Err(error) => error,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Binding, Op, PREFIX, Screen, State, Target, generate, import};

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
    fn deleting_needs_a_separate_confirmation_and_defaults_to_cancel() {
        let b = Binding {
            room: [1; 32],
            local_pin: [2; 32],
            peer_pin: [3; 32],
        };
        let confirm = Target::Button(Action::Outbox(Op::ConfirmDelete));
        assert!(!Screen(State::Review(b)).order().contains(&confirm));
        assert!(Screen(State::Delete(b, 9)).order() == [Target::Button(Action::Cancel), confirm]);
    }
}
