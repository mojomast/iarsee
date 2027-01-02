//! Test-only bridge from authenticated MLS senders to the Pixel Board SDK.
//! Membership and consent are fixture decisions. A clean suspension consumes
//! the participant, including the MLS provider, TLS device and application.
use super::{Device, decode, pinned_sender, restart::Checkpoint, three_member_group};
use iarsee_direct::{Device as Endpoint, Host, inspect, join};
use iarsee_room_apps::{
    Action, Capability, Event, Grant, Id, Package, RoomApp, Scope, Stamp, VERSION, decode_action,
    encode_action,
};
use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, LaunchError, Launcher, Panel, Surface,
};
use openmls::prelude::*;
use std::{net::Ipv4Addr, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const LIMIT: usize = 16 * 1024;
const HISTORY_LIMIT: usize = 256;
const TOOL: Panel = Panel::Application(Application::PixelBoard);

#[path = "catch_up.rs"]
mod catch_up;

#[path = "poll.rs"]
mod poll;

#[path = "process.rs"]
mod process;

#[path = "transcript.rs"]
mod transcript;

// An invitation for each leg, including forwarding. A forwarding peer's
// authenticated transport identity is never used as the original app author.
async fn ship(from: &Participant, to: &Participant, wire: &[u8]) -> Result<Vec<u8>, &'static str> {
    from.require_ready()?;
    to.require_ready()?;
    let (from, to) = (&from.endpoint, &to.endpoint);
    assert!((1..=LIMIT).contains(&wire.len()));
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = Host::bind(from, Ipv4Addr::LOCALHOST, &to.card())
            .await
            .unwrap();
        let invite = listener.invitation();
        let (addr, source, destination) = inspect(&invite).unwrap();
        assert!(addr.ip().is_loopback());
        assert!(source == from.fingerprint() && destination == to.fingerprint());
        let (mut tx, mut rx) = tokio::try_join!(listener.accept(), join(to, &invite)).unwrap();
        let send = async {
            tx.write_u32(wire.len() as u32).await.unwrap();
            tx.write_all(wire).await.unwrap();
            tx.flush().await.unwrap();
        };
        let receive = async {
            let size = rx.read_u32().await.unwrap() as usize;
            assert!((1..=LIMIT).contains(&size));
            let mut bytes = vec![0; size];
            rx.read_exact(&mut bytes).await.unwrap();
            bytes
        };
        tokio::join!(send, receive).1
    })
    .await
    .map_err(|_| "local TLS transfer timed out")
}

#[derive(Debug, PartialEq, Eq)]
enum Session {
    Ready,
    NeedsNewSession,
}

