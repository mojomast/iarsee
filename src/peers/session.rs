use super::{transfer::Transfers, *};
use ring::hmac;
use std::{future::ready, path::Path};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{MissedTickBehavior, interval},
};

pub(super) const MAX_NAME_BYTES: usize = 240;
const SESSION_CHAT_MESSAGES: u32 = 1024;
const SESSION_CHAT_BYTES: usize = 1024 * 1024;
const SESSION_APP_MESSAGES: u32 = 4096;
const SESSION_APP_BYTES: usize = 4 * 1024 * 1024;
const SESSION_KEEPALIVES: u32 = 400;
pub(super) const HEARTBEAT: Duration = Duration::from_secs(5);
pub(super) const SILENCE: Duration = Duration::from_secs(20);
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);

const CLIENT_HELLO: u8 = 1;
const HOST_HELLO: u8 = 2;
pub(super) const KEEPALIVE: u8 = 3;
const CHAT: u8 = 4;
pub(super) const APP: u8 = 12;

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

pub(super) fn valid_name(name: &str) -> bool {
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
        KEEPALIVE => length == 0,
        CHAT => (1..=MAX_CHAT_BYTES).contains(&length),
        APP => length <= MAX_APP_BYTES,
        _ => transfer::valid_frame(kind, length),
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
    authenticate_host(
        stream,
        token,
        b"iarsee-peer-v1 client",
        b"iarsee-peer-v1 host",
    )
    .await
}

pub(super) async fn contact_host_hello(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
) -> Result<(), EndReason> {
    authenticate_host(
        stream,
        token,
        b"iarsee-peer-v2 client",
        b"iarsee-peer-v2 host",
    )
    .await
}

async fn authenticate_host(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
    client_label: &[u8],
    host_label: &[u8],
) -> Result<(), EndReason> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &token);
    let hello = read_bounded_frame(stream, |kind, len| kind == CLIENT_HELLO && len == 32).await?;
    hmac::verify(&key, client_label, &hello.body).map_err(|_| PeerError::Protocol)?;
    let tag = hmac::sign(&key, host_label);
    write_frame(stream, HOST_HELLO, tag.as_ref()).await
}

pub(super) async fn client_hello(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
) -> Result<(), EndReason> {
    authenticate_client(
        stream,
        token,
        b"iarsee-peer-v1 client",
        b"iarsee-peer-v1 host",
    )
    .await
}

pub(super) async fn contact_client_hello(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
) -> Result<(), EndReason> {
    authenticate_client(
        stream,
        token,
        b"iarsee-peer-v2 client",
        b"iarsee-peer-v2 host",
    )
    .await
}

async fn authenticate_client(
    stream: &mut tailcat_rust::Stream,
    token: [u8; 32],
    client_label: &[u8],
    host_label: &[u8],
) -> Result<(), EndReason> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &token);
    let tag = hmac::sign(&key, client_label);
    write_frame(stream, CLIENT_HELLO, tag.as_ref()).await?;
    let hello = read_bounded_frame(stream, |kind, len| kind == HOST_HELLO && len == 32).await?;
    hmac::verify(&key, host_label, &hello.body).map_err(|_| PeerError::Protocol)?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Limits {
    keepalives: u32,
    chat_messages: u32,
    chat_bytes: usize,
    app_messages: u32,
    app_bytes: usize,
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

    fn app(&mut self, bytes: usize) -> Result<(), PeerError> {
        if self.app_messages >= SESSION_APP_MESSAGES || self.app_bytes + bytes > SESSION_APP_BYTES {
            return Err(PeerError::LimitExceeded);
        }
        self.app_messages += 1;
        self.app_bytes += bytes;
        Ok(())
    }
}

pub(super) async fn run(
    stream: tailcat_rust::Stream,
    events: &mpsc::Sender<PeerEvent>,
    commands: &mut mpsc::Receiver<Command>,
    cancelled: Arc<AtomicBool>,
    partial: transfer::PartialCache,
    local: PeerKey,
) -> Result<(), EndReason> {
    let peer = stream.peer_key();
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
    let mut transfers = Transfers::new(local, peer, partial, cancelled);
    let active = async {
        let mut sent = Limits::default();
        let mut received = Limits::default();
        let mut heartbeat = interval(HEARTBEAT);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_frame = Instant::now();
        loop {
            transfers.start_next();
            tokio::select! {
                frame = frames.recv() => {
                    let frame = frame.ok_or(EndReason::Disconnected)??;
                    match frame.kind {
                        KEEPALIVE => received.keepalive()?,
                        CHAT => {
                            let text = String::from_utf8(frame.body).map_err(|_| PeerError::Protocol)?;
                            validate_chat(&text).map_err(|_| PeerError::Protocol)?;
                            received.chat(text.len())?;
                            emit(events, PeerEvent::ChatReceived { text })?;
                        }
                        APP => {
                            received.app(frame.body.len())?;
                            emit(events, PeerEvent::App(frame.body))?;
                        }
                        _ => transfers.receive(frame, &mut writer, events).await?,
                    }
                    last_frame = Instant::now();
                }
                command = commands.recv() => {
                    let command = command.ok_or(EndReason::Local)?;
                    let result = match command {
                        Command::Chat(text) => match sent.chat(text.len()) {
                            Ok(()) => write_frame(&mut writer, CHAT, text.as_bytes()).await,
                            Err(error) => Err(error.into()),
                        },
                        Command::App(bytes) => match sent.app(bytes.len()) {
                            Ok(()) => write_frame(&mut writer, APP, &bytes).await,
                            Err(error) => Err(error.into()),
                        },
                        command => transfers.command(command, &mut writer, events).await,
                    };
                    match result {
                        Err(EndReason::Failed(error)) => emit(events, PeerEvent::Error(error))?,
                        result => result?,
                    }
                }
                job = transfers.jobs.join_next(), if !transfers.jobs.is_empty() => {
                    let job = job.ok_or(PeerError::FileIo)?.map_err(|_| PeerError::FileIo)?;
                    transfers.file_ready(job, &mut writer, events).await?;
                }
                _ = ready(()), if transfers.can_send() => {
                    transfers.send_chunk(&mut writer, events).await?;
                }
                now = heartbeat.tick() => {
                    if now.saturating_duration_since(last_frame) >= SILENCE {
                        return Err(EndReason::Disconnected);
                    }
                    if transfers.expired(now) {
                        return Err(PeerError::TransferFailed.into());
                    }
                    write_frame(&mut writer, KEEPALIVE, &[]).await?;
                }
            }
        }
    };
    let result = {
        tokio::pin!(active);
        tokio::select! {
            result = &mut active => result,
            () = read => active.await,
        }
    };
    if matches!(result, Err(EndReason::Disconnected)) {
        transfers.remember_partial();
    }
    result
}
