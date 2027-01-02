//! Private rooms have a dedicated queue, channel and event sink. This crate
//! has no dependency on the desktop, Lab, IRC, log store or plugin workers.
#![forbid(unsafe_code)]
/// Synthetic audio and a same-process loopback transport only.
pub mod voice;

mod apps;
pub mod exchange;
mod retry;
#[cfg(test)]
mod retry_tests;
pub mod studio;
pub mod sync;
mod workspace;
use apps::{Apps, Command, Gate};
pub use apps::{Panel, Snapshot};
use iarsee_direct::{Device, Host, fingerprint, inspect, join};
use iarsee_room_core::{Action, Change, DeviceId, Effect, MAX_FRAME, Room, RoomId, printable};
use retry::{Attempt, Interrupted};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt,
    net::Ipv4Addr,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime::Handle,
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Instant, timeout},
};

const LOST: &str = "Connection lost. Unacknowledged messages may not have arrived.";
const INVALID: &str = "Room data was invalid or incompatible. Session closed.";
const BUSY: &str = "Room queue full. Wait for delivery before sending more.";
const LIMIT: &str = "Room closed at its traffic or queue limit. Pair again to start a new session.";
const UNAVAILABLE: &str = "Cannot create a local device. No connection was made.";
const IO_LIMIT: Duration = Duration::from_secs(10);

/// Why a room worker ended. A local leave or cancellation drops the event sink.
#[derive(Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The connection or worker stopped without a confirmed Leave.
    Interrupted,
    /// The authenticated peer's Leave was applied by the room.
    PeerLeft,
    Protocol,
    Limit,
    /// A fixed diagnostic from direct transport setup.
    Setup(String),
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Interrupted => LOST,
            Self::PeerLeft => "Your guest or host left the room.",
            Self::Protocol => INVALID,
            Self::Limit => LIMIT,
            Self::Setup(detail) => detail,
        })
    }
}

impl From<iarsee_direct::Error> for EndReason {
    fn from(error: iarsee_direct::Error) -> Self {
        Self::Setup(error.to_string())
    }
}

pub enum Event {
    Apps(Box<Snapshot>),
    Studio(Option<Box<studio::Snapshot>>),
    StudioError(String),
    Workspace(iarsee_workspaces::Template),
    Invitation(String),
    Connected(String),
    Text(String),
    Submitted(u64),
    Acknowledged(u64),
    Ended(EndReason),
}

/// Identifies one authenticated session. A fresh invitation changes `room`
/// even for the same devices. This conveys no lasting trust or stable reconnect ID.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SessionBinding {
    /// Full SHA-256 digest of the reviewed invitation.
    pub room: [u8; 32],
    pub local_pin: [u8; 32],
    pub peer_pin: [u8; 32],
}

struct Session {
    task: JoinHandle<()>,
    events: mpsc::Receiver<(Event, Completion)>,
    writing: watch::Receiver<Option<u64>>,
    commands: mpsc::Sender<Command>,
    controls: mpsc::Sender<Command>,
    gate: Gate,
    requested: [bool; 2],
    confirmed: [u64; 2],
    peer_revoked: [u64; 2],
    checklist: apps::ChecklistSlots,
    displayed: [Option<[u8; 16]>; 2],
    studio: Option<([u8; 16], studio::Phase)>,
    studio_pending: u8,
    studio_edits: usize,
    studio_history: Option<Box<studio::History>>,
    checkpoint: Arc<OnceLock<studio::Recovery>>,
    retired: Option<[u8; 16]>,
    next: u64,
    connected: bool,
    binding: Arc<OnceLock<SessionBinding>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.connected {
            self.task.abort();
        }
    }
}

pub struct Service {
    runtime: Handle,
    device: Option<Device>,
    session: Option<Session>,
    // Coexists with a session only while a manual retry is pending.
    interrupted: Option<Interrupted>,
}

enum Pairing {
    New,
    Retry,
}

enum Start {
    Create(Ipv4Addr, String),
    Join(String),
}

