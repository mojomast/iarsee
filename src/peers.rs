//! Explicit contact sessions and local social records owned by the desktop host.
pub mod group;
pub mod identity;
pub mod play;
mod session;
pub mod social;
mod transfer;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fmt,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tailcat_rust::{
    Address, Admission, Client, ClientConfig, Identity, PeerKey, Server, ServerConfig, UdpMode,
};
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{Instant, timeout, timeout_at},
};

pub const MAX_CHAT_BYTES: usize = 4096;
pub const MAX_APP_BYTES: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum local outgoing transfers, including the one currently being offered or sent.
pub const MAX_QUEUED_FILES: usize = 4;
const INVITE_LIFETIME: Duration = Duration::from_secs(120);
const SESSION_LIFETIME: Duration = Duration::from_secs(30 * 60);
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const RELAY_REGION: i64 = 301;
const VIRTUAL_PORT: u16 = 4433;
const INVITE_PREFIX: &str = "iarsee-peer-v1";
const MAX_INVITE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OfferId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileDirection {
    Incoming,
    Outgoing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilePhase {
    Queued,
    AwaitingConsent,
    Transferring,
    Paused,
    Finishing,
    Cancelled,
    Failed(PeerError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerError {
    InvalidKey,
    InvalidInvitation,
    ExpiredInvitation,
    WrongRecipient,
    Busy,
    NotConnected,
    QueueFull,
    Unavailable,
    ConnectionFailed,
    WrongPeer,
    InvalidChat,
    InvalidApp,
    InvalidFile,
    FileLimit,
    FileIo,
    DestinationExists,
    UnknownOffer,
    CannotResume,
    InvalidTransferState,
    TransferDeclined,
    TransferFailed,
    Protocol,
    LimitExceeded,
    InvalidRoster,
}

impl fmt::Display for PeerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey => "Invalid contact public key.",
            Self::InvalidInvitation => "Invalid or unsupported invitation.",
            Self::ExpiredInvitation => "This invitation has expired.",
            Self::WrongRecipient => "This invitation is for a different contact key.",
            Self::Busy => "A contact invitation or session is already active.",
            Self::NotConnected => "There is no connected contact session.",
            Self::QueueFull => "The contact action queue is full.",
            Self::Unavailable => "The contact service is unavailable.",
            Self::ConnectionFailed => "Could not establish the encrypted contact session.",
            Self::WrongPeer => "The peer did not match the verified public key.",
            Self::InvalidChat => "Chat must be non-empty text of at most 4096 bytes.",
            Self::InvalidApp => "App messages may contain at most 4096 bytes.",
            Self::InvalidFile => "Select a regular file or a valid destination path.",
            Self::FileLimit => "The file or session transfer limit was exceeded.",
            Self::FileIo => "The selected file could not be read or saved.",
            Self::DestinationExists => "That destination already exists.",
            Self::UnknownOffer => "That file offer is no longer pending.",
            Self::CannotResume => "There is no matching interrupted download to resume.",
            Self::InvalidTransferState => "That action is no longer available for this transfer.",
            Self::TransferDeclined => "The contact declined the file.",
            Self::TransferFailed => "The contact could not save the file.",
            Self::Protocol => "The contact sent incompatible or invalid session data.",
            Self::LimitExceeded => "The contact session exceeded its resource limits.",
            Self::InvalidRoster => "A room needs a host and two or three distinct verified guests.",
        })
    }
}

impl std::error::Error for PeerError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndReason {
    Local,
    Disconnected,
    InvitationExpired,
    SessionExpired,
    Failed(PeerError),
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => f.write_str("Contact session ended."),
            Self::Disconnected => f.write_str("The contact disconnected."),
            Self::InvitationExpired => f.write_str("The invitation expired."),
            Self::SessionExpired => f.write_str("The contact session expired."),
            Self::Failed(error) => error.fmt(f),
        }
    }
}

