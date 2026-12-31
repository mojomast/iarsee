use super::*;
use ring::hmac;
use std::{
    fs::{self, File, OpenOptions},
    future::ready,
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicU64,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    task::JoinSet,
    time::{MissedTickBehavior, interval},
};

const CHUNK: usize = 16 * 1024;
const MAX_NAME_BYTES: usize = 240;
const MAX_OFFERS: u32 = 8;
const SESSION_FILE_BYTES: u64 = 64 * 1024 * 1024;
const SESSION_CHAT_MESSAGES: u32 = 1024;
const SESSION_CHAT_BYTES: usize = 1024 * 1024;
const SESSION_KEEPALIVES: u32 = 400;
pub(super) const HEARTBEAT: Duration = Duration::from_secs(5);
pub(super) const SILENCE: Duration = Duration::from_secs(20);
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(180);

const CLIENT_HELLO: u8 = 1;
const HOST_HELLO: u8 = 2;
pub(super) const KEEPALIVE: u8 = 3;
const CHAT: u8 = 4;
const OFFER: u8 = 5;
const ACCEPT: u8 = 6;
const DECLINE: u8 = 7;
const CHUNK_DATA: u8 = 8;
const FILE_END: u8 = 9;
const SAVED: u8 = 10;
const SAVE_FAILED: u8 = 11;

static NEXT_OFFER: AtomicU64 = AtomicU64::new(1);

pub(super) fn validate_chat(text: &str) -> Result<(), PeerError> {
    if text.trim().is_empty()
        || text.len() > MAX_CHAT_BYTES
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(PeerError::InvalidChat);
    }
    Ok(())
}

pub(super) fn validate_path(path: &Path) -> Result<(), PeerError> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(PeerError::InvalidFile);
    }
    #[cfg(windows)]
    if matches!(path.components().next(), Some(std::path::Component::Prefix(prefix)) if
        !matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| !valid_name(name))
    {
        return Err(PeerError::InvalidFile);
    }
    Ok(())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name.trim() == name
        && !name.ends_with('.')
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | ':' | '<' | '>' | '|' | '?' | '*' | '"' |
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' |
                '\u{2066}'..='\u{2069}')
        })
}

pub(super) struct Frame {
    pub(super) kind: u8,
    pub(super) body: Vec<u8>,
}

async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> Result<Frame, EndReason> {
    read_bounded_frame(reader, |kind, length| match kind {
        CLIENT_HELLO | HOST_HELLO => length == 32,
        KEEPALIVE => length == 0,
        CHAT => (1..=MAX_CHAT_BYTES).contains(&length),
        OFFER => (13..=12 + MAX_NAME_BYTES).contains(&length),
        CHUNK_DATA => (5..=4 + CHUNK).contains(&length),
        ACCEPT | DECLINE | FILE_END | SAVED | SAVE_FAILED => length == 4,
        _ => false,
    })
    .await
}

pub(super) async fn read_bounded_frame(
    reader: &mut (impl AsyncRead + Unpin),
    valid: impl FnOnce(u8, usize) -> bool,
) -> Result<Frame, EndReason> {
    let kind = reader
        .read_u8()
        .await
        .map_err(|_| EndReason::Disconnected)?;
    timeout(FRAME_TIMEOUT, async {
        let length = reader
            .read_u32()
            .await
            .map_err(|_| EndReason::Disconnected)? as usize;
        if !valid(kind, length) {
            return Err(PeerError::Protocol.into());
        }
        let mut body = vec![0; length];
        reader
            .read_exact(&mut body)
            .await
            .map_err(|_| EndReason::Disconnected)?;
        Ok(Frame { kind, body })
    })
    .await
    .unwrap_or(Err(EndReason::Disconnected))
}

