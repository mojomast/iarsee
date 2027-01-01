//! v2 transfers: one wire offer in each direction, a bounded local FIFO, and
//! explicit consent to reuse an interrupted prefix from the same authenticated peer.
use super::{
    session::{Frame, MAX_NAME_BYTES, valid_name, write_frame},
    *,
};
use ring::digest::{SHA256, digest};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicU64,
};
use tokio::{io::AsyncWrite, task::JoinSet};

pub(super) const CHUNK: usize = 16 * 1024;
const PROGRESS_STEP: usize = 256 * 1024;
const MAX_OFFERS: u32 = 8;
const SESSION_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CONTROLS: u16 = 512;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(180);
const PARTIAL_LIFETIME: Duration = Duration::from_secs(600);
const OFFER_METADATA: usize = 4 + 8 + 32;

pub(super) const OFFER: u8 = 5;
pub(super) const ACCEPT: u8 = 6;
pub(super) const DECLINE: u8 = 7;
pub(super) const CHUNK_DATA: u8 = 8;
pub(super) const FILE_END: u8 = 9;
pub(super) const SAVED: u8 = 10;
const SAVE_FAILED: u8 = 11;
// Control frames are directional: identifiers are allocated by the sender.
const SENDER_PAUSE: u8 = 13;
const SENDER_RESUME: u8 = 14;
const RECEIVER_PAUSE: u8 = 15;
const RECEIVER_RESUME: u8 = 16;
const CANCEL_REQUEST: u8 = 17;
const STOP: u8 = 18;

static NEXT_OFFER: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_id() -> OfferId {
    OfferId(NEXT_OFFER.fetch_add(1, Ordering::Relaxed))
}

