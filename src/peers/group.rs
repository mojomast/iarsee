//! A fixed-roster room with separate encrypted Tailcat links to its host.
use super::*;
use session::{Frame, HEARTBEAT, KEEPALIVE, Limits, SILENCE, read_bounded_frame, write_frame};
use tailcat_rust::Stream;
use tokio::{
    io::{AsyncRead, WriteHalf},
    task::JoinSet,
    time::{MissedTickBehavior, interval},
};

const GROUP_PORT: u16 = 4434;
const REVIEW: u8 = 12;
const ACCEPT_ROSTER: u8 = 13;
const READY: u8 = 14;
const POST: u8 = 15;
const LINE: u8 = 16;

struct Roster(Vec<PeerKey>);

impl Roster {
    fn new(keys: Vec<PeerKey>) -> Result<Self, PeerError> {
        if !(3..=4).contains(&keys.len())
            || keys
                .iter()
                .enumerate()
                .any(|(i, key)| keys[..i].contains(key))
        {
            return Err(PeerError::InvalidRoster);
        }
        Ok(Self(keys))
    }

    fn text(&self) -> Vec<String> {
        self.0.iter().copied().map(format_key).collect()
    }

    fn wire(&self) -> Vec<u8> {
        self.0.iter().flat_map(|key| key.to_bytes()).collect()
    }
}

pub struct GroupInvitation {
    link: Box<JoinInvitation>,
    roster: Roster,
}

impl GroupInvitation {
    fn parse(text: &str, relay: &Relay) -> Result<Self, PeerError> {
        if text.len() > 4096 {
            return Err(PeerError::InvalidInvitation);
        }
        let (link, guests) = text
            .trim()
            .split_once(".group.")
            .ok_or(PeerError::InvalidInvitation)?;
        let link = JoinInvitation::parse(link, relay)?;
        let mut keys = vec![link.address.peer_key()];
        for guest in guests.split('.') {
            keys.push(parse_key(guest).map_err(|_| PeerError::InvalidInvitation)?);
        }
        let roster = Roster::new(keys)?;
        if !roster.0[1..].contains(&link.recipient) {
            return Err(PeerError::WrongRecipient);
        }
        Ok(Self {
            link: Box::new(link),
            roster,
        })
    }

    /// The first key is the host. All other keys are required recipients.
    pub fn participants(&self) -> Vec<String> {
        self.roster.text()
    }
}

pub enum GroupEvent {
    Invitations(Vec<(String, Invitation)>),
    Ready(Vec<String>),
    Message { sender: String, text: String },
    Ended(EndReason),
}

pub struct GroupEvents(mpsc::Receiver<GroupEvent>);

impl GroupEvents {
    pub fn try_recv(&mut self) -> Option<GroupEvent> {
        self.0.try_recv().ok()
    }

    #[cfg(test)]
    pub(super) async fn recv(&mut self) -> Option<GroupEvent> {
        self.0.recv().await
    }
}

struct RoomTask {
    commands: mpsc::Sender<String>,
    stop: Option<oneshot::Sender<()>>,
    ready: Arc<AtomicBool>,
}

pub struct GroupService {
    runtime: Handle,
    identity: Identity,
    relay: Relay,
    events: mpsc::Sender<GroupEvent>,
    network_in_use: Arc<AtomicBool>,
    running: Arc<Mutex<Option<RoomTask>>>,
}

impl GroupService {
    pub(super) fn new(
        runtime: Handle,
        identity: Identity,
        relay: Relay,
        network_in_use: Arc<AtomicBool>,
    ) -> (Self, GroupEvents) {
        let (events, rx) = mpsc::channel(64);
        (
            Self {
                runtime,
                identity,
                relay,
                events,
                network_in_use,
                running: Arc::default(),
            },
            GroupEvents(rx),
        )
    }

    pub fn inspect(&self, text: &str) -> Result<GroupInvitation, PeerError> {
        let invite = GroupInvitation::parse(text, &self.relay)?;
        if invite.link.recipient != self.identity.public_key() {
            return Err(PeerError::WrongRecipient);
        }
        Ok(invite)
    }

    pub fn host(&self, guests: &[String]) -> Result<(), PeerError> {
        let mut keys = vec![self.identity.public_key()];
        for guest in guests {
            keys.push(parse_key(guest)?);
        }
        self.start(Room::Host(Roster::new(keys)?))
    }

