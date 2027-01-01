//! Host-owned controls for paired apps. A peer can offer a fingerprint, never
//! a definition, path, label, or command. Every view comes from a local app.
use super::{Action as ContactAction, *};
use crate::{
    peers::{
        PeerError,
        play::{Digest, Phase, Play, Ticket, Update},
    },
    plugins::peer::{App, GRAVITY_THREE, PIXEL_CANVAS, READY_LIGHTS, Role, SWITCHES, Session},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest as _, Sha256};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

#[derive(Clone, Copy)]
pub(in crate::ui) enum Action {
    Select(usize),
    Load,
    Start { digest: Digest, live: bool },
    Accept(Ticket),
    Stop(Option<Ticket>),
    Move(Option<Ticket>, u8),
}

fn key(app: &App) -> Digest {
    let id = app.identity();
    // Domain-separate the protocol version as well as the definition bytes.
    Sha256::digest(format!(
        "iarsee-play/1:{}:{}:{}",
        id.id, id.version, id.fingerprint
    ))
    .into()
}

type Sent = Result<(), PeerError>;
const BUILTINS: [&str; 4] = [GRAVITY_THREE, READY_LIGHTS, SWITCHES, PIXEL_CANVAS];

#[derive(Default)]
struct Match {
    wire: Play,
    player: Option<Session>,
    // A local two-player preview uses a second interpreter. There is no
    // transport in this mode, even if a contact connects later.
    preview: Option<Session>,
}

impl Match {
    fn launch(
        &mut self,
        app: &App,
        live: bool,
        send: impl FnOnce(Vec<u8>) -> Sent,
    ) -> Result<(), String> {
        if self.player.is_some() || self.wire.grant().is_some() {
            return Err("An app is already active.".into());
        }
        if live {
            self.wire.offer(key(app), send)?;
        } else {
            self.player = Some(app.start(Role::Host, "local").map_err(|e| e.to_string())?);
            self.preview = Some(app.start(Role::Guest, "local").map_err(|e| e.to_string())?);
        }
        Ok(())
    }