struct Setup {
    checkpoint: Arc<OnceLock<studio::Recovery>>,
    device: Device,
    remote: [u8; 32],
    start: Start,
    name: String,
    retry: Option<Attempt>,
}

/// Formats a full device fingerprint for comparison during room review.
pub fn display_pin(pin: [u8; 32]) -> String {
    pin.as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| format!("{:08X}", u32::from_be_bytes(*chunk)))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn inspect_card(card: &str) -> Result<String, String> {
    fingerprint(card)
        .map(display_pin)
        .map_err(|e| e.to_string())
}
pub fn inspect_invite(invite: &str) -> Result<String, String> {
    inspect(invite)
        .map(|(address, host, _)| display_invite(address, host))
        .map_err(|e| e.to_string())
}

fn display_invite(address: std::net::SocketAddr, host: [u8; 32]) -> String {
    format!("{address} · {}", display_pin(host))
}

fn invitation_digest(invite: &str) -> [u8; 32] {
    Sha256::digest(invite.as_bytes()).into()
}

impl Service {
    pub fn save_device(&self) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
        if self.session.is_some() {
            return Err("Leave the room first.".into());
        }
        Ok(self.device.as_ref().ok_or(UNAVAILABLE)?.export())
    }
    pub fn restore_device(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Leave the room first.".into());
        }
        self.device = Some(Device::restore(bytes).map_err(|e| e.to_string())?);
        self.interrupted = None;
        Ok(())
    }
    pub fn new(runtime: &Handle) -> Self {
        Self {
            runtime: runtime.clone(),
            device: Device::generate().ok(),
            session: None,
            interrupted: None,
        }
    }
    pub fn card(&self) -> Result<String, String> {
        self.device
            .as_ref()
            .map(Device::card)
            .ok_or_else(|| UNAVAILABLE.into())
    }
    /// Public fingerprint of the current temporary or manually restored device.
    pub fn device_pin(&self) -> Option<[u8; 32]> {
        self.device.as_ref().map(Device::fingerprint)
    }
    pub fn fingerprint(&self) -> String {
        self.device_pin()
            .map(display_pin)
            .unwrap_or_else(|| UNAVAILABLE.into())
    }
    /// Available after [`Self::poll`] returns [`Event::Connected`] until
    /// [`Self::leave`] or polling [`Event::Ended`]. Performs no I/O.
    pub fn session_binding(&self) -> Option<SessionBinding> {
        self.session
            .as_ref()
            .filter(|s| s.connected)?
            .binding
            .get()
            .copied()
    }
    pub fn host(&mut self, name: &str, ip: &str, card: &str) -> Result<(), String> {
        self.start_host(name, ip, card, Pairing::New)
    }
    fn start_host(
        &mut self,
        name: &str,
        ip: &str,
        card: &str,
        pairing: Pairing,
    ) -> Result<(), String> {
        let remote = fingerprint(card).map_err(|e| e.to_string())?;
        let address = ip.parse().map_err(|_| "Choose a local IPv4 address.")?;
        self.start(name, remote, Start::Create(address, card.into()), pairing)
    }
    pub fn join(&mut self, name: &str, invite: &str) -> Result<(), String> {
        self.start_guest(name, invite, Pairing::New)
    }
    fn start_guest(&mut self, name: &str, invite: &str, pairing: Pairing) -> Result<(), String> {
        let (_, remote, guest) = inspect(invite).map_err(|e| e.to_string())?;
        if self.device_pin() != Some(guest) {
            return Err("This invitation is for another device.".into());
        }
        self.start(name, remote, Start::Join(invite.into()), pairing)
    }
    fn start(
        &mut self,
        name: &str,
        remote: [u8; 32],
        start: Start,
        pairing: Pairing,
    ) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Leave the current room first.".into());
        }
        if !printable(name, 64) {
            return Err(
                "Use a display name of 1–64 UTF-8 bytes without control characters.".into(),
            );
        }
        let device = self.device.clone().ok_or(UNAVAILABLE)?;
        if device.fingerprint() == remote {
            return Err("Choose a different device.".into());
        }
        let retry = match pairing {
            Pairing::New => {
                self.interrupted = None;
                None
            }
            Pairing::Retry => Some(self.begin_retry(remote, &start)?),
        };
        let (commands, edits) = mpsc::channel(32);
        // One approval and one cancellation per built-in, plus Studio stop.
        let (controls, priority) = mpsc::channel(5);
        // A transient write must never compete with receipts for event slots.
        let (progress, writing) = watch::channel(None);
        let rx = Commands {
            edits,
            priority,
            progress,
        };
        let checklist = apps::ChecklistSlots::new(matches!(start, Start::Create(..)));
        let (tx, events) = mpsc::channel(128);
        let tx = Events(tx);
        let gate = Gate::default();
        let worker_gate = gate.clone();
        let checkpoint = Arc::new(OnceLock::new());
        let setup = Setup {
            checkpoint: checkpoint.clone(),
            device,
            remote,
            start,
            name: name.to_owned(),
            retry,
        };
        let binding = Arc::new(OnceLock::new());
        let worker_binding = binding.clone();
        let task = self.runtime.spawn(async move {
            if let Err(reason) = connect(setup, rx, &tx, worker_gate, &worker_binding).await {
                let _ = tx.0.send((Event::Ended(reason), Completion::None)).await;
            }
        });
        self.session = Some(Session {
            checkpoint,
            task,
            events,
            writing,
            commands,
            controls,
            gate,
            requested: [false; 2],
            confirmed: [0; 2],
            peer_revoked: [0; 2],
            checklist,
            displayed: [None; 2],
            studio: None,
            studio_pending: 0,
            studio_edits: 0,
            studio_history: None,
            retired: None,
            next: 1,
            connected: false,
            binding,
        });
        Ok(())
    }
    /// Offer shared suggestions only. This grants no application access.
    pub fn share_workspace(
        &mut self,
        binding: SessionBinding,
        template: &iarsee_workspaces::Template,
    ) -> Result<(), String> {
        if self.session_binding() != Some(binding) {
            return Err(LOST.into());
        }
        let op = workspace::encode(template)?;
        self.session
            .as_ref()
            .ok_or(LOST)?
            .commands
            .try_send(Command::Workspace(op))
            .map_err(|_| BUSY.into())
    }

    pub fn studio_pending(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.studio_pending != 0)
    }

    /// A decision is valid only for the displayed offer in this session.
    /// Stop overtakes queued edits; an in-flight write cannot be withdrawn.
    pub fn studio(
        &mut self,
        expected: Option<[u8; 16]>,
        request: studio::Request,
    ) -> Result<(), String> {
        use studio::{Phase, Request};
        let s = self.session.as_mut().filter(|s| s.connected).ok_or(LOST)?;
        if expected != s.studio.map(|(id, _)| id) {
            return Err("The Studio instance changed. Review it again.".into());
        }
        let decision = matches!(
            request,
            Request::Share(_) | Request::Approve | Request::Sync
        );
        if decision && s.studio_pending != 0 {
            return Err(BUSY.into());
        }
        match (&request, s.studio) {
            (Request::Share(project), None) => {
                iarsee_studio::export(project)?;
                studio::check_size(project)?;
            }
            (Request::Approve, Some((_, Phase::Review | Phase::Recovery)))
            | (Request::Sync, Some((_, Phase::Sync)))
            | (Request::Edit(_), Some((_, Phase::Active))) => {}
            (Request::Stop, Some((id, _))) => {
                let permit = s.controls.try_reserve().map_err(|_| BUSY)?;
                s.retired = Some(id);
                s.studio = None;
                s.studio_history = None;
                s.studio_pending += 1;
                permit.send(Command::Studio(expected, Box::new(request)));
                return Ok(());
            }
            _ => return Err("This Studio action is no longer available.".into()),
        }
        s.commands
            .try_send(Command::Studio(expected, Box::new(request)))
            .map_err(|_| BUSY)?;
        s.studio_pending += u8::from(decision);
        if !decision {
            s.studio_edits += 1;
        }
        Ok(())
    }

    pub fn send(&mut self, text: &str) -> Result<u64, String> {
        if !printable(text, 4096) {
            return Err("Send 1–4096 UTF-8 bytes without control characters.".into());
        }
        let s = self.session.as_mut().filter(|s| s.connected).ok_or(LOST)?;
        let id = s.next;
        s.commands
            .try_send(Command::Text(id, text.into()))
            .map_err(|_| BUSY)?;
        s.next += 1;
        Ok(id)
    }
    /// Best-effort local progress only. A fast write may finish between polls.
    /// Only Submitted and Acknowledged confirm later delivery stages.
    pub fn sending(&self) -> Option<u64> {
        let session = self.session.as_ref().filter(|s| s.connected)?;
        *session.writing.borrow()
    }
    pub fn leave(&mut self) {
        self.interrupted = None;
        if let Some(session) = self.session.take()
            && session.connected
        {
            // Dropping the event receiver signals the writer; bound shutdown
            // even if the remote device stopped consuming data.
            let abort = session.task.abort_handle();
            self.runtime.spawn(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                abort.abort();
            });
        }
    }
    pub fn poll(&mut self) -> Option<Event> {
        let s = self.session.as_mut()?;
        let (mut event, completion) = match s.events.try_recv() {
            Ok(update) => update,
            Err(mpsc::error::TryRecvError::Empty) => return None,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                (Event::Ended(EndReason::Interrupted), Completion::None)
            }
        };
        let logs = match completion {
            Completion::None => None,
            Completion::Studio(origin, logs) => {
                match origin {
                    StudioOrigin::Decision => s.studio_pending -= 1,
                    StudioOrigin::Edit => s.studio_edits -= 1,
                    StudioOrigin::Peer => {}
                }
                logs
            }
        };
        match event {
            Event::Studio(ref mut next) => {
                if next
                    .as_ref()
                    .is_some_and(|state| Some(state.instance) == s.retired)
                {
                    *next = None;
                }
                s.studio = next.as_ref().map(|state| (state.instance, state.phase));
                s.studio_history = logs.and_then(|logs| {
                    logs.attach(*s.binding.get()?, next.as_deref()?)
                        .map(Box::new)
                });
            }
            Event::Apps(ref mut snapshot) => {
                snapshot.reconcile(&s.gate, &mut s.requested);
                s.checklist.observe(snapshot);
                s.displayed = snapshot.instances;
                s.confirmed = snapshot.confirmed;
                s.peer_revoked = snapshot.peer_revoked;
            }
            Event::Connected(_) => {
                s.connected = true;
                if let Some(mut prior) = self.interrupted.take() {
                    prior.finish(true);
                }
            }
            Event::Ended(ref reason) => {
                if s.connected && *reason == EndReason::Interrupted {
                    self.interrupted = s.binding.get().copied().and_then(Interrupted::new);
                    if let Some(prior) = &mut self.interrupted
                        && let Some(saved) = s.checkpoint.get()
                        && Some(saved.instance) != s.retired
                        && s.studio.is_some_and(|(id, phase)| {
                            id == saved.instance
                                && !matches!(phase, studio::Phase::Offered | studio::Phase::Review)
                        })
                    {
                        prior.studio = Some(s.checkpoint.clone());
                    }
                } else if let Some(prior) = &mut self.interrupted {
                    prior.finish(false);
                }
                self.session = None;
            }
            _ => {}
        }
        Some(event)
    }
}

