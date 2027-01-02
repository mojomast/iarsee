//! Explicit, single-use loopback test endpoints. No device I/O, user PCM,
//! persistence, discovery or automatic answer. Exchange cards independently.
mod stream;

use iarsee_direct::{Device, Host, fingerprint, inspect, join};
use iarsee_room_core::{DeviceId, InstanceId, MemberId, Room, RoomId, voice::VoiceCall};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex, MutexGuard, Weak},
    thread,
    time::Duration,
};
use tokio::{io::AsyncWriteExt, runtime::Builder, sync::oneshot, time::timeout};

const SETUP: Duration = Duration::from_secs(60);

/// A voice-only capability for the local test pair. No string conversion,
/// serialization or public constructor: only this module can issue one, and
/// direct TLS checks ALPN against its exact, unmodified invitation. Both
/// endpoints agree out of band on the single RTP mapping `111 opus/48000/2`.
///
/// ```compile_fail
/// use iarsee_native::voice::Endpoint;
/// fn relabel(guest: &mut Endpoint, room_invitation: &str, card: &str) {
///     guest.answer(room_invitation, card).unwrap();
/// }
/// ```
#[derive(Clone)]
pub struct Invitation {
    direct: String,
    issuer: Weak<Mutex<State>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Identity,
    Invitation,
    State,
    Worker,
    Timeout,
    Transport,
    Protocol,
    Codec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Offering,
    Answering,
    Active,
    Held,
    Ended,
}

/// The invitation is available only while waiting for an answer. Treat it
/// as private. Counts exclude idle ticks. Peak is the last sink magnitude.
#[derive(Clone)]
pub struct Snapshot {
    pub phase: Phase,
    pub invitation: Option<Invitation>,
    pub muted: bool,
    pub focused: bool,
    pub deafened: bool,
    pub transmitting: bool,
    pub sent: u32,
    pub played: u32,
    pub peak: u16,
    pub error: Option<Error>,
}

struct Gate {
    call: VoiceCall,
    peer: MemberId,
    session: InstanceId,
}

struct State {
    view: Snapshot,
    gate: Option<Gate>,
    down: bool,
    // Reject playback spanning even a short hold/deafen transition.
    generation: u64,
    press: u64,
}

impl State {
    fn update(&mut self) {
        let view = &mut self.view;
        if let Some(gate) = &mut self.gate {
            gate.call.controls(true, view.focused, view.muted);
            gate.call.set_deafened(view.deafened);
            let transmitting = gate.call.may_transmit(gate.peer, gate.session);
            if transmitting != view.transmitting {
                self.press = self.press.saturating_add(1);
            }
            view.transmitting = transmitting;
            if !gate.call.may_play(gate.peer, gate.session) {
                view.peak = 0;
            }
        }
    }

    fn connected(&mut self, invite: &str, hosting: bool) -> Result<(), Error> {
        let (_, host, guest) = inspect(invite).map_err(|_| Error::Invitation)?;
        let (local, remote) = if hosting {
            (host, guest)
        } else {
            (guest, host)
        };
        let digest = crate::invitation_digest(invite);
        let room_id = RoomId(digest[..16].try_into().unwrap());
        let session = InstanceId(digest[16..].try_into().unwrap());
        let room = Room::open(room_id, DeviceId(local), DeviceId(remote), hosting)
            .map_err(|_| Error::Identity)?;
        let peer = MemberId(room_id, DeviceId(remote));
        let mut call = if hosting {
            VoiceCall::outgoing(&room, session)
        } else {
            VoiceCall::incoming(&room, peer, session)
        }
        .map_err(|_| Error::Identity)?;
        if self.view.phase == Phase::Ended || !self.view.focused {
            return Err(Error::State);
        }
        // Entering the explicit test grants only the generated source and
        // measuring sink. A press made during setup must be released first.
        call.controls(true, self.view.focused, self.view.muted);
        call.push_to_talk(self.down);
        if hosting {
            call.peer_answer(peer, session)
        } else {
            call.answer(peer, session)
        }
        .map_err(|_| Error::State)?;
        self.gate = Some(Gate {
            call,
            peer,
            session,
        });
        self.view.invitation = None;
        self.view.phase = Phase::Active;
        self.update();
        Ok(())
    }