pub(super) async fn write_frame(
    writer: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    body: &[u8],
) -> Result<(), EndReason> {
    let mut header = [kind, 0, 0, 0, 0];
    header[1..].copy_from_slice(&(body.len() as u32).to_be_bytes());
    timeout(FRAME_TIMEOUT, async {
        writer.write_all(&header).await?;
        writer.write_all(body).await
    })
    .await
    .map_err(|_| EndReason::Disconnected)?
    .map_err(|_| EndReason::Disconnected)
}

pub(super) async fn host_hello(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
) -> Result<(), EndReason> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &token);
    let hello = read_frame(stream).await?;
    if hello.kind != CLIENT_HELLO
        || hmac::verify(&key, b"iarsee-peer-v1 client", &hello.body).is_err()
    {
        return Err(PeerError::Protocol.into());
    }
    let tag = hmac::sign(&key, b"iarsee-peer-v1 host");
    write_frame(stream, HOST_HELLO, tag.as_ref()).await
}

pub(super) async fn client_hello(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
) -> Result<(), EndReason> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &token);
    let tag = hmac::sign(&key, b"iarsee-peer-v1 client");
    write_frame(stream, CLIENT_HELLO, tag.as_ref()).await?;
    let hello = read_frame(stream).await?;
    if hello.kind != HOST_HELLO || hmac::verify(&key, b"iarsee-peer-v1 host", &hello.body).is_err()
    {
        return Err(PeerError::Protocol.into());
    }
    Ok(())
}

struct Offer {
    id: OfferId,
    wire_id: u32,
    bytes: u64,
    deadline: Instant,
}

impl Offer {
    fn new(wire_id: u32, bytes: u64) -> Self {
        Self {
            id: OfferId(NEXT_OFFER.fetch_add(1, Ordering::Relaxed)),
            wire_id,
            bytes,
            deadline: Instant::now() + TRANSFER_TIMEOUT,
        }
    }
}

enum Incoming {
    Pending(Offer),
    Receiving {
        offer: Offer,
        destination: PathBuf,
        data: Vec<u8>,
    },
    Saving(Offer),
}

impl Incoming {
    fn offer(&self) -> &Offer {
        match self {
            Self::Pending(offer) | Self::Receiving { offer, .. } | Self::Saving(offer) => offer,
        }
    }
}

enum Outgoing {
    Loading,
    Pending {
        offer: Offer,
        data: Vec<u8>,
    },
    Sending {
        offer: Offer,
        data: Vec<u8>,
        offset: usize,
    },
    AwaitingReceipt(Offer),
}

impl Outgoing {
    fn offer(&self) -> Option<&Offer> {
        match self {
            Self::Pending { offer, .. }
            | Self::Sending { offer, .. }
            | Self::AwaitingReceipt(offer) => Some(offer),
            Self::Loading => None,
        }
    }
}

struct Loaded {
    name: String,
    data: Vec<u8>,
}

enum FileJob {
    Loaded(Result<Loaded, PeerError>),
    Saved(Result<(), PeerError>),
}

#[derive(Default)]
pub(super) struct Limits {
    keepalives: u32,
    chat_messages: u32,
    chat_bytes: usize,
    file_offers: u32,
    file_bytes: u64,
}

impl Limits {
    pub(super) fn keepalive(&mut self) -> Result<(), PeerError> {
        if self.keepalives >= SESSION_KEEPALIVES {
            return Err(PeerError::LimitExceeded);
        }
        self.keepalives += 1;
        Ok(())
    }

    pub(super) fn chat(&mut self, bytes: usize) -> Result<(), PeerError> {
        if self.chat_messages >= SESSION_CHAT_MESSAGES
            || self.chat_bytes + bytes > SESSION_CHAT_BYTES
        {
            return Err(PeerError::LimitExceeded);
        }
        self.chat_messages += 1;
        self.chat_bytes += bytes;
        Ok(())
    }

    fn offer(&mut self, bytes: u64) -> Result<u32, PeerError> {
        if bytes > MAX_FILE_BYTES
            || self.file_offers >= MAX_OFFERS
            || self.file_bytes + bytes > SESSION_FILE_BYTES
        {
            return Err(PeerError::FileLimit);
        }
        self.file_offers += 1;
        self.file_bytes += bytes;
        Ok(self.file_offers)
    }
}