    fn accept(
        &mut self,
        ticket: Ticket,
        app: &App,
        send: impl FnOnce(Vec<u8>) -> Sent,
    ) -> Result<(), String> {
        self.wire.accept(ticket, key(app), send)?;
        self.player = Some(
            app.start(Role::Guest, &URL_SAFE_NO_PAD.encode(ticket))
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    fn play(
        &mut self,
        ticket: Option<Ticket>,
        action: u8,
        send: impl FnOnce(Vec<u8>) -> Sent,
    ) -> Result<(), String> {
        let player = self.player.as_mut().ok_or("No active app.")?;
        // Commit a local move only after the bounded transport accepts it.
        let mut next = player.clone();
        let bytes = next.act(action).map_err(|e| e.to_string())?;
        match (ticket, &mut self.preview) {
            (Some(t), None) => self.wire.send_input(t, bytes, send)?,
            (None, Some(other)) => {
                other.receive(&bytes).map_err(|e| e.to_string())?;
                std::mem::swap(&mut next, other);
            }
            _ => return Err("This round has ended.".into()),
        }
        *player = next;
        Ok(())
    }

    fn stop(&mut self, send: impl FnOnce(Vec<u8>) -> Sent) {
        if let Some(g) = self.wire.grant() {
            self.wire.end(g.ticket, send);
        }
        self.player = None;
        self.preview = None;
    }

    fn incoming(
        &mut self,
        bytes: &[u8],
        app: &App,
        mut send: impl FnMut(Vec<u8>) -> Sent,
    ) -> Result<Update, String> {
        let result = (|| {
            let update = self.wire.receive(bytes, &mut send)?;
            match &update {
                Update::Accepted => {
                    let grant = self
                        .wire
                        .grant()
                        .filter(|g| g.digest == key(app))
                        .ok_or("The selected app changed.")?;
                    self.player = Some(
                        app.start(Role::Host, &URL_SAFE_NO_PAD.encode(grant.ticket))
                            .map_err(|e| e.to_string())?,
                    );
                }
                Update::Input(data) => self
                    .player
                    .as_mut()
                    .ok_or("No active app.")?
                    .receive(data)
                    .map_err(|e| e.to_string())?,
                Update::Ended => self.player = None,
                _ => {}
            }
            Ok(update)
        })();
        if result.is_err() {
            self.stop(send);
        }
        result
    }
}

pub(super) struct Apps {
    choices: Vec<App>,
    selected: usize,
    game: Match,
    path: Entity<InputState>,
    loading: Option<Receiver<Result<App, String>>>,
}

impl Apps {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        Self {
            choices: BUILTINS
                .iter()
                .map(|s| App::from_bytes(s.as_bytes()).expect("bundled app definition"))
                .collect(),
            selected: 0,
            game: Match::default(),
            path: cx.new(|cx| InputState::new(window, cx)),
            loading: None,
        }
    }

    pub(super) fn reviewing(&self) -> bool {
        self.game
            .wire
            .grant()
            .is_some_and(|g| g.phase == Phase::Review)
    }

    pub(super) fn clear(&mut self) {
        self.game = Match::default();
        self.loading = None;
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Iarsee>) {
        self.path
            .update(cx, |s, cx| *s = InputState::new(window, cx));
        if self.game.preview.is_some() {
            self.clear();
        }
    }

    pub(super) fn poll(&mut self, service: &PeerService) -> Option<String> {
        if self.game.wire.expired().is_some() {
            self.game.stop(|b| service.send_app(b));
            return Some("App invitation expired.".into());
        }
        let result = self.loading.as_ref()?.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return None;
        }
        self.loading = None;
        let app = match result {
            Ok(Ok(a)) => a,
            Ok(Err(e)) => return Some(e),
            Err(_) => return Some("Could not load the definition.".into()),
        };
        if self.game.player.is_some()
            || self
                .game
                .wire
                .grant()
                .is_some_and(|g| g.digest != key(&app))
        {
            return Some("This definition does not match the invitation.".into());
        }
        self.choices.truncate(BUILTINS.len());
        self.choices.push(app);
        self.selected = BUILTINS.len();
        Some("Local definition loaded. Review it before starting.".into())
    }

    pub(super) fn receive(&mut self, bytes: &[u8], service: &PeerService) -> Option<String> {
        match self
            .game
            .incoming(bytes, &self.choices[self.selected], |b| service.send_app(b))
        {
            Ok(Update::Review) => {
                let g = self.game.wire.grant()?;
                if let Some(i) = self.choices.iter().position(|a| key(a) == g.digest) {
                    self.selected = i;
                }
                Some("App invitation received. Review it in Paired apps.".into())
            }
            Ok(Update::Accepted) => Some("Your contact accepted the app.".into()),
            Ok(Update::Ended) => {
                Some("Your contact closed the app or declined the invitation.".into())
            }
            Ok(Update::Ignore | Update::Input(_)) => None,
            Err(e) => Some(e),
        }
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        live: bool,
        service: &PeerService,
        window: &mut Window,
        cx: &mut Context<Iarsee>,
    ) -> Result<String, String> {
        let send = |b| service.send_app(b);
        let grant = self.game.wire.grant();
        let app = &self.choices[self.selected];
        let idle = self.game.player.is_none() && grant.is_none();
        match action {
            Action::Select(i) if idle && i < self.choices.len() => self.selected = i,
            Action::Load if self.loading.is_none() && (idle || self.reviewing()) => {
                let path = local_path(&self.path.read(cx).value())?;
                if !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                {
                    return Err("Choose a local .json definition.".into());
                }
                let (tx, rx) = sync_channel(1);
                std::thread::Builder::new()
                    .name("peer-definition".into())
                    .spawn(move || {
                        let _ = tx.send(App::load_selected(&path).map_err(|e| e.to_string()));
                    })
                    .map_err(|_| "Cannot start file reader.")?;
                self.loading = Some(rx);
                self.path.update(cx, |s, cx| s.set_value("", window, cx));
                return Ok("Reading a local definition…".into());
            }
            Action::Start {
                digest,
                live: approved_live,
            } if approved_live == live && idle && self.loading.is_none() && digest == key(app) => {
                self.game.launch(app, live, send)?;
            }
            Action::Accept(t) if live && self.reviewing() && self.loading.is_none() => {
                self.game.accept(t, app, send)?
            }
            Action::Stop(t) if t == grant.map(|g| g.ticket) => self.game.stop(send),
            Action::Move(t, i) if live == t.is_some() => self.game.play(t, i, send)?,
            _ => return Err("The app changed. Review it again.".into()),
        }
        Ok(String::new())
    }
}