struct Participant {
    session: Session,
    device: Device,
    endpoint: Endpoint,
    group: MlsGroup,
    board: RoomApp,
    workspace: Launcher,
    grants: [Grant; 3],
    roster: Roster,
    me: usize,
    clock: u64,
    chat: transcript::Chat,
    history: Vec<(usize, Vec<u8>)>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Roster {
    pins: [CredentialWithKey; 3],
    actors: [Id; 3],
}

#[derive(PartialEq)]
enum Source {
    Live,
    Checkpoint,
}

// Trusted fixture metadata kept by the test operator while the member is
// offline. No app permissions are saved. A reload must explicitly reauthorize.
struct Offline<D = tempfile::TempDir> {
    checkpoint: Checkpoint<D>,
    workspace_key: zeroize::Zeroizing<Id>,
    id: GroupId,
    fingerprint: Id,
    me: usize,
    scope: Scope,
    roster: Roster,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Local {
    identity: Vec<u8>,
    workspace: Vec<u8>,
    chat_progress: ([u8; 3], [u8; 3], usize),
    minimum_generation: [u64; 3],
    history: Vec<(usize, Vec<u8>)>,
}

impl Drop for Local {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.identity.zeroize();
        for (_, body) in &mut self.history {
            body.zeroize();
        }
    }
}

impl<D: AsRef<std::path::Path>> Offline<D> {
    fn resume(
        mut self,
        pins: &[CredentialWithKey; 3],
        approved: [Option<u64>; 3],
        local_review: AppReview,
    ) -> Result<Participant, &'static str> {
        if pins != &self.roster.pins {
            return Err("roster changed");
        }
        let (device, group, mut saved): (_, _, Local) = self
            .checkpoint
            .restore_with(&self.id, &pins[self.me], &pins.each_ref())
            .map_err(|_| "inconsistent checkpoint")?;
        let endpoint = Endpoint::restore(&saved.identity).map_err(|_| "invalid device")?;
        if endpoint.fingerprint() != self.fingerprint || saved.history.len() > HISTORY_LIMIT {
            return Err("unexpected device or history");
        }
        let mut client =
            Participant::new(device, group, self.me, self.scope, self.roster, endpoint);
        client.workspace = Launcher::open(&self.workspace_key, &saved.workspace)
            .map_err(|_| "invalid workspace")?;
        assert!(matches!(
            client.workspace.launch(TOOL),
            Err(LaunchError::ReviewRequired)
        ));
        client
            .workspace
            .review(Application::PixelBoard, local_review)
            .map_err(|_| "missing board")?;
        for ((grant, decision), minimum) in client
            .grants
            .iter_mut()
            .zip(approved)
            .zip(saved.minimum_generation)
        {
            if decision.is_some_and(|n| n < minimum) {
                return Err("stale approval");
            }
            grant.generation = decision.unwrap_or(minimum);
            grant.active = decision.is_some();
        }
        for (sender, bytes) in &saved.history {
            client.accept(*sender, bytes, Source::Checkpoint)?;
        }
        if client.chat.progress() != saved.chat_progress {
            return Err("inconsistent transcript");
        }
        // Older checkpoints may have filled the shared log despite held lines.
        if client.chat.missing() > HISTORY_LIMIT - saved.history.len() {
            return Err("capacity");
        }
        // The sealed pixels and reconstructed registers must agree before
        // local access or further edits are allowed.
        if local_review == AppReview::Enabled {
            let Ok(Surface::PixelBoard(view)) = client.workspace.launch(TOOL) else {
                return Err("board unavailable");
            };
            for y in 0..16 {
                for x in 0..16 {
                    if view.pixel(x, y) != client.board.pixel(x as u8, y as u8) {
                        return Err("inconsistent board");
                    }
                }
            }
        }
        client.history = std::mem::take(&mut saved.history);
        Ok(client)
    }
}

impl Participant {
    fn new(
        device: Device,
        group: MlsGroup,
        me: usize,
        scope: Scope,
        roster: Roster,
        endpoint: Endpoint,
    ) -> Self {
        Self {
            session: Session::Ready,
            device,
            endpoint,
            group,
            board: RoomApp::new(scope),
            workspace: Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap(),
            grants: roster.actors.map(|actor| Grant {
                scope,
                actor,
                capability: Capability::Write,
                generation: 1,
                active: false,
            }),
            roster,
            me,
            clock: 0,
            chat: transcript::Chat::default(),
            history: Vec::new(),
        }
    }