pub struct Invitation {
    secret: String,
}

impl Invitation {
    /// Only use this for an explicit copy into the user's out-of-band workflow.
    pub fn expose_secret(&self) -> &str {
        &self.secret
    }
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invitation([redacted])")
    }
}

pub enum PeerEvent {
    InvitationReady(Invitation),
    Connected {
        peer_key: String,
    },
    ChatReceived {
        text: String,
    },
    App(Vec<u8>),
    FileOffered {
        id: OfferId,
        name: String,
        bytes: u64,
        /// Bytes available via explicit `resume_download` consent (zero for a new file).
        resume_bytes: u64,
    },
    /// Phase changes and periodic, best-effort byte updates.
    FileProgress {
        id: OfferId,
        direction: FileDirection,
        phase: FilePhase,
        transferred: u64,
        total: Option<u64>,
    },
    /// Emitted locally after publication, and on the sender after receipt confirmation.
    FileFinished {
        id: OfferId,
    },
    Ended {
        reason: EndReason,
    },
    Error(PeerError),
}

pub struct PeerEvents {
    rx: mpsc::Receiver<PeerEvent>,
}

impl PeerEvents {
    pub fn try_recv(&mut self) -> Option<PeerEvent> {
        self.rx.try_recv().ok()
    }

    #[cfg(test)]
    async fn recv(&mut self) -> Option<PeerEvent> {
        self.rx.recv().await
    }
}

struct Active {
    commands: mpsc::Sender<Command>,
    end: Option<oneshot::Sender<()>>,
    online: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    outgoing_slots: Arc<Semaphore>,
}

pub struct PeerService {
    runtime: Handle,
    identity: Identity,
    events: mpsc::Sender<PeerEvent>,
    active: Arc<Mutex<Option<Active>>>,
    network_in_use: Arc<AtomicBool>,
    relay: Relay,
    partial: transfer::PartialCache,
}

struct NetworkLease(Arc<AtomicBool>);

impl NetworkLease {
    fn acquire(in_use: &Arc<AtomicBool>) -> Result<Self, PeerError> {
        in_use
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| PeerError::Busy)?;
        Ok(Self(in_use.clone()))
    }
}

impl Drop for NetworkLease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Default)]
enum Relay {
    #[default]
    Public,
    #[cfg(test)]
    Local(tailcat_rust::Region),
}

impl Relay {
    fn permits(&self, address: &Address) -> bool {
        match self {
            Self::Public => {
                address.embedded_region().is_none() && address.region_id() == Some(RELAY_REGION)
            }
            #[cfg(test)]
            Self::Local(region) => address.embedded_region() == Some(region),
        }
    }
}

enum Command {
    Chat(String),
    App(Vec<u8>),
    Offer(OfferId, PathBuf, OwnedSemaphorePermit),
    Accept(OfferId, PathBuf, bool),
    Decline(OfferId),
    Pause(OfferId, bool),
    Cancel(OfferId),
}

enum Start {
    Invite(PeerKey),
    Join(JoinInvitation),
}

struct JoinInvitation {
    address: Address,
    recipient: PeerKey,
    expires: u64,
    token: [u8; 32],
}

impl JoinInvitation {
    fn parse(text: &str, relay: &Relay) -> Result<Self, PeerError> {
        if text.len() > MAX_INVITE_BYTES {
            return Err(PeerError::InvalidInvitation);
        }
        let mut parts = text.trim().split('.');
        let (Some(INVITE_PREFIX), Some(expires), Some(recipient), Some(token), Some(address), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(PeerError::InvalidInvitation);
        };
        let expires = expires
            .parse::<u64>()
            .map_err(|_| PeerError::InvalidInvitation)?;
        let recipient = parse_key(recipient).map_err(|_| PeerError::InvalidInvitation)?;
        let token = decode_key(token).ok_or(PeerError::InvalidInvitation)?;
        let address = Address::parse(address).map_err(|_| PeerError::InvalidInvitation)?;
        if !relay.permits(&address) {
            return Err(PeerError::InvalidInvitation);
        }
        let invitation = Self {
            address,
            recipient,
            expires,
            token,
        };
        invitation.remaining()?;
        Ok(invitation)
    }