    pub fn join(&self, invite: GroupInvitation) -> Result<(), PeerError> {
        if invite.link.recipient != self.identity.public_key() {
            return Err(PeerError::WrongRecipient);
        }
        invite.link.remaining()?;
        self.start(Room::Guest(invite))
    }

    pub fn send(&self, text: String) -> Result<(), PeerError> {
        session::validate_chat(&text)?;
        let running = self.running.lock().unwrap();
        let task = running.as_ref().ok_or(PeerError::NotConnected)?;
        if task.stop.is_none() || !task.ready.load(Ordering::Acquire) {
            return Err(PeerError::NotConnected);
        }
        task.commands.try_send(text).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => PeerError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => PeerError::NotConnected,
        })
    }

    pub fn end(&self) {
        if let Some(task) = self.running.lock().unwrap().as_mut()
            && let Some(stop) = task.stop.take()
        {
            let _ = stop.send(());
        }
    }

    fn start(&self, room: Room) -> Result<(), PeerError> {
        let mut running = self.running.lock().unwrap();
        if running.is_some() {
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
        let (stop, stop_rx) = oneshot::channel();
        let ready = Arc::new(AtomicBool::new(false));
        *running = Some(RoomTask {
            commands,
            stop: Some(stop),
            ready: ready.clone(),
        });
        let mut work = Work {
            identity: self.identity.clone(),
            relay: self.relay.clone(),
            events: self.events.clone(),
            commands: rx,
            stop: stop_rx,
            ready,
        };
        let running = self.running.clone();
        self.runtime.spawn(async move {
            let result = match room {
                Room::Host(roster) => work.host(roster).await,
                Room::Guest(invite) => work.guest(invite).await,
            };
            work.ready.store(false, Ordering::Release);
            let mut running = running.lock().unwrap();
            drop(lease);
            let _ = work.events.try_send(GroupEvent::Ended(result.unwrap_err()));
            *running = None;
        });
        Ok(())
    }
}

impl Drop for GroupService {
    fn drop(&mut self) {
        self.end();
    }
}

enum Room {
    Host(Roster),
    Guest(GroupInvitation),
}

struct Work {
    identity: Identity,
    relay: Relay,
    events: mpsc::Sender<GroupEvent>,
    commands: mpsc::Receiver<String>,
    stop: oneshot::Receiver<()>,
    ready: Arc<AtomicBool>,
}

fn emit_group(events: &mpsc::Sender<GroupEvent>, event: GroupEvent) -> Result<(), EndReason> {
    if events.capacity() <= 1 {
        return Err(PeerError::QueueFull.into());
    }
    events.try_send(event).map_err(|_| EndReason::Local)
}