    fn require_ready(&self) -> Result<(), &'static str> {
        match self.session {
            Session::Ready => Ok(()),
            Session::NeedsNewSession => Err("new trusted session required"),
        }
    }

    fn suspend(self) -> Result<Offline, &'static str> {
        self.require_ready()?;
        let mut checkpoint = Checkpoint::new();
        let id = self.group.group_id().clone();
        let workspace_key = zeroize::Zeroizing::new(random_id());
        let local = Local {
            identity: std::mem::take(&mut *self.endpoint.export()),
            workspace: self.workspace.seal(&workspace_key).unwrap(),
            chat_progress: self.chat.progress(),
            minimum_generation: self
                .grants
                .map(|g| g.generation.checked_add(u64::from(!g.active)).unwrap()),
            history: self.history,
        };
        checkpoint
            .save_with(self.device, self.group, local)
            .unwrap();
        Ok(Offline {
            checkpoint,
            workspace_key,
            id,
            fingerprint: self.endpoint.fingerprint(),
            me: self.me,
            scope: self.board.scope(),
            roster: self.roster,
        })
    }

    fn send(&mut self, body: Vec<u8>) -> Result<Vec<u8>, &'static str> {
        self.require_ready()?;
        self.accept(self.me, &body, Source::Live)?;
        let wire = self.device.send(&mut self.group, &body);
        self.history.push((self.me, body));
        Ok(wire)
    }

    fn say(&mut self, text: &str) -> Vec<u8> {
        self.send(self.chat.compose(self.me, text).unwrap())
            .unwrap()
    }

    fn paint(&mut self, x: u8, color: u8) -> Vec<u8> {
        let grant = self.grants[self.me];
        let event = Event {
            version: VERSION,
            scope: self.board.scope(),
            generation: grant.generation,
            stamp: Stamp {
                counter: self.clock + 1,
                actor: grant.actor,
            },
            action: Action::Pixel { x, y: 2, color },
        };
        // The MLS application plaintext binds the operation to an instance,
        // generation and logical time. No sender or grant comes from the wire.
        let mut payload = b"board-v1".to_vec();
        payload.extend_from_slice(&event.scope.room);
        payload.extend_from_slice(&event.scope.instance);
        payload.extend_from_slice(&event.generation.to_be_bytes());
        payload.extend_from_slice(&event.stamp.counter.to_be_bytes());
        payload.extend(encode_action(&event.action).unwrap());
        self.send(payload).unwrap()
    }

    fn apply(&mut self, pins: &[CredentialWithKey; 3], wire: &[u8]) -> Result<usize, &'static str> {
        self.receive(pins, wire, |client, sender, bytes| {
            // A new MLS frame can carry the exact line already accounted for.
            // A different body at that sequence must still fail validation.
            if bytes.starts_with(transcript::PREFIX)
                && client
                    .history
                    .iter()
                    .any(|(author, body)| *author == sender && *body == bytes)
            {
                return Ok(None);
            }
            client.accept(sender, &bytes, Source::Live)?;
            client.history.push((sender, bytes));
            Ok(Some(sender))
        })?
        .ok_or("repeated chat sequence")
    }

    fn receive<T>(
        &mut self,
        pins: &[CredentialWithKey; 3],
        wire: &[u8],
        validate: impl FnOnce(&mut Self, usize, Vec<u8>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        self.require_ready()?;
        if pins != &self.roster.pins {
            return Err("roster changed");
        }
        if self.history.len() >= HISTORY_LIMIT || wire.len() > LIMIT {
            return Err("capacity");
        }
        let group = &mut self.group;
        let message = decode(wire).map_err(|_| "invalid MLS frame")?;
        if message.group_id() != group.group_id()
            || message.epoch() != group.epoch()
            || message.content_type() != ContentType::Application
        {
            return Err("wrong group, epoch or message type");
        }
        let ProtocolMessage::PrivateMessage(message) = message else {
            return Err("expected a private application message");
        };
        let processed = group
            .process_message(&self.device.provider, message)
            .map_err(|_| "MLS")?;
        // OpenMLS consumed this message. Only successful handling of this
        // same plaintext can leave the participant usable. Never rewind MLS.
        self.session = Session::NeedsNewSession;
        let sender = pins
            .iter()
            .position(|pin| pinned_sender(group, &processed, &[pin]))
            .ok_or("unknown device")?;
        let ProcessedMessageContent::ApplicationMessage(msg) = processed.into_content() else {
            return Err("wrong content");
        };
        let result = validate(self, sender, msg.into_bytes())?;
        self.session = Session::Ready;
        Ok(result)
    }

    fn accept(&mut self, sender: usize, bytes: &[u8], source: Source) -> Result<(), &'static str> {
        let actor = *self.roster.actors.get(sender).ok_or("unknown sender")?;
        let mut grant = self.grants[sender];
        let remaining = HISTORY_LIMIT - self.history.len();
        if let Some(body) = bytes.strip_prefix(transcript::PREFIX) {
            return self.chat.accept_with_space(sender, body, remaining);
        }
        if remaining <= self.chat.missing() {
            return Err("capacity");
        }
        let body = bytes.strip_prefix(b"board-v1").ok_or("wrong app")?;
        let body = body
            .strip_prefix(&self.board.scope().room)
            .ok_or("wrong room")?;
        let (header, operation) = body.split_at_checked(48).ok_or("short header")?;
        let scope = self.board.scope();
        if header[..32] != scope.instance {
            return Err("wrong instance");
        }
        let counter = u64::from_be_bytes(header[40..48].try_into().unwrap());
        let event = Event {
            version: VERSION,
            scope,
            generation: u64::from_be_bytes(header[32..40].try_into().unwrap()),
            stamp: Stamp { counter, actor },
            action: decode_action(operation).map_err(|_| "bad edit")?,
        };
        // Reconstruct previously accepted history only from a verified local
        // checkpoint. Never substitute generations for a live or deferred edit.
        if source == Source::Checkpoint && (1..=grant.generation).contains(&event.generation) {
            grant.generation = event.generation;
        }
        let Ok(Surface::PixelBoard(view)) = self.workspace.launch(TOOL) else {
            return Err("local review required");
        };
        self.board
            .apply(&event, actor, &grant)
            .map_err(|_| "permission or edit")?;
        if source == Source::Live
            && let Action::Pixel { x, y, .. } = event.action
        {
            // Project the winning value, which may differ from this edit.
            view.paint(x.into(), y.into(), self.board.pixel(x, y).unwrap())
                .unwrap();
        }
        self.clock = self.clock.max(counter);
        Ok(())
    }

    async fn deliver(&mut self, via: &Self, pins: &[CredentialWithKey; 3], wire: &[u8]) -> usize {
        let incoming = ship(via, self, wire).await.unwrap();
        self.apply(pins, &incoming).unwrap()
    }
}