    fn parse_contact(text: &str, relay: &Relay) -> Result<Self, PeerError> {
        if text.len() > MAX_INVITE_BYTES {
            return Err(PeerError::InvalidInvitation);
        }
        // The suffix selects the 1:1 wire version up front. Keep the common
        // envelope prefix so existing invitation-redaction rules still apply.
        let envelope = text
            .trim()
            .strip_suffix(".v2")
            .ok_or(PeerError::InvalidInvitation)?;
        Self::parse(envelope, relay)
    }

    fn remaining(&self) -> Result<Duration, PeerError> {
        let seconds = self
            .expires
            .checked_sub(unix_seconds()?)
            .filter(|&seconds| seconds > 0)
            .ok_or(PeerError::ExpiredInvitation)?;
        if seconds > INVITE_LIFETIME.as_secs() {
            return Err(PeerError::InvalidInvitation);
        }
        Ok(Duration::from_secs(seconds))
    }
}

/// Parse an invitation offline so the user can compare the host key before joining.
pub fn invitation_peer(invitation: &str) -> Result<String, PeerError> {
    let invitation = JoinInvitation::parse_contact(invitation, &Relay::Public)?;
    Ok(format_key(invitation.address.peer_key()))
}

fn unix_seconds() -> Result<u64, PeerError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|_| PeerError::Unavailable)
}

fn random_bytes() -> Result<[u8; 32], PeerError> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| PeerError::Unavailable)?;
    Ok(bytes)
}

fn format_key(key: PeerKey) -> String {
    URL_SAFE_NO_PAD.encode(key.to_bytes())
}

fn decode_key(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    (URL_SAFE_NO_PAD.decode_slice(text, &mut bytes).ok()? == bytes.len()).then_some(bytes)
}

fn parse_key(text: &str) -> Result<PeerKey, PeerError> {
    PeerKey::from_bytes(decode_key(text.trim()).ok_or(PeerError::InvalidKey)?)
        .map_err(|_| PeerError::InvalidKey)
}

impl PeerService {
    pub fn new(runtime: &Handle) -> (Self, PeerEvents) {
        let (events, rx) = mpsc::channel(64);
        (
            Self {
                runtime: runtime.clone(),
                identity: Identity::generate(),
                events,
                active: Arc::default(),
                network_in_use: Arc::default(),
                relay: Relay::Public,
                partial: transfer::PartialCache::default(),
            },
            PeerEvents { rx },
        )
    }

    pub fn public_key(&self) -> String {
        format_key(self.identity.public_key())
    }

    pub fn group_service(&self) -> (group::GroupService, group::GroupEvents) {
        group::GroupService::new(
            self.runtime.clone(),
            self.identity.clone(),
            self.relay.clone(),
            self.network_in_use.clone(),
        )
    }

    pub fn invite(&self, expected_key: &str) -> Result<(), PeerError> {
        let expected = parse_key(expected_key)?;
        if expected == self.identity.public_key() {
            return Err(PeerError::InvalidKey);
        }
        self.start(Start::Invite(expected))
    }

    pub fn join(&self, invitation: &str) -> Result<(), PeerError> {
        let invitation = JoinInvitation::parse_contact(invitation, &self.relay)?;
        if invitation.recipient != self.identity.public_key() {
            return Err(PeerError::WrongRecipient);
        }
        if invitation.address.peer_key() == self.identity.public_key() {
            return Err(PeerError::InvalidInvitation);
        }
        self.start(Start::Join(invitation))
    }

    pub fn send_chat(&self, text: String) -> Result<(), PeerError> {
        session::validate_chat(&text)?;
        self.command(Command::Chat(text))
    }