struct Commands {
    priority: mpsc::Receiver<Command>,
    edits: mpsc::Receiver<Command>,
    progress: watch::Sender<Option<u64>>,
}

impl Commands {
    async fn recv(&mut self) -> Option<Command> {
        tokio::select! {
            biased;
            control = self.priority.recv() => control,
            edit = self.edits.recv() => edit,
        }
    }
}
// Keep local completion and its visible result in the same queue slot.
// A peer snapshot or a stale edit error must never release a decision.
enum Completion {
    None,
    Studio(StudioOrigin, Option<Box<studio::Logs>>),
}

enum StudioOrigin {
    Decision,
    Edit,
    Peer,
}

struct Events(mpsc::Sender<(Event, Completion)>);

impl Events {
    fn try_send(&self, event: Event) -> Result<(), ()> {
        self.0.try_send((event, Completion::None)).map_err(|_| ())
    }
}
async fn connect(
    setup: Setup,
    commands: Commands,
    events: &Events,
    gate: Gate,
    binding: &OnceLock<SessionBinding>,
) -> Result<(), EndReason> {
    let source = DeviceId(setup.remote);
    let deadline = setup.retry.as_ref().map(|retry| retry.deadline);
    let handshake = handshake(setup, events, gate, binding);
    let (channel, room, apps) = match deadline {
        Some(end) => tokio::time::timeout_at(end, handshake)
            .await
            .map_err(|_| retry::expired())??,
        None => handshake.await?,
    };
    run(channel, room, source, commands, events, apps).await
}