fn random_id() -> Id {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).unwrap();
    bytes
}

fn assert_roster(group: &MlsGroup, pins: &[CredentialWithKey; 3]) {
    assert_eq!(group.members().count(), pins.len());
    for pin in pins {
        assert_eq!(
            group
                .members()
                .filter(|m| super::is_pinned(&[pin], &m.credential, &m.signature_key))
                .count(),
            1
        );
    }
}

fn group() -> ([Participant; 3], [CredentialWithKey; 3]) {
    let [a, b, c] = ["Alice", "Bob", "Charlie"].map(Device::new);
    let pins = [
        a.credential.clone(),
        b.credential.clone(),
        c.credential.clone(),
    ];
    let (ga, gb, gc) = three_member_group(&a, &b, &c);
    for group in [&ga, &gb, &gc] {
        assert_eq!(group.group_id(), ga.group_id());
        assert_eq!(group.epoch(), ga.epoch());
        assert!(group.epoch_authenticator().as_slice() == ga.epoch_authenticator().as_slice());
        assert_roster(group, &pins);
    }
    // Per-instance random pseudonyms assigned by the test host. No MLS
    // credential or device name is exposed to the app.
    let actors = [random_id(), random_id(), random_id()];
    let scope = Scope {
        room: random_id(),
        instance: random_id(),
        package: Package::PixelBoard,
    };
    let members = [(0, a, ga), (1, b, gb), (2, c, gc)].map(|(i, device, group)| {
        let mut client = Participant::new(
            device,
            group,
            i,
            scope,
            Roster {
                pins: pins.clone(),
                actors,
            },
            Endpoint::generate().unwrap(),
        );
        // Synthetic initial local review is independent of write grants.
        client
            .workspace
            .review(Application::PixelBoard, AppReview::Enabled)
            .unwrap();
        client
    });
    (members, pins)
}