fn choice(action: Action) -> Choice {
    Choice::Peer(ContactAction::App(action))
}

impl Iarsee {
    pub(super) fn peer_apps_panel(&self, live: bool, cx: &Context<Self>) -> Div {
        let state = &self.contacts.apps;
        let t = &self.ws.theme;
        let grant = state.game.wire.grant();
        let app = &state.choices[state.selected];
        let panel = col().gap_2().flex_none();
        let button = |label, action, primary| self.panel_action(label, choice(action), primary, cx);
        if let Some(player) = &state.game.player {
            let view = player.view();
            let ticket = grant.map(|g| g.ticket);
            let board = if app.is_canvas() {
                col().flex_none().gap(px(2.)).items_center().children(
                    view.lines.iter().enumerate().map(|(y, line)| {
                        row()
                            .flex_none()
                            .gap(px(2.))
                            .children(line.bytes().enumerate().map(|(x, cell)| {
                                let i = y * 8 + x;
                                let ink = match cell {
                                    b'X' => t.accent,
                                    b'O' => t.secondary,
                                    _ => t.raised,
                                };
                                let tile = div().size(px(19.)).bg(rgb(ink));
                                if view.buttons[i].enabled {
                                    tile.id(("peer-dot", i))
                                        .cursor_pointer()
                                        .hover(|s| s.border_1().border_color(rgb(0xffffff)))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.act(choice(Action::Move(ticket, i as u8)), w, cx)
                                        }))
                                        .into_any_element()
                                } else {
                                    tile.into_any_element()
                                }
                            }))
                    }),
                )
            } else {
                col()
                    .p_2()
                    .gap_1()
                    .flex_none()
                    .bg(rgb(t.bg))
                    .items_center()
                    .children(view.lines.into_iter().map(|line| {
                        if app.is_gravity() {
                            row()
                                .gap_1()
                                .flex_none()
                                .children(line.split_whitespace().map(|cell| {
                                    let (ink, piece) = match cell {
                                        "X" => (t.accent, "X"),
                                        "O" => (t.secondary, "O"),
                                        _ => (t.border, "·"),
                                    };
                                    row()
                                        .w(px(74.))
                                        .h(px(27.))
                                        .justify_center()
                                        .bg(rgb(t.raised))
                                        .child(self.display(piece, ink, 17.))
                                }))
                                .into_any_element()
                        } else {
                            div().flex_none().child(line).into_any_element()
                        }
                    }))
            };
            return panel
                .child(
                    row()
                        .justify_between()
                        .child(tag(view.title, t.accent).truncate())
                        .child(tag(view.status, t.secondary).flex_none()),
                )
                .child(board)
                .child(
                    row()
                        .justify_center()
                        .gap_1()
                        .flex_none()
                        .when(app.is_canvas(), |s| {
                            s.child(tag("HOST", t.accent))
                                .child(tag("GUEST", t.secondary))
                                .child(div().w(px(8.)))
                        })
                        .children(
                            view.buttons
                                .into_iter()
                                .skip(if app.is_canvas() { 64 } else { 0 })
                                .enumerate()
                                .map(|(i, b)| {
                                    let element =
                                        row().min_w(px(74.)).px_1().h(px(27.)).justify_center();
                                    if b.enabled {
                                        element
                                            .id(("paired-move", i))
                                            .cursor_pointer()
                                            .bg(rgb(t.accent))
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.act(
                                                    choice(Action::Move(ticket, b.action)),
                                                    w,
                                                    cx,
                                                )
                                            }))
                                            .child(tag(b.label, t.bg))
                                            .into_any_element()
                                    } else {
                                        element
                                            .bg(rgb(t.raised))
                                            .child(tag(b.label, t.muted))
                                            .into_any_element()
                                    }
                                }),
                        ),
                )
                .child(
                    row()
                        .gap_2()
                        .justify_between()
                        .child(self.panel_note(if live {
                            "Encrypted · shared with this contact"
                        } else {
                            "Offline preview · take turns on this device"
                        }))
                        .child(button(
                            if live { "End app" } else { "Close preview" },
                            Action::Stop(ticket),
                            false,
                        )),
                );
        }
        let identity = app.identity();
        let matches = grant.is_none_or(|g| g.digest == key(app));
        let panel=panel
            .child(tag(if live{"PAIRED APPS  /  VERIFIED CONTACT"}else{"PAIRED APPS  /  OFFLINE PREVIEW"},t.secondary))
            .when(grant.is_none(),|s|s.child(row().gap_1().flex_wrap().children(state.choices.iter().enumerate().map(|(i,a)|{
                self.tap(("peer-app",i),choice(Action::Select(i)),cx).px_2().py_1().bg(rgb(t.bg))
                    .child(tag(if i<BUILTINS.len() {a.title()} else {"Local JSON"}.to_owned(),if i==state.selected{t.accent}else{t.text}))
            }))))
            .when(matches,|s|s.child(col().gap_1().flex_none().bg(rgb(t.bg)).p_2()
                .child(tag(format!("{}  ·  v{}",app.title(),identity.version),t.accent).truncate())
                .child(self.panel_note(format!("{}  /  SHA-256  {}…",identity.id,&identity.fingerprint[..16])))
                .when(app.is_canvas(),|s|s.child(self.panel_note("Take turns painting one pixel. Click your own color to erase it, or pass.")))
                .when(app.is_gravity(),|s|s.child(self.panel_note("Host plays X, guest plays O. Drop three in a row in any direction.")))))
            .child(self.panel_note(if live{"Grant this round only: send button actions and receive your contact’s moves. No IRC, file or socket access."}else{"Try both roles here. For a live round, pair in /peers and approve the same app on both devices."}));
        let panel = if let Some(g) = grant {
            panel.when(!matches,|s|s.child(self.panel_note("No matching app. Select an independently obtained local definition or decline.")))
                .when(g.phase==Phase::Offered,|s|s.child(self.panel_note("Waiting up to 90 seconds for your contact to accept…")))
                .child(row().gap_2().child(button(if state.reviewing(){"Decline app"}else{"Cancel invite"},Action::Stop(Some(g.ticket)),false))
                    .when(matches && state.reviewing(),|s|s.child(button("Allow this round",Action::Accept(g.ticket),true))))
        } else {
            panel.child(row().child(button(
                if live {
                    "Allow and invite"
                } else {
                    "Try on this device"
                },
                Action::Start {
                    digest: key(app),
                    live,
                },
                true,
            )))
        };
        panel.when(grant.is_none() || !matches, |s| {
            s.child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(col().flex_1().min_w_0().child(self.panel_field(
                        "Local app · JSON",
                        Some("Full path"),
                        &state.path,
                    )))
                    .child(button("Load", Action::Load, false)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    async fn packet(events: &mut PeerEvents) -> Vec<u8> {
        match crate::peers::next_event(events).await {
            PeerEvent::App(bytes) => bytes,
            _ => panic!("Expected an encrypted app frame"),
        }
    }

    #[tokio::test]
    async fn loopback_decline_then_play_and_revoke_invalid_action() {
        let ((host, mut a), (guest, mut b), _relay) = crate::peers::paired_contacts().await;
        let send_a = |msg| host.send_app(msg);
        let send_b = |msg| guest.send_app(msg);
        let (mut x, mut y) = (Match::default(), Match::default());
        let app = App::from_bytes(SWITCHES.as_bytes()).unwrap();
        let changed = App::from_bytes(
            SWITCHES
                .replace("\"version\": 1", "\"version\": 2")
                .as_bytes(),
        )
        .unwrap();
        x.launch(&app, true, send_a).unwrap();
        assert_eq!(
            y.incoming(&packet(&mut b).await, &changed, send_b).unwrap(),
            Update::Review
        );
        let old = y.wire.grant().unwrap().ticket;
        assert!(y.accept(old, &changed, send_b).is_err());
        y.stop(send_b);
        assert_eq!(
            x.incoming(&packet(&mut a).await, &app, send_a).unwrap(),
            Update::Ended
        );
        assert!(x.player.is_none());

        x.launch(&app, true, send_a).unwrap();
        y.incoming(&packet(&mut b).await, &app, send_b).unwrap();
        let ticket = y.wire.grant().unwrap().ticket;
        assert_ne!(old, ticket);
        y.accept(ticket, &app, send_b).unwrap();
        x.incoming(&packet(&mut a).await, &app, send_a).unwrap();
        assert!(y.play(Some(ticket), 0, send_b).is_err());
        x.play(Some(ticket), 0, send_a).unwrap();
        let first = packet(&mut b).await;
        y.incoming(&first, &app, send_b).unwrap();
        assert_eq!(
            x.player.as_ref().unwrap().view().lines,
            y.player.as_ref().unwrap().view().lines
        );
        host.send_app(first).unwrap();
        assert!(y.incoming(&packet(&mut b).await, &app, send_b).is_err());
        x.incoming(&packet(&mut a).await, &app, send_a).unwrap();
        assert!(x.player.is_none() && y.player.is_none());
        guest.send_chat("still connected".into()).unwrap();
        assert!(
            matches!(crate::peers::next_event(&mut a).await,PeerEvent::ChatReceived{text} if text=="still connected")
        );
        host.end().unwrap();
        assert!(matches!(
            crate::peers::next_event(&mut a).await,
            PeerEvent::Ended { .. }
        ));
        assert!(host.send_app(vec![1]).is_err());
    }

    #[test]
    fn two_clients_require_consent_then_play_and_revoke() {
        let (mut a, mut b) = (Match::default(), Match::default());
        let app = App::from_bytes(GRAVITY_THREE.as_bytes()).unwrap();
        let other = App::from_bytes(READY_LIGHTS.as_bytes()).unwrap();
        let mut packet = vec![];
        a.launch(&app, true, |m| {
            packet = m;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            b.incoming(&packet, &app, |_| unreachable!()).unwrap(),
            Update::Review
        );
        let ticket = b.wire.grant().unwrap().ticket;
        assert!(b.accept(ticket, &other, |_| unreachable!()).is_err());
        assert!(a.player.is_none() && b.player.is_none());
        b.accept(ticket, &app, |m| {
            packet = m;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            a.incoming(&packet, &app, |_| unreachable!()).unwrap(),
            Update::Accepted
        );
        let before = a.player.as_ref().unwrap().view();
        assert!(
            a.play(Some(ticket), 0, |_| Err(PeerError::Unavailable))
                .is_err()
        );
        assert_eq!(before, a.player.as_ref().unwrap().view());
        for i in 0..5 {
            let (local, remote) = if i % 2 == 0 {
                (&mut a, &mut b)
            } else {
                (&mut b, &mut a)
            };
            local
                .play(Some(ticket), i % 2, |m| {
                    packet = m;
                    Ok(())
                })
                .unwrap();
            remote.incoming(&packet, &app, |_| unreachable!()).unwrap();
        }
        for player in [&a, &b] {
            assert_eq!(player.player.as_ref().unwrap().view().status, "Host wins!");
        }
        a.stop(|m| {
            packet = m;
            Ok(())
        });
        b.incoming(&packet, &app, |_| unreachable!()).unwrap();
        assert!(a.player.is_none() && b.player.is_none());
        assert!(b.play(Some(ticket), 0, |_| unreachable!()).is_err());
    }

    #[test]
    fn preview_plays_both_roles_without_sending_anything() {
        let mut demo = Match::default();
        let app = App::from_bytes(SWITCHES.as_bytes()).unwrap();
        demo.launch(&app, false, |_| unreachable!()).unwrap();
        for action in [0, 1] {
            demo.play(None, action, |_| unreachable!()).unwrap();
        }
        assert_eq!(demo.player.as_ref().unwrap().view().status, "Finished");
        assert!(demo.wire.grant().is_none());
    }
}