struct TransferState {
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
    sent: Limits,
    received: Limits,
    files: JoinSet<FileJob>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for TransferState {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl TransferState {
    async fn command(
        &mut self,
        command: Command,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), EndReason> {
        match command {
            Command::Chat(text) => {
                self.sent.chat(text.len())?;
                write_frame(writer, CHAT, text.as_bytes()).await
            }
            Command::Offer(path) => {
                if self.outgoing.is_some() {
                    return Err(PeerError::Busy.into());
                }
                if self.sent.file_offers >= MAX_OFFERS {
                    return Err(PeerError::FileLimit.into());
                }
                self.outgoing = Some(Outgoing::Loading);
                self.files
                    .spawn_blocking(move || FileJob::Loaded(load_file(&path)));
                Ok(())
            }
            Command::Accept(id, destination) => {
                let offer = self.take_pending(id)?;
                write_frame(writer, ACCEPT, &offer.wire_id.to_be_bytes()).await?;
                self.incoming = Some(Incoming::Receiving {
                    offer,
                    destination,
                    data: Vec::new(),
                });
                Ok(())
            }
            Command::Decline(id) => {
                let offer = self.take_pending(id)?;
                write_frame(writer, DECLINE, &offer.wire_id.to_be_bytes()).await
            }
        }
    }

    fn take_pending(&mut self, id: OfferId) -> Result<Offer, PeerError> {
        if !matches!(&self.incoming, Some(Incoming::Pending(offer)) if offer.id == id) {
            return Err(PeerError::UnknownOffer);
        }
        let Some(Incoming::Pending(offer)) = self.incoming.take() else {
            unreachable!()
        };
        Ok(offer)
    }

    async fn receive(
        &mut self,
        frame: Frame,
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        match frame.kind {
            KEEPALIVE => return self.received.keepalive().map_err(EndReason::from),
            CHAT => {
                let text = String::from_utf8(frame.body).map_err(|_| PeerError::Protocol)?;
                validate_chat(&text).map_err(|_| PeerError::Protocol)?;
                self.received.chat(text.len())?;
                return emit(events, PeerEvent::ChatReceived { text });
            }
            CLIENT_HELLO | HOST_HELLO => return Err(PeerError::Protocol.into()),
            _ => (),
        }
        let wire_id = u32::from_be_bytes(frame.body[..4].try_into().unwrap());
        match frame.kind {
            OFFER => {
                let bytes = u64::from_be_bytes(frame.body[4..12].try_into().unwrap());
                let name =
                    std::str::from_utf8(&frame.body[12..]).map_err(|_| PeerError::Protocol)?;
                if self.incoming.is_some()
                    || !valid_name(name)
                    || self.received.offer(bytes)? != wire_id
                {
                    return Err(PeerError::Protocol.into());
                }
                let offer = Offer::new(wire_id, bytes);
                emit(
                    events,
                    PeerEvent::FileOffered {
                        id: offer.id,
                        name: name.into(),
                        bytes,
                    },
                )?;
                self.incoming = Some(Incoming::Pending(offer));
            }
            CHUNK_DATA => {
                let Some(Incoming::Receiving { offer, data, .. }) = &mut self.incoming else {
                    return Err(PeerError::Protocol.into());
                };
                let chunk = &frame.body[4..];
                let remaining = offer.bytes as usize - data.len();
                if offer.wire_id != wire_id || chunk.len() != remaining.min(CHUNK) {
                    return Err(PeerError::Protocol.into());
                }
                data.extend_from_slice(chunk);
            }
            FILE_END => {
                let Some(Incoming::Receiving {
                    offer,
                    destination,
                    data,
                }) = self.incoming.take()
                else {
                    return Err(PeerError::Protocol.into());
                };
                if offer.wire_id != wire_id || data.len() as u64 != offer.bytes {
                    return Err(PeerError::Protocol.into());
                }
                self.incoming = Some(Incoming::Saving(offer));
                let cancelled = self.cancelled.clone();
                self.files.spawn_blocking(move || {
                    FileJob::Saved(save_file(&destination, &data, &cancelled))
                });
            }
            ACCEPT | DECLINE => {
                let Some(Outgoing::Pending { offer, data }) = self.outgoing.take() else {
                    return Err(PeerError::Protocol.into());
                };
                if offer.wire_id != wire_id {
                    return Err(PeerError::Protocol.into());
                }
                if frame.kind == ACCEPT {
                    self.outgoing = Some(Outgoing::Sending {
                        offer,
                        data,
                        offset: 0,
                    });
                } else {
                    emit(events, PeerEvent::Error(PeerError::TransferDeclined))?;
                }
            }
            SAVED | SAVE_FAILED => {
                let Some(Outgoing::AwaitingReceipt(offer)) = self.outgoing.take() else {
                    return Err(PeerError::Protocol.into());
                };
                if offer.wire_id != wire_id {
                    return Err(PeerError::Protocol.into());
                }
                let event = if frame.kind == SAVED {
                    PeerEvent::FileFinished { id: offer.id }
                } else {
                    PeerEvent::Error(PeerError::TransferFailed)
                };
                emit(events, event)?;
            }
            _ => return Err(PeerError::Protocol.into()),
        }
        Ok(())
    }

    async fn send_chunk(
        &mut self,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), EndReason> {
        let Some(Outgoing::Sending {
            offer,
            data,
            offset,
        }) = self.outgoing.as_mut()
        else {
            unreachable!()
        };
        if *offset < data.len() {
            let end = (*offset + CHUNK).min(data.len());
            let mut body = Vec::with_capacity(4 + end - *offset);
            body.extend_from_slice(&offer.wire_id.to_be_bytes());
            body.extend_from_slice(&data[*offset..end]);
            write_frame(writer, CHUNK_DATA, &body).await?;
            *offset = end;
        } else {
            write_frame(writer, FILE_END, &offer.wire_id.to_be_bytes()).await?;
            let Some(Outgoing::Sending { offer, .. }) = self.outgoing.take() else {
                unreachable!()
            };
            self.outgoing = Some(Outgoing::AwaitingReceipt(offer));
        }
        Ok(())
    }

    async fn file_ready(
        &mut self,
        job: FileJob,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        match job {
            FileJob::Loaded(result) => {
                self.outgoing = None;
                let loaded = result.and_then(|loaded| {
                    let wire_id = self.sent.offer(loaded.data.len() as u64)?;
                    Ok((wire_id, loaded))
                });
                let (wire_id, Loaded { name, data }) = match loaded {
                    Ok(loaded) => loaded,
                    Err(error) => return emit(events, PeerEvent::Error(error)),
                };
                let offer = Offer::new(wire_id, data.len() as u64);
                let mut body = Vec::with_capacity(12 + name.len());
                body.extend_from_slice(&wire_id.to_be_bytes());
                body.extend_from_slice(&offer.bytes.to_be_bytes());
                body.extend_from_slice(name.as_bytes());
                write_frame(writer, OFFER, &body).await?;
                self.outgoing = Some(Outgoing::Pending { offer, data });
            }
            FileJob::Saved(result) => {
                let Some(Incoming::Saving(offer)) = self.incoming.take() else {
                    unreachable!()
                };
                let (kind, event) = match result {
                    Ok(()) => (SAVED, PeerEvent::FileFinished { id: offer.id }),
                    Err(error) => (SAVE_FAILED, PeerEvent::Error(error)),
                };
                emit(events, event)?;
                write_frame(writer, kind, &offer.wire_id.to_be_bytes()).await?;
            }
        }
        Ok(())
    }
}

pub(super) async fn run(
    stream: tailcat_rust::Stream,
    events: &mpsc::Sender<PeerEvent>,
    commands: &mut mpsc::Receiver<Command>,
    cancelled: Arc<AtomicBool>,
) -> Result<(), EndReason> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut frames) = mpsc::channel(4);
    let read = async move {
        loop {
            let frame = read_frame(&mut reader).await;
            let terminal = frame.is_err();
            if tx.send(frame).await.is_err() || terminal {
                break;
            }
        }
    };
    let mut state = TransferState {
        incoming: None,
        outgoing: None,
        sent: Limits::default(),
        received: Limits::default(),
        files: JoinSet::new(),
        cancelled,
    };
    let active = async {
        let mut heartbeat = interval(HEARTBEAT);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_frame = Instant::now();
        loop {
            tokio::select! {
                frame = frames.recv() => {
                    let frame = frame.ok_or(EndReason::Disconnected)??;
                    state.receive(frame, events).await?;
                    last_frame = Instant::now();
                }
                command = commands.recv() => {
                    let command = command.ok_or(EndReason::Local)?;
                    match state.command(command, &mut writer).await {
                        Err(EndReason::Failed(error)) => emit(events, PeerEvent::Error(error))?,
                        result => result?,
                    }
                }
                job = state.files.join_next(), if !state.files.is_empty() => {
                    let job = job.ok_or(PeerError::FileIo)?.map_err(|_| PeerError::FileIo)?;
                    state.file_ready(job, &mut writer, events).await?;
                }
                _ = ready(()), if matches!(state.outgoing, Some(Outgoing::Sending { .. })) => {
                    state.send_chunk(&mut writer).await?;
                }
                now = heartbeat.tick() => {
                    if now.saturating_duration_since(last_frame) >= SILENCE {
                        return Err(EndReason::Disconnected);
                    }
                    let expired = |offer: &Offer| offer.deadline <= now;
                    if state.incoming.as_ref().map(Incoming::offer).is_some_and(expired) ||
                        state.outgoing.as_ref().and_then(Outgoing::offer).is_some_and(expired)
                    {
                        return Err(PeerError::TransferFailed.into());
                    }
                    write_frame(&mut writer, KEEPALIVE, &[]).await?;
                }
            }
        }
    };
    tokio::pin!(active);
    tokio::select! {
        result = &mut active => result,
        () = read => active.await,
    }
}