    /// Send a binary app message on the active 1:1 session.
    pub fn send_app(&self, bytes: Vec<u8>) -> Result<(), PeerError> {
        if bytes.len() > MAX_APP_BYTES {
            return Err(PeerError::InvalidApp);
        }
        self.command(Command::App(bytes))
    }

    #[cfg(test)]
    pub fn offer_file(&self, path: PathBuf) -> Result<(), PeerError> {
        self.queue_file(path).map(|_| ())
    }

    /// Queue a local file for a new offer. Re-offer the same file to let the receiver
    /// explicitly resume a matching interrupted download.
    pub fn queue_file(&self, path: PathBuf) -> Result<OfferId, PeerError> {
        session::validate_path(&path)?;
        let active = self.active.lock().unwrap();
        let active = Self::online(active.as_ref())?;
        let slot = active
            .outgoing_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| PeerError::QueueFull)?;
        let id = transfer::next_id();
        Self::send_command(active, Command::Offer(id, path, slot))?;
        Ok(id)
    }

    pub fn accept_file(&self, id: OfferId, destination: PathBuf) -> Result<(), PeerError> {
        session::validate_path(&destination)?;
        self.command(Command::Accept(id, destination, false))
    }

    /// Explicit consent to resume into a newly selected local destination.
    pub fn resume_download(&self, id: OfferId, destination: PathBuf) -> Result<(), PeerError> {
        session::validate_path(&destination)?;
        self.command(Command::Accept(id, destination, true))
    }

    pub fn decline_file(&self, id: OfferId) -> Result<(), PeerError> {
        self.command(Command::Decline(id))
    }

    /// Pause a transfer after consent. Bytes already in flight may still arrive.
    pub fn pause_file(&self, id: OfferId) -> Result<(), PeerError> {
        self.command(Command::Pause(id, true))
    }

    /// Release a local pause; the other peer may still have its own pause in force.
    pub fn resume_file(&self, id: OfferId) -> Result<(), PeerError> {
        self.command(Command::Pause(id, false))
    }

    /// Cancel a queued or active transfer before its final save/receipt step.
    pub fn cancel_file(&self, id: OfferId) -> Result<(), PeerError> {
        self.command(Command::Cancel(id))
    }

    pub fn end(&self) -> Result<(), PeerError> {
        if let Some(active) = self.active.lock().unwrap().as_mut() {
            active.cancelled.store(true, Ordering::Release);
            if let Some(end) = active.end.take() {
                let _ = end.send(());
            }
        }
        Ok(())
    }

    fn command(&self, command: Command) -> Result<(), PeerError> {
        let active = self.active.lock().unwrap();
        Self::send_command(Self::online(active.as_ref())?, command)
    }

    fn online(active: Option<&Active>) -> Result<&Active, PeerError> {
        let active = active.ok_or(PeerError::NotConnected)?;
        if active.cancelled.load(Ordering::Acquire) || !active.online.load(Ordering::Acquire) {
            return Err(PeerError::NotConnected);
        }
        Ok(active)
    }

    fn send_command(active: &Active, command: Command) -> Result<(), PeerError> {
        active
            .commands
            .try_send(command)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => PeerError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => PeerError::NotConnected,
            })
    }

    fn start(&self, start: Start) -> Result<(), PeerError> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err(PeerError::Busy);
        }
        if self.events.is_closed() {
            return Err(PeerError::Unavailable);
        }
        if self.events.capacity() < 3 {
            return Err(PeerError::QueueFull);
        }
        let lease = NetworkLease::acquire(&self.network_in_use)?;
        let (commands, rx) = mpsc::channel(16);
        let (end, stop) = oneshot::channel();
        let work = Work {
            identity: self.identity.clone(),
            events: self.events.clone(),
            commands: rx,
            online: Arc::default(),
            cancelled: Arc::default(),
            relay: self.relay.clone(),
            partial: self.partial.clone(),
        };
        *active = Some(Active {
            commands,
            end: Some(end),
            online: work.online.clone(),
            cancelled: work.cancelled.clone(),
            outgoing_slots: Arc::new(Semaphore::new(MAX_QUEUED_FILES)),
        });
        let active = self.active.clone();
        self.runtime.spawn(async move {
            let mut work = work;
            let reason = work.run(start, stop).await;
            let mut active = active.lock().unwrap();
            drop(lease);
            let _ = work.events.try_send(PeerEvent::Ended { reason });
            *active = None;
        });
        Ok(())
    }
}