impl Work {
    async fn host(&mut self, roster: Roster) -> Result<(), EndReason> {
        let guests = &roster.0[1..];
        let config = server_config(self.identity.clone(), guests.iter().copied(), &self.relay);
        let server = tokio::select! {
            biased;
            _ = &mut self.stop => return Err(EndReason::Local),
            _ = self.events.closed() => return Err(EndReason::Local),
            result = timeout(SETUP_TIMEOUT, Server::start(config)) => map_setup(result)?,
        };
        let address = server.address();
        let result = async {
            if !self.relay.permits(&address) {
                return Err(PeerError::ConnectionFailed.into());
            }
            let mut listener = map_setup(timeout(SETUP_TIMEOUT, server.listen(GROUP_PORT)).await)?;
            let deadline = Instant::now() + INVITE_LIFETIME;
            let expires = unix_seconds()? + INVITE_LIFETIME.as_secs();
            let suffix = roster.text()[1..].join(".");
            let tokens: Vec<_> = guests
                .iter()
                .map(|_| random_bytes())
                .collect::<Result<_, _>>()?;
            let invitations = guests
                .iter()
                .zip(&tokens)
                .map(|(&key, token)| {
                    let key = format_key(key);
                    let token = URL_SAFE_NO_PAD.encode(token);
                    let address = address.encode();
                    let secret =
                        format!("{INVITE_PREFIX}.{expires}.{key}.{token}.{address}.group.{suffix}");
                    (key, Invitation { secret })
                })
                .collect();
            emit_group(&self.events, GroupEvent::Invitations(invitations))?;

            timeout_at(deadline, async {
                let mut streams: Vec<Option<Stream>> = (0..guests.len()).map(|_| None).collect();
                let review = roster.wire();
                for _ in guests {
                    let mut stream = listener
                        .accept()
                        .await
                        .map_err(|_| PeerError::ConnectionFailed)?;
                    let index = guests
                        .iter()
                        .position(|&key| key == stream.peer_key())
                        .ok_or(PeerError::WrongPeer)?;
                    if streams[index].is_some() {
                        return Err(PeerError::Protocol.into());
                    }
                    timeout(SETUP_TIMEOUT, async {
                        session::host_hello(&mut stream, tokens[index]).await?;
                        write_frame(&mut stream, REVIEW, &review).await?;
                        expect(&mut stream, ACCEPT_ROSTER, &[]).await
                    })
                    .await
                    .map_err(|_| PeerError::ConnectionFailed)??;
                    streams[index] = Some(stream);
                }
                drop(listener);
                let mut streams: Vec<Stream> = streams.into_iter().map(Option::unwrap).collect();
                for stream in &mut streams {
                    write_frame(stream, READY, &[]).await?;
                }
                Ok(streams)
            })
            .await
            .unwrap_or(Err(EndReason::InvitationExpired))
        };
        // Include listener setup in the outer bound; the invitation itself
        // has a separate deadline starting only when it is available.
        let streams = tokio::select! {
            biased;
            _ = &mut self.stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = timeout(SETUP_TIMEOUT + INVITE_LIFETIME, result) => {
                result.unwrap_or(Err(EndReason::InvitationExpired))
            }
        };
        let result = match streams {
            Ok(streams) => self.chat(roster, streams, true).await,
            Err(reason) => Err(reason),
        };
        let _ = timeout(SETUP_TIMEOUT, server.close()).await;
        result
    }

    async fn guest(&mut self, invite: GroupInvitation) -> Result<(), EndReason> {
        let deadline = Instant::now() + invite.link.remaining()?;
        let expected = invite.roster.0[0];
        let config = client_config(self.identity.clone(), invite.link.address, &self.relay);
        let client = tokio::select! {
            biased;
            _ = &mut self.stop => return Err(EndReason::Local),
            _ = self.events.closed() => return Err(EndReason::Local),
            result = timeout_at(deadline.min(Instant::now() + SETUP_TIMEOUT), Client::connect(config)) => map_setup(result)?,
        };
        let setup = async {
            let mut stream = client
                .dial(GROUP_PORT)
                .await
                .map_err(|_| PeerError::ConnectionFailed)?;
            if stream.peer_key() != expected {
                return Err(PeerError::WrongPeer.into());
            }
            session::client_hello(&mut stream, invite.link.token).await?;
            expect(&mut stream, REVIEW, &invite.roster.wire()).await?;
            write_frame(&mut stream, ACCEPT_ROSTER, &[]).await?;
            expect(&mut stream, READY, &[]).await?;
            Ok(stream)
        };
        let stream = tokio::select! {
            biased;
            _ = &mut self.stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = timeout_at(deadline, setup) => result.unwrap_or(Err(EndReason::InvitationExpired)),
        };
        let result = match stream {
            Ok(stream) => self.chat(invite.roster, vec![stream], false).await,
            Err(reason) => Err(reason),
        };
        let _ = timeout(SETUP_TIMEOUT, client.close()).await;
        result
    }

    async fn chat(
        &mut self,
        roster: Roster,
        streams: Vec<Stream>,
        host: bool,
    ) -> Result<(), EndReason> {
        let roster = roster.text();
        self.ready.store(true, Ordering::Release);
        emit_group(&self.events, GroupEvent::Ready(roster.clone()))?;
        let active = run_chat(streams, host, roster, &mut self.commands, &self.events);
        tokio::select! {
            biased;
            _ = &mut self.stop => Err(EndReason::Local),
            _ = self.events.closed() => Err(EndReason::Local),
            result = timeout(SESSION_LIFETIME, active) => result.unwrap_or(Err(EndReason::SessionExpired))
        }
    }
}