#[tokio::test]
async fn workspace_survives_alternating_disconnects_and_exports_only_the_layout() {
    let ([mut alice, mut bob, mut charlie], pins) = group();
    alice.workspace.preferences_mut().compact = true;
    let original = alice.workspace.manifest().id();
    for client in [&mut alice, &mut bob, &mut charlie] {
        for grant in &mut client.grants {
            grant.active = true;
        }
    }
    let hello = alice.say("Let's draw a sunrise.");
    bob.deliver(&alice, &pins, &hello).await;
    charlie.deliver(&alice, &pins, &hello).await;
    let reply = bob.say("I'll paint the hills.");
    alice.deliver(&bob, &pins, &reply).await;
    charlie.deliver(&bob, &pins, &reply).await;
    let c_reply = charlie.say("I'll add the sky.");
    bob.deliver(&charlie, &pins, &c_reply).await;
    alice.deliver(&charlie, &pins, &c_reply).await;
    let a = alice.paint(0, 1);
    assert_eq!(bob.deliver(&alice, &pins, &a).await, 0);
    assert_eq!(charlie.deliver(&alice, &pins, &a).await, 0);
    let b = bob.paint(1, 2);
    assert_eq!(alice.deliver(&bob, &pins, &b).await, 1);
    assert_eq!(charlie.deliver(&bob, &pins, &b).await, 1);
    let c = charlie.paint(2, 3);
    assert_eq!(alice.deliver(&charlie, &pins, &c).await, 2);
    assert_eq!(bob.deliver(&charlie, &pins, &c).await, 2);
    let saved_bob = bob.suspend().unwrap();
    let while_away = alice.say("Try a warmer color.");
    charlie.deliver(&alice, &pins, &while_away).await;
    let delayed_a = alice.paint(3, 4);
    let delayed_c = charlie.paint(3, 5);
    charlie.deliver(&alice, &pins, &delayed_a).await;
    alice.deliver(&charlie, &pins, &delayed_c).await;
    let saved_alice = alice.suspend().unwrap();
    let solo = charlie.paint(4, 6);
    let mut bob = saved_bob
        .resume(&pins, [Some(1); 3], AppReview::Enabled)
        .unwrap();
    // Bob can obtain Alice's original ciphertext from Charlie while she is
    // absent, and still authenticate Alice as the sender.
    assert_eq!(bob.deliver(&charlie, &pins, &while_away).await, 0);
    assert_eq!(bob.deliver(&charlie, &pins, &delayed_a).await, 0);
    bob.deliver(&charlie, &pins, &delayed_c).await;
    bob.deliver(&charlie, &pins, &solo).await;
    let late_b = bob.paint(5, 7);
    charlie.deliver(&bob, &pins, &late_b).await;
    let late_chat = bob.say("The hills are done.");
    charlie.deliver(&bob, &pins, &late_chat).await;
    let late_c = charlie.paint(6, 8);
    bob.deliver(&charlie, &pins, &late_c).await;
    let mut alice = saved_alice
        .resume(&pins, [Some(1); 3], AppReview::Enabled)
        .unwrap();
    assert_eq!(alice.workspace.manifest().id(), original);
    assert!(alice.workspace.preferences().compact);
    alice.deliver(&charlie, &pins, &solo).await;
    assert_eq!(alice.deliver(&charlie, &pins, &late_b).await, 1);
    assert_eq!(alice.deliver(&charlie, &pins, &late_chat).await, 1);
    alice.deliver(&charlie, &pins, &late_c).await;
    assert!(alice.apply(&pins, &late_chat).is_err());
    assert_eq!(alice.chat.visible().len(), 5);
    assert_eq!(alice.chat, bob.chat);
    assert_eq!(bob.chat, charlie.chat);
    assert_eq!(alice.board, bob.board);
    assert_eq!(bob.board, charlie.board);
    let winner = if alice.roster.actors[0] > alice.roster.actors[2] {
        4
    } else {
        5
    };
    assert_eq!(alice.board.pixel(3, 2), Some(winner));
    assert_eq!(alice.board.pixel(6, 2), Some(8));

    for client in [&mut alice, &mut bob, &mut charlie] {
        let Surface::PixelBoard(board) = client.workspace.launch(TOOL).unwrap() else {
            unreachable!()
        };
        assert_eq!(board.pixel(3, 2), Some(winner));
        assert_eq!(board.pixel(6, 2), Some(8));
    }
    let portable = alice.workspace.export_json().unwrap();
    assert_eq!(
        portable,
        BundledTemplate::CreativeStudio
            .template()
            .export_json()
            .unwrap()
    );
    let mut fresh = Launcher::import_json(&portable).unwrap();
    assert_ne!(original, fresh.manifest().id());
    assert!(!fresh.preferences().compact);
    assert!(matches!(
        fresh.launch(TOOL),
        Err(LaunchError::ReviewRequired)
    ));
    fresh
        .review(Application::PixelBoard, AppReview::Enabled)
        .unwrap();
    let Surface::PixelBoard(blank) = fresh.launch(TOOL).unwrap() else {
        unreachable!()
    };
    assert_eq!(blank.pixel(6, 2), Some(0));
    assert!(matches!(
        fresh.launch(Panel::Application(Application::Checklist)),
        Err(LaunchError::ReviewRequired)
    ));
}