async fn handshake(
    setup: Setup,
    events: &Events,
    gate: Gate,
    binding: &OnceLock<SessionBinding>,
) -> Result<(iarsee_direct::Channel, Room, Apps), EndReason> {
    let Setup {
        checkpoint,
        device,
        remote,
        start,
        name,
        retry,
    } = setup;
    if let Some(attempt) = &retry {
        attempt.check_deadline()?;
    }
    let (mut channel, invite, creator) = match start {
        Start::Create(ip, card) => {
            let host = Host::bind(&device, ip, &card).await?;
            let invite = host.invitation();
            if let Some(attempt) = &retry {
                attempt.check_host_invite(&invite)?;
            }
            events
                .try_send(Event::Invitation(invite.clone()))
                .map_err(|_| EndReason::Limit)?;
            (host.accept().await?, invite, true)
        }
        Start::Join(invite) => (join(&device, &invite).await?, invite, false),
    };
    // Bind the transcript to the exact reviewed one-time invitation.
    let digest = invitation_digest(&invite);
    let id = RoomId(digest[..16].try_into().unwrap());
    let local_pin = device.fingerprint();
    let source = DeviceId(remote);
    let room =
        Room::open(id, DeviceId(local_pin), source, creator).map_err(|_| EndReason::Protocol)?;
    let mut hello = Vec::from(id.0);
    if let Some(attempt) = &retry {
        attempt.extend_hello(&mut hello);
    }
    let prefix_len = hello.len();
    let prior = retry
        .as_ref()
        .and_then(|a| a.studio.as_ref())
        .and_then(|s| s.get());
    if let Some(saved) = prior {
        hello.push(0);
        hello.extend_from_slice(&saved.instance);
    }
    hello.extend_from_slice(name.as_bytes());
    write(&mut channel, &hello).await?;
    let peer = timeout(IO_LIMIT, read(&mut channel))
        .await
        .map_err(|_| EndReason::Interrupted)??;
    let suffix = peer
        .strip_prefix(&hello[..prefix_len])
        .ok_or(EndReason::Protocol)?;
    // A NUL cannot start a display name. Advertise only the previous
    // instance inside the authenticated retry, never its edits or grants.
    let (remote_copy, bytes) = match (retry.is_some(), suffix) {
        (true, [0, rest @ ..]) => {
            let (id, bytes) = rest.split_at_checked(16).ok_or(EndReason::Protocol)?;
            (Some(id), bytes)
        }
        _ => (None, suffix),
    };
    let name = std::str::from_utf8(bytes)
        .ok()
        .filter(|s| printable(s, 64))
        .ok_or(EndReason::Protocol)?;
    if let Some(attempt) = &retry {
        attempt.check_deadline()?;
    }
    binding
        .set(SessionBinding {
            room: digest,
            local_pin,
            peer_pin: remote,
        })
        .map_err(|_| EndReason::Protocol)?;
    let mut apps = Apps::new(id, local_pin, remote, creator, gate);
    apps.studio.checkpoint_on_drop(checkpoint);
    let mismatch = prior.map(|saved| saved.instance.as_slice()) != remote_copy;
    if let Some(prior) = prior.filter(|_| !mismatch) {
        apps.studio
            .restore(prior)
            .map_err(|_| EndReason::Protocol)?;
    }
    events
        .try_send(Event::Connected(name.to_owned()))
        .map_err(|_| EndReason::Limit)?;
    if mismatch {
        events
            .try_send(Event::StudioError(
                "Studio recovery copies did not match. Share a fresh project to start over.".into(),
            ))
            .map_err(|_| EndReason::Limit)?;
    } else if apps.studio.snapshot().is_some() {
        publish_studio(&apps.studio, events)?;
    }
    Ok((channel, room, apps))
}