pub(super) fn valid_frame(kind: u8, length: usize) -> bool {
    match kind {
        OFFER => (OFFER_METADATA + 1..=OFFER_METADATA + MAX_NAME_BYTES).contains(&length),
        ACCEPT => length == 12,
        CHUNK_DATA => (5..=4 + CHUNK).contains(&length),
        DECLINE | FILE_END | SAVED | SAVE_FAILED | SENDER_PAUSE | SENDER_RESUME
        | RECEIVER_PAUSE | RECEIVER_RESUME | CANCEL_REQUEST | STOP => length == 4,
        _ => false,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FileIdentity {
    name: String,
    bytes: u64,
    hash: [u8; 32],
}

struct Offer {
    id: OfferId,
    wire: u32,
    file: FileIdentity,
    deadline: Instant,
}

impl Offer {
    fn new(id: OfferId, wire: u32, file: FileIdentity) -> Self {
        Self {
            id,
            wire,
            file,
            deadline: Instant::now() + TRANSFER_TIMEOUT,
        }
    }

    fn progress(
        &self,
        events: &mpsc::Sender<PeerEvent>,
        direction: FileDirection,
        phase: FilePhase,
        transferred: usize,
    ) -> Result<(), EndReason> {
        emit(events, self.progress_event(direction, phase, transferred))
    }

    fn progress_event(
        &self,
        direction: FileDirection,
        phase: FilePhase,
        transferred: usize,
    ) -> PeerEvent {
        PeerEvent::FileProgress {
            id: self.id,
            direction,
            phase,
            transferred: transferred as u64,
            total: Some(self.file.bytes),
        }
    }

    fn byte_progress(
        &self,
        events: &mpsc::Sender<PeerEvent>,
        direction: FileDirection,
        before: usize,
        after: usize,
    ) {
        if events.capacity() > 16 && before / PROGRESS_STEP != after / PROGRESS_STEP {
            let _ = events.try_send(self.progress_event(direction, FilePhase::Transferring, after));
        }
    }
}

struct Partial {
    contacts: (PeerKey, PeerKey),
    file: FileIdentity,
    data: Vec<u8>,
    expires: Instant,
    _expiry: ExpiryTask,
}

struct ExpiryTask(tokio::task::AbortHandle);

impl Drop for ExpiryTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One in-memory prefix per service, usable for ten minutes. It retains only
/// the public identities, file identity and bytes, never the original destination.
#[derive(Clone, Default)]
pub(super) struct PartialCache(Arc<Mutex<Option<Partial>>>);

impl PeerService {
    pub fn interrupted_bytes(&self) -> Option<usize> {
        self.partial.expire(Instant::now());
        self.partial
            .0
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.data.len())
    }

    pub fn discard_interrupted(&self, peer: Option<&str>) {
        let mut partial = self.partial.0.lock().unwrap();
        if peer.is_none_or(|key| {
            partial
                .as_ref()
                .is_some_and(|p| format_key(p.contacts.1) == key)
        }) {
            *partial = None;
        }
    }
}

impl PartialCache {
    fn with_match<T>(
        &self,
        contacts: (PeerKey, PeerKey),
        file: &FileIdentity,
        matched: impl FnOnce(&mut Option<Partial>) -> T,
    ) -> Option<T> {
        let mut partial = self.0.lock().unwrap();
        if partial
            .as_ref()
            .is_some_and(|entry| entry.expires <= Instant::now())
        {
            *partial = None;
        }
        if partial
            .as_ref()
            .is_some_and(|entry| entry.contacts == contacts && entry.file == *file)
        {
            return Some(matched(&mut partial));
        }
        None
    }

    fn expire(&self, now: Instant) {
        let mut partial = self.0.lock().unwrap();
        if partial.as_ref().is_some_and(|entry| entry.expires <= now) {
            *partial = None;
        }
    }
}

#[derive(Default)]
struct Budget {
    offers: u32,
    bytes: u64,
    controls: u16,
}

impl Budget {
    fn offer(&mut self, bytes: u64) -> Result<u32, PeerError> {
        if bytes > MAX_FILE_BYTES
            || self.offers >= MAX_OFFERS
            || self.bytes + bytes > SESSION_FILE_BYTES
        {
            return Err(PeerError::FileLimit);
        }
        self.offers += 1;
        self.bytes += bytes;
        Ok(self.offers)
    }

    fn control(&mut self, limit: u16) -> Result<(), PeerError> {
        if self.controls >= limit {
            return Err(PeerError::LimitExceeded);
        }
        self.controls += 1;
        Ok(())
    }
}

#[derive(Default)]
struct Pause {
    local: bool,
    remote: bool,
}

impl Pause {
    fn phase(&self) -> FilePhase {
        if self.local || self.remote {
            FilePhase::Paused
        } else {
            FilePhase::Transferring
        }
    }
}

struct Download {
    offer: Offer,
    destination: PathBuf,
    data: Vec<u8>,
    pause: Pause,
}

enum Incoming {
    Pending(Offer),
    Receiving(Download),
    Discarding { offer: Offer, offset: Option<usize> },
    Saving(Offer),
}

impl Incoming {
    fn offer(&self) -> &Offer {
        match self {
            Self::Receiving(download) => &download.offer,
            Self::Pending(offer) | Self::Discarding { offer, .. } | Self::Saving(offer) => offer,
        }
    }
}

struct Queued {
    id: OfferId,
    path: PathBuf,
    slot: OwnedSemaphorePermit,
}

enum Outgoing {
    Loading {
        id: OfferId,
        slot: OwnedSemaphorePermit,
        deadline: Instant,
        cancelled: bool,
    },
    Offered(Upload),
}

struct Upload {
    offer: Offer,
    _slot: OwnedSemaphorePermit,
    phase: UploadPhase,
}

enum UploadPhase {
    Pending(Vec<u8>),
    Sending {
        data: Vec<u8>,
        offset: usize,
        pause: Pause,
    },
    Receipt,
}

pub(super) struct Loaded {
    file: FileIdentity,
    data: Vec<u8>,
}

pub(super) enum FileJob {
    Loaded(Result<Loaded, PeerError>),
    Saved(Result<(), PeerError>),
}

pub(super) struct Transfers {
    contacts: (PeerKey, PeerKey),
    partial: PartialCache,
    events_cancelled: Arc<AtomicBool>,
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
    queued: VecDeque<Queued>,
    sent: Budget,
    received: Budget,
    stopped: [bool; MAX_OFFERS as usize],
    declined: [bool; MAX_OFFERS as usize],
    pub(super) jobs: JoinSet<FileJob>,
}

impl Drop for Transfers {
    fn drop(&mut self) {
        self.events_cancelled.store(true, Ordering::Release);
    }
}

impl Transfers {
    pub(super) fn new(
        local: PeerKey,
        peer: PeerKey,
        partial: PartialCache,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        partial.expire(Instant::now());
        Self {
            contacts: (local, peer),
            partial,
            events_cancelled: cancelled,
            incoming: None,
            outgoing: None,
            queued: VecDeque::new(),
            sent: Budget::default(),
            received: Budget::default(),
            stopped: [false; MAX_OFFERS as usize],
            declined: [false; MAX_OFFERS as usize],
            jobs: JoinSet::new(),
        }
    }

    pub(super) fn start_next(&mut self) {
        if self.outgoing.is_none()
            && let Some(Queued { id, path, slot }) = self.queued.pop_front()
        {
            self.outgoing = Some(Outgoing::Loading {
                id,
                slot,
                deadline: Instant::now() + TRANSFER_TIMEOUT,
                cancelled: false,
            });
            self.jobs
                .spawn_blocking(move || FileJob::Loaded(load_file(&path)));
        }
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        self.partial.expire(now);
        self.incoming
            .as_ref()
            .is_some_and(|incoming| incoming.offer().deadline <= now)
            || self
                .outgoing
                .as_ref()
                .is_some_and(|outgoing| match outgoing {
                    Outgoing::Loading { deadline, .. } => *deadline <= now,
                    Outgoing::Offered(upload) => upload.offer.deadline <= now,
                })
    }

    pub(super) fn remember_partial(&mut self) {
        if let Some(Incoming::Receiving(download)) = self.incoming.take()
            && !download.data.is_empty()
        {
            let expires = Instant::now() + PARTIAL_LIFETIME;
            // A weak reference does not keep the service or file bytes alive.
            let cache = Arc::downgrade(&self.partial.0);
            let expiry = tokio::spawn(async move {
                tokio::time::sleep_until(expires).await;
                if let Some(cache) = cache.upgrade() {
                    PartialCache(cache).expire(Instant::now());
                }
            });
            *self.partial.0.lock().unwrap() = Some(Partial {
                contacts: self.contacts,
                file: download.offer.file,
                data: download.data,
                expires,
                _expiry: ExpiryTask(expiry.abort_handle()),
            });
        }
    }

    pub(super) async fn command(
        &mut self,
        command: Command,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        match command {
            Command::Offer(id, path, slot) => {
                self.queued.push_back(Queued { id, path, slot });
                queued_progress(events, id, FilePhase::Queued)
            }
            Command::Accept(id, destination, resume) => {
                let offer = self.pending(id)?;
                let data = self
                    .partial
                    .with_match(self.contacts, &offer.file, |entry| {
                        entry.take().unwrap().data
                    });
                let data = if resume {
                    data.ok_or(PeerError::CannotResume)?
                } else {
                    Vec::new()
                };
                let Some(Incoming::Pending(offer)) = self.incoming.take() else {
                    unreachable!()
                };
                let mut body = [0; 12];
                body[..4].copy_from_slice(&offer.wire.to_be_bytes());
                body[4..].copy_from_slice(&(data.len() as u64).to_be_bytes());
                self.incoming = Some(Incoming::Receiving(Download {
                    offer,
                    destination,
                    data,
                    pause: Pause::default(),
                }));
                write_frame(writer, ACCEPT, &body).await?;
                let Some(Incoming::Receiving(download)) = &self.incoming else {
                    unreachable!()
                };
                download.offer.progress(
                    events,
                    FileDirection::Incoming,
                    FilePhase::Transferring,
                    download.data.len(),
                )
            }
            Command::Decline(id) => {
                let wire = self.pending(id)?.wire;
                self.incoming = None;
                self.declined[(wire - 1) as usize] = true;
                write_id(writer, DECLINE, wire).await
            }
            Command::Pause(id, paused) => self.pause(id, paused, writer, events).await,
            Command::Cancel(id) => self.cancel(id, writer, events).await,
            Command::Chat(_) | Command::App(_) => unreachable!(),
        }
    }

    fn pending(&self, id: OfferId) -> Result<&Offer, PeerError> {
        match &self.incoming {
            Some(Incoming::Pending(offer)) if offer.id == id => Ok(offer),
            _ => Err(PeerError::UnknownOffer),
        }
    }

    async fn pause(
        &mut self,
        id: OfferId,
        paused: bool,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let (offer, offset, pause, direction, kind) = match (&mut self.incoming, &mut self.outgoing)
        {
            (Some(Incoming::Receiving(download)), _) if download.offer.id == id => {
                let kind = if paused {
                    RECEIVER_PAUSE
                } else {
                    RECEIVER_RESUME
                };
                (
                    &download.offer,
                    download.data.len(),
                    &mut download.pause,
                    FileDirection::Incoming,
                    kind,
                )
            }
            (_, Some(Outgoing::Offered(upload))) if upload.offer.id == id => {
                let UploadPhase::Sending { offset, pause, .. } = &mut upload.phase else {
                    return Err(PeerError::InvalidTransferState.into());
                };
                let kind = if paused { SENDER_PAUSE } else { SENDER_RESUME };
                (&upload.offer, *offset, pause, FileDirection::Outgoing, kind)
            }
            _ => return Err(PeerError::InvalidTransferState.into()),
        };
        if pause.local != paused {
            // Leave room in the peer's control budget for bounded offer decisions,
            // cancellations, and receipts in both directions.
            self.sent.control(MAX_CONTROLS - 6 * MAX_OFFERS as u16)?;
            pause.local = paused;
            write_id(writer, kind, offer.wire).await?;
            offer.progress(events, direction, pause.phase(), offset)?;
        }
        Ok(())
    }

    async fn cancel(
        &mut self,
        id: OfferId,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        if let Some(index) = self.queued.iter().position(|queued| queued.id == id) {
            self.queued.remove(index);
            return queued_progress(events, id, FilePhase::Cancelled);
        }
        match &mut self.outgoing {
            Some(Outgoing::Loading {
                id: loading,
                cancelled,
                ..
            }) if *loading == id && !*cancelled => {
                *cancelled = true;
                return queued_progress(events, id, FilePhase::Cancelled);
            }
            Some(Outgoing::Offered(upload)) if upload.offer.id == id => {
                if matches!(upload.phase, UploadPhase::Receipt) {
                    return Err(PeerError::InvalidTransferState.into());
                }
                return self.stop_upload(writer, events).await;
            }
            _ => {}
        }
        let offset = match &self.incoming {
            Some(Incoming::Pending(offer)) if offer.id == id => None,
            Some(Incoming::Receiving(download)) if download.offer.id == id => {
                Some(download.data.len())
            }
            _ => return Err(PeerError::InvalidTransferState.into()),
        };
        let offer = match self.incoming.take().unwrap() {
            Incoming::Pending(offer) => offer,
            Incoming::Receiving(download) => download.offer,
            _ => unreachable!(),
        };
        let _ = self
            .partial
            .with_match(self.contacts, &offer.file, Option::take);
        let wire = offer.wire;
        let event = offer.progress_event(
            FileDirection::Incoming,
            FilePhase::Cancelled,
            offset.unwrap_or(0),
        );
        self.incoming = Some(Incoming::Discarding { offer, offset });
        write_id(writer, CANCEL_REQUEST, wire).await?;
        emit(events, event)
    }

    async fn stop_upload(
        &mut self,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let Some(Outgoing::Offered(upload)) = self.outgoing.take() else {
            unreachable!()
        };
        let wire = upload.offer.wire;
        self.stopped[(wire - 1) as usize] = true;
        let offset = match &upload.phase {
            UploadPhase::Sending { offset, .. } => *offset,
            UploadPhase::Receipt => upload.offer.file.bytes as usize,
            UploadPhase::Pending(_) => 0,
        };
        let event =
            upload
                .offer
                .progress_event(FileDirection::Outgoing, FilePhase::Cancelled, offset);
        drop(upload);
        write_id(writer, STOP, wire).await?;
        emit(events, event)
    }

    pub(super) async fn receive(
        &mut self,
        frame: Frame,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let wire = u32::from_be_bytes(frame.body[..4].try_into().unwrap());
        if !(1..=MAX_OFFERS).contains(&wire) {
            return Err(PeerError::Protocol.into());
        }
        match frame.kind {
            OFFER => self.receive_offer(wire, &frame.body, events),
            CHUNK_DATA => self.receive_chunk(wire, &frame.body[4..], events),
            FILE_END => self.receive_end(wire, events),
            SENDER_PAUSE | SENDER_RESUME | STOP => {
                self.received.control(MAX_CONTROLS)?;
                self.receive_sender_control(wire, frame.kind, events)
            }
            ACCEPT | DECLINE | RECEIVER_PAUSE | RECEIVER_RESUME | CANCEL_REQUEST | SAVED
            | SAVE_FAILED => {
                self.received.control(MAX_CONTROLS)?;
                if self.stopped[(wire - 1) as usize] && !matches!(frame.kind, SAVED | SAVE_FAILED) {
                    // The receiver's decision/control may have crossed our STOP.
                    return Ok(());
                }
                self.receive_response(wire, frame, writer, events).await
            }
            _ => Err(PeerError::Protocol.into()),
        }
    }

    fn receive_offer(
        &mut self,
        wire: u32,
        body: &[u8],
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let bytes = u64::from_be_bytes(body[4..12].try_into().unwrap());
        let name = std::str::from_utf8(&body[OFFER_METADATA..]).map_err(|_| PeerError::Protocol)?;
        if self.incoming.is_some() || !valid_name(name) || self.received.offer(bytes)? != wire {
            return Err(PeerError::Protocol.into());
        }
        let file = FileIdentity {
            name: name.into(),
            bytes,
            hash: body[12..OFFER_METADATA].try_into().unwrap(),
        };
        let resume_bytes = self
            .partial
            .with_match(self.contacts, &file, |entry| {
                entry.as_ref().unwrap().data.len() as u64
            })
            .unwrap_or(0);
        let offer = Offer::new(next_id(), wire, file);
        emit(
            events,
            PeerEvent::FileOffered {
                id: offer.id,
                name: name.into(),
                bytes,
                resume_bytes,
            },
        )?;
        self.incoming = Some(Incoming::Pending(offer));
        Ok(())
    }

    fn receive_chunk(
        &mut self,
        wire: u32,
        chunk: &[u8],
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        match &mut self.incoming {
            Some(Incoming::Receiving(download)) if download.offer.wire == wire => {
                let before = download.data.len();
                check_chunk(&download.offer, before, chunk.len())?;
                download.data.extend_from_slice(chunk);
                if download.pause.phase() == FilePhase::Transferring {
                    download.offer.byte_progress(
                        events,
                        FileDirection::Incoming,
                        before,
                        download.data.len(),
                    );
                }
            }
            Some(Incoming::Discarding {
                offer,
                offset: Some(offset),
            }) if offer.wire == wire => {
                check_chunk(offer, *offset, chunk.len())?;
                *offset += chunk.len();
            }
            _ => return Err(PeerError::Protocol.into()),
        }
        Ok(())
    }

    fn receive_end(
        &mut self,
        wire: u32,
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        if let Some(Incoming::Discarding { offer, offset }) = &mut self.incoming {
            if offer.wire != wire || *offset != Some(offer.file.bytes as usize) {
                return Err(PeerError::Protocol.into());
            }
            *offset = None;
            return Ok(());
        }
        let Some(Incoming::Receiving(download)) = self.incoming.take() else {
            return Err(PeerError::Protocol.into());
        };
        let Download {
            offer,
            destination,
            data,
            ..
        } = download;
        if offer.wire != wire || data.len() as u64 != offer.file.bytes {
            return Err(PeerError::Protocol.into());
        }
        offer.progress(
            events,
            FileDirection::Incoming,
            FilePhase::Finishing,
            data.len(),
        )?;
        let hash = offer.file.hash;
        self.incoming = Some(Incoming::Saving(offer));
        let cancelled = self.events_cancelled.clone();
        self.jobs.spawn_blocking(move || {
            FileJob::Saved(save_file(&destination, &data, &hash, &cancelled))
        });
        Ok(())
    }

    fn receive_sender_control(
        &mut self,
        wire: u32,
        kind: u8,
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        if kind == STOP && self.declined[(wire - 1) as usize] {
            self.declined[(wire - 1) as usize] = false;
            return Ok(());
        }
        let incoming = self
            .incoming
            .as_mut()
            .filter(|incoming| incoming.offer().wire == wire)
            .ok_or(PeerError::Protocol)?;
        if kind == STOP {
            let offset = match incoming {
                Incoming::Pending(_) => Some(0),
                Incoming::Receiving(download) => Some(download.data.len()),
                Incoming::Discarding { .. } => None,
                Incoming::Saving(_) => return Err(PeerError::Protocol.into()),
            };
            let incoming = self.incoming.take().unwrap();
            if let Some(offset) = offset {
                incoming.offer().progress(
                    events,
                    FileDirection::Incoming,
                    FilePhase::Cancelled,
                    offset,
                )?;
            }
        } else {
            match incoming {
                Incoming::Receiving(download) => {
                    update_remote_pause(&mut download.pause, kind == SENDER_PAUSE, |phase| {
                        download.offer.progress(
                            events,
                            FileDirection::Incoming,
                            phase,
                            download.data.len(),
                        )
                    })?;
                }
                Incoming::Discarding { .. } => (),
                _ => return Err(PeerError::Protocol.into()),
            }
        }
        Ok(())
    }

    async fn receive_response(
        &mut self,
        wire: u32,
        frame: Frame,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let Some(Outgoing::Offered(upload)) = &mut self.outgoing else {
            return Err(PeerError::Protocol.into());
        };
        if upload.offer.wire != wire {
            return Err(PeerError::Protocol.into());
        }
        match (&mut upload.phase, frame.kind) {
            (UploadPhase::Pending(data), ACCEPT) => {
                let offset = u64::from_be_bytes(frame.body[4..].try_into().unwrap());
                let bytes = upload.offer.file.bytes;
                if offset > bytes || (offset != bytes && offset % CHUNK as u64 != 0) {
                    return Err(PeerError::Protocol.into());
                }
                let offset = offset as usize;
                upload.phase = UploadPhase::Sending {
                    data: std::mem::take(data),
                    offset,
                    pause: Pause::default(),
                };
                upload.offer.progress(
                    events,
                    FileDirection::Outgoing,
                    FilePhase::Transferring,
                    offset,
                )
            }
            (UploadPhase::Pending(_), DECLINE) => {
                self.finish_upload(events, Err(PeerError::TransferDeclined))
            }
            (UploadPhase::Sending { offset, pause, .. }, RECEIVER_PAUSE | RECEIVER_RESUME) => {
                update_remote_pause(pause, frame.kind == RECEIVER_PAUSE, |phase| {
                    upload
                        .offer
                        .progress(events, FileDirection::Outgoing, phase, *offset)
                })
            }
            (UploadPhase::Receipt, RECEIVER_PAUSE | RECEIVER_RESUME) => Ok(()),
            (_, CANCEL_REQUEST) => self.stop_upload(writer, events).await,
            (UploadPhase::Receipt, SAVED) => self.finish_upload(events, Ok(())),
            (UploadPhase::Receipt, SAVE_FAILED) => {
                self.finish_upload(events, Err(PeerError::TransferFailed))
            }
            _ => Err(PeerError::Protocol.into()),
        }
    }

    fn finish_upload(
        &mut self,
        events: &mpsc::Sender<PeerEvent>,
        result: Result<(), PeerError>,
    ) -> Result<(), EndReason> {
        let Some(Outgoing::Offered(upload)) = self.outgoing.take() else {
            unreachable!()
        };
        let Upload {
            offer,
            phase,
            _slot,
        } = upload;
        drop(_slot);
        let offset = if matches!(phase, UploadPhase::Receipt) {
            offer.file.bytes as usize
        } else {
            0
        };
        file_result(&offer, FileDirection::Outgoing, offset, events, result)
    }

    pub(super) fn can_send(&self) -> bool {
        matches!(&self.outgoing, Some(Outgoing::Offered(Upload {
            phase: UploadPhase::Sending { pause, .. }, ..
        })) if pause.phase() == FilePhase::Transferring)
    }

    pub(super) async fn send_chunk(
        &mut self,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        let Some(Outgoing::Offered(upload)) = &mut self.outgoing else {
            unreachable!()
        };
        let UploadPhase::Sending { data, offset, .. } = &mut upload.phase else {
            unreachable!()
        };
        if *offset == data.len() {
            write_id(writer, FILE_END, upload.offer.wire).await?;
            upload.phase = UploadPhase::Receipt;
            return upload.offer.progress(
                events,
                FileDirection::Outgoing,
                FilePhase::Finishing,
                upload.offer.file.bytes as usize,
            );
        }
        let end = (*offset + CHUNK).min(data.len());
        let mut body = Vec::with_capacity(4 + end - *offset);
        body.extend_from_slice(&upload.offer.wire.to_be_bytes());
        body.extend_from_slice(&data[*offset..end]);
        write_frame(writer, CHUNK_DATA, &body).await?;
        upload
            .offer
            .byte_progress(events, FileDirection::Outgoing, *offset, end);
        *offset = end;
        Ok(())
    }

    pub(super) async fn file_ready(
        &mut self,
        job: FileJob,
        writer: &mut (impl AsyncWrite + Unpin),
        events: &mpsc::Sender<PeerEvent>,
    ) -> Result<(), EndReason> {
        match job {
            FileJob::Loaded(result) => {
                let Some(Outgoing::Loading {
                    id,
                    slot,
                    cancelled,
                    ..
                }) = self.outgoing.take()
                else {
                    unreachable!()
                };
                if cancelled {
                    return Ok(());
                }
                let result = result.and_then(|loaded| {
                    let wire = self.sent.offer(loaded.file.bytes)?;
                    Ok((wire, loaded))
                });
                let (wire, Loaded { file, data }) = match result {
                    Ok(loaded) => loaded,
                    Err(error) => {
                        drop(slot);
                        queued_progress(events, id, FilePhase::Failed(error))?;
                        return emit(events, PeerEvent::Error(error));
                    }
                };
                let offer = Offer::new(id, wire, file);
                let mut body = Vec::with_capacity(OFFER_METADATA + offer.file.name.len());
                body.extend_from_slice(&wire.to_be_bytes());
                body.extend_from_slice(&offer.file.bytes.to_be_bytes());
                body.extend_from_slice(&offer.file.hash);
                body.extend_from_slice(offer.file.name.as_bytes());
                write_frame(writer, OFFER, &body).await?;
                offer.progress(
                    events,
                    FileDirection::Outgoing,
                    FilePhase::AwaitingConsent,
                    0,
                )?;
                self.outgoing = Some(Outgoing::Offered(Upload {
                    offer,
                    _slot: slot,
                    phase: UploadPhase::Pending(data),
                }));
            }
            FileJob::Saved(result) => {
                let Some(Incoming::Saving(offer)) = self.incoming.take() else {
                    unreachable!()
                };
                let kind = if result.is_ok() { SAVED } else { SAVE_FAILED };
                write_id(writer, kind, offer.wire).await?;
                file_result(
                    &offer,
                    FileDirection::Incoming,
                    offer.file.bytes as usize,
                    events,
                    result,
                )?;
            }
        }
        Ok(())
    }
}

fn check_chunk(offer: &Offer, offset: usize, length: usize) -> Result<(), PeerError> {
    let remaining = offer.file.bytes as usize - offset;
    if length != remaining.min(CHUNK) {
        return Err(PeerError::Protocol);
    }
    Ok(())
}

fn update_remote_pause(
    pause: &mut Pause,
    paused: bool,
    progress: impl FnOnce(FilePhase) -> Result<(), EndReason>,
) -> Result<(), EndReason> {
    let before = pause.phase();
    pause.remote = paused;
    let phase = pause.phase();
    if before != phase {
        progress(phase)?;
    }
    Ok(())
}

async fn write_id(
    writer: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    wire: u32,
) -> Result<(), EndReason> {
    write_frame(writer, kind, &wire.to_be_bytes()).await
}

fn queued_progress(
    events: &mpsc::Sender<PeerEvent>,
    id: OfferId,
    phase: FilePhase,
) -> Result<(), EndReason> {
    emit(
        events,
        PeerEvent::FileProgress {
            id,
            direction: FileDirection::Outgoing,
            phase,
            transferred: 0,
            total: None,
        },
    )
}

fn file_result(
    offer: &Offer,
    direction: FileDirection,
    transferred: usize,
    events: &mpsc::Sender<PeerEvent>,
    result: Result<(), PeerError>,
) -> Result<(), EndReason> {
    match result {
        Ok(()) => emit(events, PeerEvent::FileFinished { id: offer.id }),
        Err(error) => {
            offer.progress(events, direction, FilePhase::Failed(error), transferred)?;
            emit(events, PeerEvent::Error(error))
        }
    }
}

fn hash(data: &[u8]) -> [u8; 32] {
    digest(&SHA256, data).as_ref().try_into().unwrap()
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
    let file = FileIdentity {
        name,
        bytes: data.len() as u64,
        hash: hash(&data),
    };
    Ok(Loaded { file, data })
}

struct StagingFile(PathBuf);

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn save_file(
    destination: &Path,
    data: &[u8],
    expected: &[u8; 32],
    cancelled: &AtomicBool,
) -> Result<(), PeerError> {
    if cancelled.load(Ordering::Acquire) || hash(data) != *expected {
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
    // Publish atomically without replacing an existing file, directory, or symlink.
    fs::hard_link(&staging.0, destination).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => PeerError::DestinationExists,
        _ => PeerError::FileIo,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn both_peers_must_release_pause_and_cancellation_keeps_transfer_state_consistent() {
        let local = Identity::generate().public_key();
        let peer = Identity::generate().public_key();
        let (events, mut rx) = mpsc::channel(32);
        let mut state = Transfers::new(local, peer, PartialCache::default(), Arc::default());
        let mut sink = tokio::io::sink();
        let id = next_id();
        let file = FileIdentity {
            name: "file.bin".into(),
            bytes: 2,
            hash: hash(b"ok"),
        };
        let slot = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
        state.sent.offer(file.bytes).unwrap();
        state.outgoing = Some(Outgoing::Offered(Upload {
            offer: Offer::new(id, 1, file),
            _slot: slot,
            phase: UploadPhase::Pending(b"ok".to_vec()),
        }));
        state
            .receive(
                Frame {
                    kind: ACCEPT,
                    body: [1u32.to_be_bytes().as_slice(), &0u64.to_be_bytes()].concat(),
                },
                &mut sink,
                &events,
            )
            .await
            .unwrap();
        assert!(state.can_send());

        state
            .command(Command::Pause(id, true), &mut sink, &events)
            .await
            .unwrap();
        assert!(!state.can_send());
        let control = |kind| Frame {
            kind,
            body: 1u32.to_be_bytes().to_vec(),
        };
        state
            .receive(control(RECEIVER_PAUSE), &mut sink, &events)
            .await
            .unwrap();
        state
            .command(Command::Pause(id, false), &mut sink, &events)
            .await
            .unwrap();
        assert!(!state.can_send());
        state
            .receive(control(RECEIVER_RESUME), &mut sink, &events)
            .await
            .unwrap();
        assert!(state.can_send());

        state
            .command(Command::Cancel(id), &mut sink, &events)
            .await
            .unwrap();
        state
            .receive(control(CANCEL_REQUEST), &mut sink, &events)
            .await
            .unwrap();
        assert!(state.outgoing.is_none());
        let mut phases = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let PeerEvent::FileProgress {
                id: observed,
                phase,
                ..
            } = event
            {
                assert_eq!(observed, id);
                phases.push(phase);
            }
        }
        assert_eq!(
            phases,
            [
                FilePhase::Transferring,
                FilePhase::Paused,
                FilePhase::Paused,
                FilePhase::Transferring,
                FilePhase::Cancelled,
            ]
        );
    }

    #[test]
    fn a_mismatched_final_digest_never_creates_a_destination() {
        let dir = super::super::tests::TestDirectory::new();
        let destination = dir.0.join("never-published.bin");
        assert_eq!(
            save_file(
                &destination,
                b"prefix + forged suffix",
                &hash(b"prefix + intended suffix"),
                &AtomicBool::new(false)
            ),
            Err(PeerError::TransferFailed)
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