#[test]
fn duplicates_are_harmless_but_conflicting_plaintext_ends_the_session() {
    let ([mut alice, mut bob, _], pins) = group();
    let first = alice.say("original");
    assert_eq!(bob.apply(&pins, b""), Err("invalid MLS frame"));
    assert_eq!(bob.apply(&pins, &first), Ok(0));
    assert_eq!(bob.apply(&pins, &first), Err("MLS"));
    let mut body = alice.history[0].1.clone();
    let duplicate = alice.device.send(&mut alice.group, &body);
    assert_eq!(bob.apply(&pins, &duplicate), Err("repeated chat sequence"));
    assert_eq!(bob.history.len(), 1);
    let mut bob = bob
        .suspend()
        .unwrap()
        .resume(&pins, [None; 3], AppReview::Enabled)
        .unwrap();
    let reply = bob.say("received");
    assert_eq!(alice.apply(&pins, &reply), Ok(1));

    body.push(b'!');
    let conflict = alice.device.send(&mut alice.group, &body);
    assert_eq!(bob.apply(&pins, &conflict), Err("repeated chat sequence"));
    assert_eq!(bob.session, Session::NeedsNewSession);
    let stopped = "new trusted session required";
    let local = bob.chat.compose(bob.me, "blocked").unwrap();
    assert_eq!(bob.send(local), Err(stopped));
    assert_eq!(bob.apply(&pins, &conflict), Err(stopped));
    assert_eq!(bob.apply(&pins, &alice.say("next")), Err(stopped));
    assert_eq!(bob.chat.visible(), [(0, "original"), (1, "received")]);
    assert_eq!(bob.history.len(), 2);
    assert_eq!(bob.suspend().err(), Some(stopped));

    // Start with independent provider state and freshly verified pins.
    let ([mut fresh_alice, mut fresh_bob, _], fresh_pins) = group();
    assert_ne!(pins, fresh_pins);
    assert_eq!(fresh_alice.apply(&fresh_pins, &fresh_bob.say("new")), Ok(1));
}

fn nearly_full_group() -> ([Participant; 3], [CredentialWithKey; 3]) {
    let ([alice, mut bob, mut carol], pins) = group();
    bob.grants[1].active = true;
    carol.grants[1].active = true;
    carol.grants[2].active = true;
    for _ in 0..HISTORY_LIMIT - 3 {
        carol.paint(0, 1);
    }
    ([alice, bob, carol], pins)
}