async fn expect(stream: &mut Stream, kind: u8, body: &[u8]) -> Result<(), EndReason> {
    let frame = read_bounded_frame(stream, |tag, size| tag == kind && size == body.len()).await?;
    if frame.body != body {
        return Err(PeerError::Protocol.into());
    }
    Ok(())
}

async fn read_chat(reader: &mut (impl AsyncRead + Unpin), host: bool) -> Result<Frame, EndReason> {
    read_bounded_frame(reader, |kind, size| match (kind, host) {
        (KEEPALIVE, _) => size == 0,
        (POST, true) => (1..=MAX_CHAT_BYTES).contains(&size),
        (LINE, false) => (2..=1 + MAX_CHAT_BYTES).contains(&size),
        _ => false,
    })
    .await
}

struct Link {
    writer: WriteHalf<Stream>,
    limits: Limits,
    last_seen: Instant,
}

async fn run_chat(
    streams: Vec<Stream>,
    host: bool,
    roster: Vec<String>,
    commands: &mut mpsc::Receiver<String>,
    events: &mpsc::Sender<GroupEvent>,
) -> Result<(), EndReason> {
    let (tx, mut rx) = mpsc::channel(12);
    let mut readers = JoinSet::new();
    let mut links = Vec::new();
    for (index, stream) in streams.into_iter().enumerate() {
        let (mut reader, writer) = tokio::io::split(stream);
        let tx = tx.clone();
        readers.spawn(async move {
            loop {
                let frame = match read_chat(&mut reader, host).await {
                    Ok(frame) => frame,
                    Err(reason) => return reason,
                };
                if tx.send((index, frame)).await.is_err() {
                    return EndReason::Local;
                }
            }
        });
        links.push(Link {
            writer,
            limits: Limits::default(),
            last_seen: Instant::now(),
        });
    }
    drop(tx);
    let mut total = Limits::default();
    let mut sent = Limits::default();
    let mut heartbeat = interval(HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            // A dead link ends the room instead of changing its audience.
            done = readers.join_next() => {
                return Err(done.and_then(Result::ok).unwrap_or(EndReason::Disconnected));
            }
            incoming = rx.recv() => {
                let (index, frame) = incoming.ok_or(EndReason::Disconnected)?;
                let link = &mut links[index];
                link.last_seen = Instant::now();
                if frame.kind == KEEPALIVE {
                    link.limits.keepalive()?;
                    continue;
                }
                if host {
                    let text = chat_text(&frame.body)?;
                    link.limits.chat(text.len())?;
                    total.chat(text.len())?;
                    broadcast(&mut links, index + 1, &text).await?;
                    emit_group(events, GroupEvent::Message { sender: roster[index + 1].clone(), text })?;
                } else {
                    let sender = roster.get(frame.body[0] as usize).ok_or(PeerError::Protocol)?;
                    let text = chat_text(&frame.body[1..])?;
                    total.chat(text.len())?;
                    emit_group(events, GroupEvent::Message { sender: sender.clone(), text })?;
                }
            }
            text = commands.recv() => {
                let text = text.ok_or(EndReason::Local)?;
                sent.chat(text.len())?;
                if host {
                    total.chat(text.len())?;
                    broadcast(&mut links, 0, &text).await?;
                    emit_group(events, GroupEvent::Message { sender: roster[0].clone(), text })?;
                } else {
                    write_frame(&mut links[0].writer, POST, text.as_bytes()).await?;
                }
            }
            now = heartbeat.tick() => {
                for link in &mut links {
                    if now.saturating_duration_since(link.last_seen) >= SILENCE {
                        return Err(EndReason::Disconnected);
                    }
                    write_frame(&mut link.writer, KEEPALIVE, &[]).await?;
                }
            }
        }
    }
}

fn chat_text(body: &[u8]) -> Result<String, EndReason> {
    let text = std::str::from_utf8(body).map_err(|_| PeerError::Protocol)?;
    session::validate_chat(text).map_err(|_| PeerError::Protocol)?;
    Ok(text.into())
}

async fn broadcast(links: &mut [Link], index: usize, text: &str) -> Result<(), EndReason> {
    let mut body = Vec::with_capacity(1 + text.len());
    body.push(index as u8);
    body.extend_from_slice(text.as_bytes());
    for link in links {
        write_frame(&mut link.writer, LINE, &body).await?;
    }
    Ok(())
}