impl Drop for PeerService {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

struct Work {
    identity: Identity,
    events: mpsc::Sender<PeerEvent>,
    commands: mpsc::Receiver<Command>,
    online: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    relay: Relay,
    partial: transfer::PartialCache,
}

fn emit(events: &mpsc::Sender<PeerEvent>, event: PeerEvent) -> Result<(), EndReason> {
    // Reserve one slot for the terminal event even when the UI stops consuming.
    if events.capacity() <= 1 {
        return Err(EndReason::Failed(PeerError::QueueFull));
    }
    events.try_send(event).map_err(|_| EndReason::Local)
}

impl From<PeerError> for EndReason {
    fn from(error: PeerError) -> Self {
        Self::Failed(error)
    }
}

impl Work {
    async fn run(&mut self, start: Start, mut stop: oneshot::Receiver<()>) -> EndReason {
        let reason = match start {
            Start::Invite(expected) => self.host(expected, &mut stop).await,
            Start::Join(invitation) => self.dial(invitation, &mut stop).await,
        };
        self.cancelled.store(true, Ordering::Release);
        reason.unwrap_err()
    }

    async fn host(
        &mut self,
        expected: PeerKey,
        stop: &mut oneshot::Receiver<()>,
    ) -> Result<(), EndReason> {
        let token = random_bytes()?;
        let config = server_config(self.identity.clone(), [expected], &self.relay);
        let server = tokio::select! {
            biased;
            _ = &mut *stop => return Err(EndReason::Local),
            _ = self.events.closed() => return Err(EndReason::Local),
            result = timeout(SETUP_TIMEOUT, Server::start(config)) => map_setup(result)?,
        };
        let result = async {
            let mut listener = timeout(SETUP_TIMEOUT, server.listen(VIRTUAL_PORT))
                .await
                .map_err(|_| PeerError::ConnectionFailed)?
                .map_err(|_| PeerError::ConnectionFailed)?;
            let address = server.address();
            if !self.relay.permits(&address) {
                return Err(PeerError::ConnectionFailed.into());
            }
            let deadline = Instant::now() + INVITE_LIFETIME;
            let expires = unix_seconds()? + INVITE_LIFETIME.as_secs();
            let secret = format!(
                "{INVITE_PREFIX}.{expires}.{}.{}.{}.v2",
                format_key(expected),
                URL_SAFE_NO_PAD.encode(token),
                address.encode()
            );
            emit(
                &self.events,
                PeerEvent::InvitationReady(Invitation { secret }),
            )?;
            let mut stream = timeout_at(deadline, listener.accept())
                .await
                .map_err(|_| EndReason::InvitationExpired)?
                .map_err(|_| PeerError::ConnectionFailed)?;
            if stream.peer_key() != expected {
                return Err(PeerError::WrongPeer.into());
            }
            drop(listener);
            timeout_at(
                deadline.min(Instant::now() + SETUP_TIMEOUT),
                session::contact_host_hello(&mut stream, token),
            )
            .await
            .map_err(|_| EndReason::InvitationExpired)??;
            Ok(stream)
        };
        let stream = tokio::select! {
            biased;
            _ = &mut *stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = result => result,
        };
        let result = match stream {
            Ok(stream) => self.connected(stream, expected, stop).await,
            Err(reason) => Err(reason),
        };
        self.cancelled.store(true, Ordering::Release);
        let _ = timeout(SETUP_TIMEOUT, async {
            let _ = server.revoke(expected).await;
            let _ = server.close().await;
        })
        .await;
        result
    }