fn load_file(path: &Path) -> Result<Loaded, PeerError> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| valid_name(name))
        .ok_or(PeerError::InvalidFile)?
        .to_owned();
    let metadata = fs::symlink_metadata(path).map_err(|_| PeerError::FileIo)?;
    if !metadata.is_file() {
        return Err(PeerError::InvalidFile);
    }
    let file = File::open(path).map_err(|_| PeerError::FileIo)?;
    let metadata = file.metadata().map_err(|_| PeerError::FileIo)?;
    if !metadata.is_file() {
        return Err(PeerError::InvalidFile);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(PeerError::FileLimit);
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| PeerError::FileIo)?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(PeerError::FileLimit);
    }
    Ok(Loaded { name, data })
}

struct StagingFile(PathBuf);

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn save_file(destination: &Path, data: &[u8], cancelled: &AtomicBool) -> Result<(), PeerError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(PeerError::TransferFailed);
    }
    let parent = destination.parent().ok_or(PeerError::InvalidFile)?;
    let temporary = parent.join(format!(
        ".iarsee-{}.part",
        URL_SAFE_NO_PAD.encode(random_bytes()?)
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|_| PeerError::FileIo)?;
    let staging = StagingFile(temporary);
    let written = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    written.map_err(|_| PeerError::FileIo)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(PeerError::TransferFailed);
    }
    // The destination is never opened for writing. Link publishes the completed
    // file in one no-replace operation, including when the destination is a symlink.
    fs::hard_link(&staging.0, destination).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => PeerError::DestinationExists,
        _ => PeerError::FileIo,
    })
}