    fn end(&mut self, error: Option<Error>) {
        if self.view.phase == Phase::Ended {
            return;
        }
        if let Some(mut gate) = self.gate.take() {
            gate.call.disconnect();
        }
        self.view.phase = Phase::Ended;
        self.view.invitation = None;
        self.view.transmitting = false;
        self.view.peak = 0;
        self.view.error = error;
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(|poison| poison.into_inner())
}

enum Start {
    Host(String),
    Answer(String),
}

/// A fresh ephemeral direct identity and at most one worker per endpoint.
/// Create a new endpoint after hang-up. All UI methods are synchronous.
pub struct Endpoint {
    device: Device,
    state: Shared,
    stop: Option<oneshot::Sender<()>>,
}

impl Endpoint {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            device: Device::generate().map_err(|_| Error::Identity)?,
            state: Arc::new(Mutex::new(State {
                view: Snapshot {
                    phase: Phase::Idle,
                    invitation: None,
                    muted: true,
                    focused: true,
                    deafened: false,
                    transmitting: false,
                    sent: 0,
                    played: 0,
                    peak: 0,
                    error: None,
                },
                gate: None,
                down: false,
                generation: 0,
                press: 0,
            })),
            stop: None,
        })
    }

    pub fn card(&self) -> String {
        self.device.card()
    }

    pub fn snapshot(&self) -> Snapshot {
        lock(&self.state).view.clone()
    }

    /// Explicitly invite the owner of a reviewed guest card.
    pub fn host(&mut self, guest_card: &str) -> Result<(), Error> {
        if fingerprint(guest_card).map_err(|_| Error::Identity)? == self.device.fingerprint() {
            return Err(Error::Identity);
        }
        self.start(Start::Host(guest_card.into()))
    }

    /// Only after explicit local acceptance. Check both pins and the address
    /// before opening a socket. A plain room invitation is never accepted.
    pub fn answer(&mut self, invitation: &Invitation, host_card: &str) -> Result<(), Error> {
        {
            let issuer = invitation.issuer.upgrade().ok_or(Error::Invitation)?;
            let s = lock(&issuer);
            if s.view.phase != Phase::Offering
                || s.view
                    .invitation
                    .as_ref()
                    .is_none_or(|current| current.direct != invitation.direct)
            {
                return Err(Error::Invitation);
            }
        }
        let (addr, host, guest) = inspect(&invitation.direct).map_err(|_| Error::Invitation)?;
        if addr.ip() != Ipv4Addr::LOCALHOST {
            return Err(Error::Invitation);
        }
        if host == guest
            || guest != self.device.fingerprint()
            || fingerprint(host_card).map_err(|_| Error::Identity)? != host
        {
            return Err(Error::Identity);
        }
        self.start(Start::Answer(invitation.direct.clone()))
    }

    fn start(&mut self, start: Start) -> Result<(), Error> {
        let mut state = lock(&self.state);
        if state.view.phase != Phase::Idle || !state.view.focused {
            return Err(Error::State);
        }
        state.view.phase = match start {
            Start::Host(_) => Phase::Offering,
            Start::Answer(_) => Phase::Answering,
        };
        let shared = self.state.clone();
        let device = self.device.clone();
        let (send, stop) = oneshot::channel();
        thread::Builder::new()
            .name("synthetic-opus".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let runtime = Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| Error::Worker)?;
                    runtime.block_on(run(&shared, device, start, stop))
                }))
                .unwrap_or(Err(Error::Worker));
                lock(&shared).end(result.err());
            })
            .map_err(|_| {
                state.end(Some(Error::Worker));
                Error::Worker
            })?;
        self.stop = Some(send);
        Ok(())
    }

    pub fn set_muted(&self, muted: bool) {
        let mut s = lock(&self.state);
        s.view.muted = muted;
        s.update();
    }

    pub fn set_focused(&self, focused: bool) {
        let mut s = lock(&self.state);
        s.view.focused = focused;
        s.update();
    }

    pub fn set_deafened(&self, deafened: bool) {
        let mut s = lock(&self.state);
        if deafened != s.view.deafened {
            s.generation = s.generation.saturating_add(1);
        }
        s.view.deafened = deafened;
        s.update();
    }

    pub fn push_to_talk(&self, down: bool) {
        let mut s = lock(&self.state);
        s.down = down;
        if let Some(gate) = &mut s.gate {
            gate.call.push_to_talk(down);
        }
        s.update();
    }

    pub fn hold(&self) -> Result<(), Error> {
        let mut s = lock(&self.state);
        let gate = s.gate.as_mut().ok_or(Error::State)?;
        gate.call
            .hold(gate.peer, gate.session)
            .map_err(|_| Error::State)?;
        s.generation = s.generation.saturating_add(1);
        s.view.phase = Phase::Held;
        s.update();
        Ok(())
    }

    pub fn resume(&self) -> Result<(), Error> {
        let mut s = lock(&self.state);
        let gate = s.gate.as_mut().ok_or(Error::State)?;
        gate.call
            .resume(gate.peer, gate.session)
            .map_err(|_| Error::State)?;
        s.generation = s.generation.saturating_add(1);
        s.view.phase = Phase::Active;
        s.update();
        Ok(())
    }

    pub fn hang_up(&mut self) {
        lock(&self.state).end(None);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.hang_up();
    }
}

async fn run(
    shared: &Shared,
    device: Device,
    start: Start,
    stop: oneshot::Receiver<()>,
) -> Result<(), Error> {
    let hosting = matches!(start, Start::Host(_));
    let setup = timeout(SETUP, async {
        let (channel, invite) = match start {
            Start::Host(card) => {
                let host = Host::bind(&device, Ipv4Addr::LOCALHOST, &card)
                    .await
                    .map_err(|_| Error::Transport)?;
                let invite = host.invitation();
                {
                    let mut s = lock(shared);
                    if s.view.phase != Phase::Offering {
                        return Err(Error::State);
                    }
                    s.view.invitation = Some(Invitation {
                        direct: invite.clone(),
                        issuer: Arc::downgrade(shared),
                    });
                }
                (host.accept().await.map_err(|_| Error::Transport)?, invite)
            }
            Start::Answer(invite) => (
                join(&device, &invite).await.map_err(|_| Error::Transport)?,
                invite,
            ),
        };
        lock(shared).connected(&invite, hosting)?;
        Ok(channel)
    });
    let mut channel = tokio::select! {
        biased;
        _ = stop => return Ok(()),
        result = setup => result.map_err(|_| Error::Timeout)??,
    };
    let result = timeout(
        Duration::from_secs(90),
        stream::exchange(shared, &mut channel),
    )
    .await
    .map_err(|_| Error::Timeout)?;
    // A graceful end is TLS close_notify, with no media-layer sentinel.
    if result.is_ok() {
        timeout(Duration::from_secs(2), channel.shutdown())
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Transport)?;
    }
    result
}