async fn write(w: &mut (impl AsyncWrite + Unpin), frame: &[u8]) -> Result<(), EndReason> {
    timeout(IO_LIMIT, async {
        w.write_u32(frame.len() as u32).await?;
        w.write_all(frame).await?;
        w.flush().await
    })
    .await
    .map_err(|_| EndReason::Interrupted)?
    .map_err(|_| EndReason::Interrupted)
}

async fn write_text(
    writer: &mut (impl AsyncWrite + Unpin),
    frame: &[u8],
    id: u64,
    progress: &watch::Sender<Option<u64>>,
) -> Result<(), EndReason> {
    progress.send_replace(Some(id));
    let result = write(writer, frame).await;
    progress.send_replace(None);
    result
}

#[cfg(test)]
#[tokio::test]
async fn sending_only_identifies_the_active_text_write_until_success_or_failure() {
    let (progress, writing) = watch::channel(None);
    for interrupt in [false, true] {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let send = write_text(&mut writer, b"chat", 17, &progress);
        let observe = async {
            assert_eq!(reader.read_u8().await.unwrap(), 0);
            assert_eq!(*writing.borrow(), Some(17));
            if !interrupt {
                let mut rest = [0; 7];
                reader.read_exact(&mut rest).await.unwrap();
                assert_eq!(&rest, b"\0\0\x04chat");
            }
            drop(reader);
        };
        let (result, ()) = tokio::join!(send, observe);
        assert_eq!(
            result,
            if interrupt {
                Err(EndReason::Interrupted)
            } else {
                Ok(())
            }
        );
        assert_eq!(*writing.borrow(), None);
    }
}