    async fn dial(
        &mut self,
        invitation: JoinInvitation,
        stop: &mut oneshot::Receiver<()>,
    ) -> Result<(), EndReason> {
        let deadline = Instant::now() + invitation.remaining()?;
        let expected = invitation.address.peer_key();
        let config = client_config(self.identity.clone(), invitation.address, &self.relay);
        let client = tokio::select! {
            biased;
            _ = &mut *stop => return Err(EndReason::Local),
            _ = self.events.closed() => return Err(EndReason::Local),
            result = timeout_at(deadline.min(Instant::now() + SETUP_TIMEOUT), Client::connect(config)) => map_setup(result)?,
        };
        let establish = async {
            let mut stream = client
                .dial(VIRTUAL_PORT)
                .await
                .map_err(|_| PeerError::ConnectionFailed)?;
            if stream.peer_key() != expected {
                return Err(PeerError::WrongPeer.into());
            }
            session::contact_client_hello(&mut stream, invitation.token).await?;
            Ok(stream)
        };
        let stream = tokio::select! {
            biased;
            _ = &mut *stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = timeout_at(deadline.min(Instant::now() + SETUP_TIMEOUT), establish) => {
                result.unwrap_or(Err(PeerError::ConnectionFailed.into()))
            }
        };
        let result = match stream {
            Ok(stream) => self.connected(stream, expected, stop).await,
            Err(reason) => Err(reason),
        };
        self.cancelled.store(true, Ordering::Release);
        let _ = timeout(SETUP_TIMEOUT, client.close()).await;
        result
    }

    async fn connected(
        &mut self,
        stream: tailcat_rust::Stream,
        expected: PeerKey,
        stop: &mut oneshot::Receiver<()>,
    ) -> Result<(), EndReason> {
        self.online.store(true, Ordering::Release);
        emit(
            &self.events,
            PeerEvent::Connected {
                peer_key: format_key(expected),
            },
        )?;
        let session = session::run(
            stream,
            &self.events,
            &mut self.commands,
            self.cancelled.clone(),
            self.partial.clone(),
            self.identity.public_key(),
        );
        tokio::select! {
            biased;
            _ = stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = timeout(SESSION_LIFETIME, session) => result.unwrap_or(Err(EndReason::SessionExpired)),
        }
    }
}

fn server_config(
    identity: Identity,
    keys: impl IntoIterator<Item = PeerKey>,
    relay: &Relay,
) -> ServerConfig {
    let mut config = ServerConfig {
        key: Some(identity),
        region_id: RELAY_REGION,
        admission: Admission::Only(keys.into_iter().collect()),
        udp: UdpMode::Disabled,
        block_local_probes: true,
        max_streams_per_peer: NonZeroUsize::new(1),
        ..Default::default()
    };
    #[cfg(test)]
    if let Relay::Local(region) = relay {
        config.region = Some(region.clone());
        config.region_id = 0;
    }
    let _ = relay;
    config.recovery_timeout = Some(SETUP_TIMEOUT);
    config
}

fn client_config(identity: Identity, address: Address, relay: &Relay) -> ClientConfig {
    let mut config = ClientConfig::new(address);
    #[cfg(test)]
    if matches!(relay, Relay::Local(_)) {
        config = config.approve_embedded();
    }
    let _ = relay;
    config.identity = identity;
    config.udp = UdpMode::Disabled;
    config.block_local_probes = true;
    config.recovery_timeout = Some(SETUP_TIMEOUT);
    config
}

fn map_setup<T>(
    result: Result<tailcat_rust::Result<T>, tokio::time::error::Elapsed>,
) -> Result<T, PeerError> {
    result
        .ok()
        .and_then(Result::ok)
        .ok_or(PeerError::ConnectionFailed)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{next_event, paired_contacts};