#[test]
fn consuming_a_line_that_overcommits_history_stops_the_receiver() {
    let ([mut alice, _, mut carol], pins) = nearly_full_group();
    let first = alice.say("first");
    alice.say("second");
    alice.say("third");
    let fourth = alice.say("fourth");
    // Only three slots remain, so accepting line four would overcommit.
    assert_eq!(carol.apply(&pins, &fourth), Err("capacity"));
    assert_eq!(carol.history.len(), HISTORY_LIMIT - 3);
    assert_eq!(carol.chat.progress(), ([0; 3], [0; 3], 0));
    assert_eq!(
        carol.apply(&pins, &first),
        Err("new trusted session required")
    );
    assert_eq!(carol.suspend().err(), Some("new trusted session required"));
}

fn with_reserved_slot() -> ([Participant; 3], [CredentialWithKey; 3], Vec<u8>) {
    let ([mut alice, mut bob, mut carol], pins) = nearly_full_group();
    let first = alice.say("first");
    let second = alice.say("second");
    carol.apply(&pins, &second).unwrap();
    carol.apply(&pins, &bob.paint(1, 2)).unwrap();
    let carol = carol
        .suspend()
        .unwrap()
        .resume(&pins, [None, Some(1), Some(1)], AppReview::Enabled)
        .unwrap();
    ([alice, bob, carol], pins, first)
}

#[test]
fn reserved_slot_rejects_unrelated_incoming_edits_and_chat() {
    for edit in [true, false] {
        let ([_, mut bob, mut carol], pins, _) = with_reserved_slot();
        let wire = if edit {
            bob.paint(1, 3)
        } else {
            bob.say("unrelated")
        };
        assert_eq!(carol.apply(&pins, &wire), Err("capacity"));
        assert_eq!(carol.board.pixel(1, 2), Some(2));
        assert_eq!(carol.history.len(), HISTORY_LIMIT - 1);
        assert!(carol.chat.visible().is_empty());
        assert_eq!(carol.session, Session::NeedsNewSession);
    }
}

#[test]
fn combined_history_reserves_missing_chat_across_restart() {
    let ([_, _, mut carol], pins, first) = with_reserved_slot();
    // The last slot belongs to Alice's first line, even after replay.
    let local_edit = carol.history[0].1.clone();
    assert_eq!(carol.send(local_edit), Err("capacity"));
    assert_eq!(carol.board.pixel(1, 2), Some(2));
    assert_eq!(carol.history.len(), HISTORY_LIMIT - 1);
    assert!(carol.chat.visible().is_empty());
    assert_eq!(carol.apply(&pins, &first), Ok(0));
    assert_eq!(carol.chat.visible(), [(0, "first"), (0, "second")]);
    assert_eq!(carol.history.len(), HISTORY_LIMIT);
    // No MLS processing when the combined history is already full.
    assert_eq!(carol.apply(&pins, &first), Err("capacity"));
    assert!(carol.suspend().is_ok());
}

#[test]
fn combined_history_rejects_overcommitted_checkpoint() {
    let ([mut alice, mut bob, _], pins) = group();
    bob.grants[1].active = true;
    bob.paint(0, 1);
    alice.say("missing");
    bob.apply(&pins, &alice.say("held")).unwrap();
    // Model previously accepted, idempotent board edits consuming the last slot.
    bob.history.resize(HISTORY_LIMIT, bob.history[0].clone());
    assert_eq!(
        bob.suspend()
            .unwrap()
            .resume(&pins, [None, Some(1), None], AppReview::Enabled)
            .err(),
        Some("capacity")
    );
}

#[test]
fn missing_local_history_cannot_reset_sender_sequence() {
    let ([mut alice, _, _], pins) = group();
    alice.say("accepted");
    alice.history.pop();
    assert_eq!(
        alice
            .suspend()
            .unwrap()
            .resume(&pins, [None; 3], AppReview::Enabled)
            .err(),
        Some("inconsistent transcript")
    );
}