async fn read(r: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, EndReason> {
    let n = r.read_u32().await.map_err(|_| EndReason::Interrupted)? as usize;
    if n > MAX_FRAME {
        return Err(EndReason::Protocol);
    }
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes)
        .await
        .map_err(|_| EndReason::Interrupted)?;
    Ok(bytes)
}

async fn run(
    channel: iarsee_direct::Channel,
    mut room: Room,
    source: DeviceId,
    mut commands: Commands,
    events: &Events,
    mut apps: Apps,
) -> Result<(), EndReason> {
    use EndReason::{Interrupted, Limit, Protocol};
    let (mut reader, mut writer) = tokio::io::split(channel);
    let mut pending = BTreeMap::new();
    let period = Duration::from_secs(5);
    let mut beat = tokio::time::interval_at(Instant::now() + period, period);
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last = Instant::now();
    let mut budget = 256;
    let mut attempts = 0;
    loop {
        // Preserve a partially read header/body across command and timer ticks.
        let frame = timeout(Duration::from_secs(25), read(&mut reader));
        tokio::pin!(frame);
        let data = loop {
            tokio::select! {
                biased;
                _=events.0.closed()=>{
                    if let Ok((_,bytes))=room.local(Action::Leave) {
                        write(&mut writer,&bytes).await?;
                        // Keep the socket alive while the peer consumes Leave.
                        // An immediate close with unread data can reset TCP.
                        let _=timeout(Duration::from_millis(750),&mut frame).await;
                        let _=writer.shutdown().await;
                    }
                    return Ok(());
                }
                value=&mut frame=>break value.map_err(|_|Interrupted)??,
                cmd=commands.recv(), if room.unacknowledged()<iarsee_room_core::WINDOW=>{
                    match cmd {
                        None=>return Ok(()),
                        Some(Command::Text(id,text))=>{
                            let (sent,bytes)=room.local(Action::Message(text)).map_err(|_|Limit)?;
                            write_text(&mut writer,&bytes,id,&commands.progress).await?;
                            pending.insert(sent.1,id);
                            events.try_send(Event::Submitted(id)).map_err(|_|Limit)?;
                        }
                        Some(Command::Workspace(op))=>{
                            let (_, bytes) = room.application(op).map_err(|_|Limit)?;
                            write(&mut writer, &bytes).await?;
                        }
                        Some(Command::Studio(expected, request))=>{
                            let origin = match &*request {
                                studio::Request::Edit(_) => StudioOrigin::Edit,
                                _ => StudioOrigin::Decision,
                            };
                            let result = match apps.studio.local(*request, expected) {
                                Ok(op) => {
                                    let (_,bytes)=room.application(op).map_err(|_|Limit)?;
                                    write(&mut writer,&bytes).await?;
                                    Event::Studio(apps.studio.snapshot().map(Box::new))
                                }
                                Err(error) => Event::StudioError(error),
                            };
                            let logs = apps.studio.active_logs();
                            events.0.try_send((result, Completion::Studio(origin, logs))).map_err(|_|Limit)?;
                        }
                        Some(cmd)=>{
                            if let Some(op)=apps.local(cmd).map_err(|_|Protocol)? {
                                let (_,bytes)=room.application(op).map_err(|_|Limit)?;
                                write(&mut writer,&bytes).await?;
                                apps.notify(events).map_err(|_|Limit)?;
                            }
                        }
                    }
                }
                _=beat.tick()=>{
                    if attempts>=3{return Err(Interrupted);}
                    if room.unacknowledged()>0{
                        attempts+=1;
                    }
                    // TCP handles retransmission. Replaying an application
                    // frame here could outlive its permission.
                    write(&mut writer,&[]).await?;
                }
            }
        };
        if last.elapsed() >= Duration::from_secs(1) {
            budget = 256;
            last = Instant::now();
        }
        if budget == 0 {
            return Err(Limit);
        }
        budget -= 1;
        if data.is_empty() {
            continue;
        }
        let update = room.receive(source, &data).map_err(|_| Protocol)?;
        match update.effect {
            Effect::Applied(_, Change::Text(text)) => {
                events.try_send(Event::Text(text)).map_err(|_| Limit)?
            }
            Effect::Applied(_, Change::Left) => {
                for reply in update.replies {
                    let _ = write(&mut writer, &reply).await;
                }
                return Err(EndReason::PeerLeft);
            }
            Effect::Applied(_, Change::App(op)) if workspace::handles(&op) => {
                let template = workspace::decode(op).map_err(|_| Protocol)?;
                events
                    .try_send(Event::Workspace(template))
                    .map_err(|_| Limit)?;
            }
            Effect::Applied(_, Change::App(op)) if studio::handles(&op) => {
                apps.studio.remote(op).map_err(|_| Protocol)?;
                publish_studio(&apps.studio, events)?;
            }
            Effect::Applied(_, Change::App(op)) => {
                apps.remote(op).map_err(|_| Protocol)?;
                apps.notify(events).map_err(|_| Limit)?;
            }
            Effect::Applied(_, _) => return Err(Protocol),
            Effect::Acknowledged(ids) => {
                attempts = 0;
                for seq in ids {
                    if let Some(id) = pending.remove(&seq) {
                        events
                            .try_send(Event::Acknowledged(id))
                            .map_err(|_| Limit)?;
                    }
                }
            }
            // Direct TLS is ordered. A gap here indicates a protocol failure;
            // retransmission windows are for transports that can reorder.
            Effect::Replay | Effect::Gap => return Err(Protocol),
            Effect::Duplicate => {}
        }
        for reply in update.replies {
            write(&mut writer, &reply).await?;
        }
    }
}

fn publish_studio(state: &studio::Studio, events: &Events) -> Result<(), EndReason> {
    events
        .0
        .try_send((
            Event::Studio(state.snapshot().map(Box::new)),
            Completion::Studio(StudioOrigin::Peer, state.active_logs()),
        ))
        .map_err(|_| EndReason::Limit)
}