#[test]
fn restart_never_restores_app_grants() {
    let ([mut alice, _, _], pins) = group();
    alice.grants[0].active = true;
    alice.paint(1, 3);
    assert!(matches!(
        alice
            .suspend()
            .unwrap()
            .resume(&pins, [None; 3], AppReview::Enabled),
        Err("permission or edit")
    ));
}

#[test]
fn deferred_edits_require_current_consent_even_after_reapproval() {
    let ([mut alice, mut bob, mut carol], pins) = group();
    alice.grants[0].active = true;
    let initial = alice.paint(0, 1);
    for reader in [&mut bob, &mut carol] {
        reader.grants[0].active = true;
        reader.apply(&pins, &initial).unwrap();
        reader.grants[0].active = false;
    }
    let first = alice.paint(1, 2);
    let second = alice.paint(1, 3);
    assert_eq!(bob.apply(&pins, &first), Err("permission or edit"));
    assert_eq!(bob.suspend().err(), Some("new trusted session required"));
    let mut carol = carol
        .suspend()
        .unwrap()
        .resume(&pins, [Some(2), None, None], AppReview::Enabled)
        .unwrap();
    assert_eq!(carol.board.pixel(0, 2), Some(1));
    alice.grants[0].generation = 2;
    assert_eq!(carol.apply(&pins, &alice.paint(1, 4)), Ok(0));
    assert_eq!(carol.apply(&pins, &second), Err("permission or edit"));
    assert_eq!(carol.board.pixel(1, 2), Some(4));
    assert_eq!(carol.session, Session::NeedsNewSession);
}

#[test]
fn reject_reordered_roster_and_regressed_authority() {
    let ([alice, mut bob, _], mut pins) = group();
    pins.swap(1, 2);
    assert!(matches!(
        alice
            .suspend()
            .unwrap()
            .resume(&pins, [Some(1); 3], AppReview::Enabled),
        Err("roster changed")
    ));
    pins.swap(1, 2);
    bob.grants[0].generation = 2;
    assert!(matches!(
        bob.suspend()
            .unwrap()
            .resume(&pins, [Some(1); 3], AppReview::Enabled),
        Err("stale approval")
    ));
}

#[test]
fn restore_rejects_divergent_pixels_or_missing_local_review() {
    let ([mut alice, mut bob, _], pins) = group();
    alice.grants[0].active = true;
    bob.grants[0].active = true;
    bob.apply(&pins, &alice.paint(0, 1)).unwrap();
    let Surface::PixelBoard(board) = alice.workspace.launch(TOOL).unwrap() else {
        unreachable!()
    };
    board.paint(0, 2, 5).unwrap();
    // Only Alice was granted write access before suspension.
    let approvals = [Some(1), None, None];
    assert_eq!(
        alice
            .suspend()
            .unwrap()
            .resume(&pins, approvals, AppReview::Enabled)
            .err(),
        Some("inconsistent board")
    );
    assert_eq!(
        bob.suspend()
            .unwrap()
            .resume(&pins, approvals, AppReview::Declined)
            .err(),
        Some("local review required")
    );
}

#[test]
fn valid_sender_cannot_cross_room_or_instance_boundaries() {
    let ([mut alice, bob, carol], pins) = group();
    alice.grants[0].active = true;
    for (mut reader, index, expected) in [(bob, 8, "wrong room"), (carol, 40, "wrong instance")] {
        reader.grants[0].active = true;
        alice.paint(1, 2);
        let mut altered = alice.history.last().unwrap().1.clone();
        altered[index] ^= 1;
        let wire = alice.device.send(&mut alice.group, &altered);
        assert_eq!(reader.apply(&pins, &wire), Err(expected));
        assert_eq!(reader.board.pixel(1, 2), Some(0));
        assert_eq!(reader.session, Session::NeedsNewSession);
    }
}
