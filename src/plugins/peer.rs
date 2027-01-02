//! Deterministic, capability-free paired apps. Approval and transport belong to the host.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fmt, fs, fs::File, io::Read, path::Path};

pub const MAX_DEFINITION_BYTES: usize = 4096;
pub const MAX_EVENT_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub &'static str);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    Guest,
}
impl Role {
    pub fn other(self) -> Self {
        match self {
            Self::Host => Self::Guest,
            Self::Guest => Self::Host,
        }
    }
    fn index(self) -> usize {
        if self == Self::Host { 0 } else { 1 }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    GravityThree,
    ReadyLights,
    StateMachine,
    PixelCanvas,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    lines: Vec<String>,
    terminal: bool,
    choices: Vec<Choice>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    label: String,
    next: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    format: u8,
    id: String,
    version: u32,
    title: String,
    kind: Kind,
    #[serde(default)]
    states: Option<Vec<State>>,
}

/// Immutable, validated definition; fingerprint hashes the exact supplied bytes.
#[derive(Debug, Clone)]
pub struct App {
    definition: Definition,
    fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: String,
    pub version: u32,
    pub fingerprint: String,
}

pub const GRAVITY_THREE: &str = include_str!("../../demos/ready-board/gravity.json");
pub const READY_LIGHTS: &str = include_str!("../../demos/ready-board/ready.json");
pub const SWITCHES: &str = include_str!("../../demos/ready-board/switches.json");
pub const PIXEL_CANVAS: &str = include_str!("../../demos/ready-board/pixel.json");

fn printable(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

impl App {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_DEFINITION_BYTES {
            return Err(Error("definition too large"));
        }
        let definition: Definition =
            serde_json::from_slice(bytes).map_err(|_| Error("invalid definition"))?;
        if definition.format != 1
            || definition.version == 0
            || definition.id.is_empty()
            || definition.id.len() > 48
            || !definition
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || definition.title.is_empty()
            || definition.title.len() > 64
            || definition
                .title
                .chars()
                .any(|c| c.is_control() || !c.is_ascii())
        {
            return Err(Error("invalid definition fields"));
        }
        match (&definition.kind, &definition.states) {
            (Kind::StateMachine, Some(states)) if !states.is_empty() && states.len() <= 32 => {
                for state in states {
                    if state.lines.is_empty()
                        || state.lines.len() > 4
                        || state.lines.iter().any(|line| !printable(line, 48))
                        || (state.terminal && !state.choices.is_empty())
                        || (!state.terminal && !(1..=4).contains(&state.choices.len()))
                        || state.choices.iter().any(|choice| {
                            !printable(&choice.label, 12) || choice.next as usize >= states.len()
                        })
                    {
                        return Err(Error("invalid state machine"));
                    }
                }
            }
            (Kind::GravityThree | Kind::ReadyLights | Kind::PixelCanvas, None) => {}
            _ => return Err(Error("invalid state machine")),
        }
        let digest = Sha256::digest(bytes);
        let fingerprint = digest.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            definition,
            fingerprint,
        })
    }

    /// Call only for a path explicitly selected by the user, never from peer input.
    pub fn load_selected(path: &Path) -> Result<Self, Error> {
        let metadata =
            fs::symlink_metadata(path).map_err(|_| Error("cannot inspect definition"))?;
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return Err(Error("definition is not a regular non-symlink file"));
        }
        let file = File::open(path).map_err(|_| Error("cannot open definition"))?;
        if !file
            .metadata()
            .map_err(|_| Error("cannot inspect definition"))?
            .is_file()
        {
            return Err(Error("definition is not a regular file"));
        }
        let mut bytes = Vec::new();
        file.take((MAX_DEFINITION_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Error("cannot read definition"))?;
        Self::from_bytes(&bytes)
    }

    pub fn identity(&self) -> Identity {
        Identity {
            id: self.definition.id.clone(),
            version: self.definition.version,
            fingerprint: self.fingerprint.clone(),
        }
    }

    pub fn title(&self) -> &str {
        &self.definition.title
    }

    pub fn is_gravity(&self) -> bool {
        matches!(self.definition.kind, Kind::GravityThree)
    }

    pub fn is_canvas(&self) -> bool {
        matches!(self.definition.kind, Kind::PixelCanvas)
    }

    /// Construct only after both peers approve the identity and a fresh shared match ID.
    pub fn start(&self, local: Role, match_id: &str) -> Result<Session, Error> {
        if match_id.is_empty()
            || match_id.len() > 64
            || !match_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error("invalid match id"));
        }
        Ok(Session {
            app: self.clone(),
            local,
            match_id: match_id.into(),
            sequence: 0,
            turn: Role::Host,
            board: [[None; 4]; 4],
            ready: [false; 2],
            winner: None,
            state: 0,
            canvas: [[None; 8]; 8],
            canvas_finished: false,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub action: u8,
    pub enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub title: String,
    pub status: String,
    pub lines: Vec<String>,
    pub buttons: Vec<Button>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    match_id: String,
    sequence: u8,
    action: u8,
}

/// A single match. Events are ordered and authenticated by the surrounding transport.
#[derive(Debug, Clone)]
pub struct Session {
    app: App,
    local: Role,
    match_id: String,
    sequence: u8,
    turn: Role,
    board: [[Option<Role>; 4]; 4],
    ready: [bool; 2],
    winner: Option<Role>,
    state: usize,
    canvas: [[Option<Role>; 8]; 8],
    canvas_finished: bool,
}
impl Session {
    pub fn view(&self) -> View {
        let done = self.done();
        let status = if let Some(winner) = self.winner {
            format!("{winner:?} wins!")
        } else if self.sequence == u8::MAX {
            "Move limit reached".into()
        } else if done {
            match self.app.definition.kind {
                Kind::GravityThree => "Draw".into(),
                Kind::ReadyLights => "Both ready!".into(),
                Kind::StateMachine => "Finished".into(),
                Kind::PixelCanvas => "Finished".into(),
            }
        } else {
            format!(
                "{:?}'s turn{}",
                self.turn,
                if self.turn == self.local {
                    " (you)"
                } else {
                    ""
                }
            )
        };
        let (lines, buttons) = match self.app.definition.kind {
            Kind::GravityThree => {
                let lines = self
                    .board
                    .iter()
                    .rev()
                    .map(|row| {
                        row.iter()
                            .map(|cell| match cell {
                                None => '.',
                                Some(Role::Host) => 'X',
                                Some(Role::Guest) => 'O',
                            })
                            .map(|c| c.to_string())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect();
                let buttons = (0..4)
                    .map(|i| Button {
                        label: format!("Drop {}", i + 1),
                        action: i,
                        enabled: !done
                            && self.turn == self.local
                            && self.board[3][i as usize].is_none(),
                    })
                    .collect();
                (lines, buttons)
            }
            Kind::ReadyLights => {
                let lines = vec![
                    format!("Host: {}", if self.ready[0] { "ready" } else { "waiting" }),
                    format!("Guest: {}", if self.ready[1] { "ready" } else { "waiting" }),
                ];
                let buttons = vec![Button {
                    label: "Ready".into(),
                    action: 0,
                    enabled: !done && self.turn == self.local,
                }];
                (lines, buttons)
            }
            Kind::StateMachine => {
                let state = &self
                    .app
                    .definition
                    .states
                    .as_ref()
                    .expect("validated states")[self.state];
                let buttons = state
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(i, choice)| Button {
                        label: choice.label.clone(),
                        action: i as u8,
                        enabled: !done && self.turn == self.local,
                    })
                    .collect();
                (state.lines.clone(), buttons)
            }
            Kind::PixelCanvas => {
                let lines = self
                    .canvas
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|cell| match cell {
                                None => '.',
                                Some(Role::Host) => 'X',
                                Some(Role::Guest) => 'O',
                            })
                            .collect()
                    })
                    .collect();
                let mut buttons: Vec<Button> = (0..64u8)
                    .map(|action| {
                        let cell = self.canvas[(action / 8) as usize][(action % 8) as usize];
                        Button {
                            label: (action + 1).to_string(),
                            action,
                            enabled: !done
                                && self.turn == self.local
                                && (cell.is_none() || cell == Some(self.local)),
                        }
                    })
                    .collect();
                for (action, label) in [(64, "Pass"), (65, "Finish")] {
                    buttons.push(Button {
                        label: label.into(),
                        action,
                        enabled: !done && self.turn == self.local,
                    });
                }
                (lines, buttons)
            }
        };
        View {
            title: self.app.definition.title.clone(),
            status,
            lines,
            buttons,
        }
    }

    /// Applies the local move and returns its bounded serialized event. Send reliably in order.
    pub fn act(&mut self, action: u8) -> Result<Vec<u8>, Error> {
        let event = Event {
            match_id: self.match_id.clone(),
            sequence: self.sequence,
            action,
        };
        let bytes = serde_json::to_vec(&event).map_err(|_| Error("cannot encode event"))?;
        if bytes.len() > MAX_EVENT_BYTES {
            return Err(Error("event too large"));
        }
        self.apply(self.local, action)?;
        Ok(bytes)
    }

    /// Invoke only for an authenticated event from the approved opposite participant.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > MAX_EVENT_BYTES {
            return Err(Error("event too large"));
        }
        let event: Event = serde_json::from_slice(bytes).map_err(|_| Error("invalid event"))?;
        if event.match_id != self.match_id || event.sequence != self.sequence {
            return Err(Error("wrong match or sequence"));
        }
        self.apply(self.local.other(), event.action)
    }

    fn done(&self) -> bool {
        if self.sequence == u8::MAX {
            return true;
        }
        match self.app.definition.kind {
            Kind::GravityThree => self.winner.is_some() || self.sequence == 16,
            Kind::ReadyLights => self.ready.iter().all(|v| *v),
            Kind::PixelCanvas => self.canvas_finished,
            Kind::StateMachine => {
                self.app
                    .definition
                    .states
                    .as_ref()
                    .expect("validated states")[self.state]
                    .terminal
            }
        }
    }

    fn apply(&mut self, actor: Role, action: u8) -> Result<(), Error> {
        if self.done() || actor != self.turn {
            return Err(Error("not this player's turn"));
        }
        match self.app.definition.kind {
            Kind::GravityThree => {
                let col = action as usize;
                if col >= 4 {
                    return Err(Error("invalid column"));
                }
                let row = (0..4)
                    .find(|&r| self.board[r][col].is_none())
                    .ok_or(Error("column full"))?;
                self.board[row][col] = Some(actor);
                for (dr, dc) in [(0, 1), (1, 0), (1, 1), (1, -1)] {
                    for r in 0..4_i32 {
                        for c in 0..4_i32 {
                            if (0..3).all(|n| {
                                let y = r + n * dr;
                                let x = c + n * dc;
                                (0..4).contains(&y)
                                    && (0..4).contains(&x)
                                    && self.board[y as usize][x as usize] == Some(actor)
                            }) {
                                self.winner = Some(actor);
                            }
                        }
                    }
                }
            }
            Kind::ReadyLights => {
                if action != 0 || self.ready[actor.index()] {
                    return Err(Error("invalid ready action"));
                }
                self.ready[actor.index()] = true;
            }
            Kind::StateMachine => {
                let state = &self
                    .app
                    .definition
                    .states
                    .as_ref()
                    .expect("validated states")[self.state];
                self.state = state
                    .choices
                    .get(action as usize)
                    .ok_or(Error("invalid choice"))?
                    .next as usize;
            }
            Kind::PixelCanvas => match action {
                0..=63 => {
                    let cell = &mut self.canvas[(action / 8) as usize][(action % 8) as usize];
                    match *cell {
                        None => *cell = Some(actor),
                        Some(owner) if owner == actor => *cell = None,
                        Some(_) => return Err(Error("pixel belongs to other player")),
                    }
                }
                64 => {}
                65 => self.canvas_finished = true,
                _ => return Err(Error("invalid canvas action")),
            },
        }
        self.sequence += 1;
        self.turn = actor.other();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair(def: &str) -> (Session, Session) {
        let app = App::from_bytes(def.as_bytes()).unwrap();
        (
            app.start(Role::Host, "match-1").unwrap(),
            app.start(Role::Guest, "match-1").unwrap(),
        )
    }
    fn move_to(a: &mut Session, b: &mut Session, action: u8) {
        let event = a.act(action).unwrap();
        b.receive(&event).unwrap();
    }
    #[test]
    fn gravity_wins_and_rejects_replay() {
        let (mut host, mut guest) = pair(GRAVITY_THREE);
        let event = host.act(0).unwrap();
        guest.receive(&event).unwrap();
        assert!(guest.receive(&event).is_err());
        move_to(&mut guest, &mut host, 1);
        move_to(&mut host, &mut guest, 0);
        move_to(&mut guest, &mut host, 1);
        move_to(&mut host, &mut guest, 0);
        assert_eq!(host.view().status, "Host wins!");
        assert_eq!(host.view(), guest.view());
        assert!(guest.act(2).is_err());
    }
    #[test]
    fn ready_and_wrong_turn() {
        let (mut host, mut guest) = pair(READY_LIGHTS);
        assert!(guest.act(0).is_err());
        move_to(&mut host, &mut guest, 0);
        move_to(&mut guest, &mut host, 0);
        assert_eq!(host.view().status, "Both ready!");
        assert_eq!(host.view(), guest.view());
    }
    #[test]
    fn invalid_inputs_do_not_advance() {
        let (mut host, mut guest) = pair(GRAVITY_THREE);
        assert!(host.act(4).is_err());
        assert!(guest.receive(&vec![0; MAX_EVENT_BYTES + 1]).is_err());
        assert!(
            guest
                .receive(br#"{"match_id":"wrong","sequence":0,"action":0}"#)
                .is_err()
        );
        move_to(&mut host, &mut guest, 0);
        assert!(App::from_bytes(&vec![0; MAX_DEFINITION_BYTES + 1]).is_err());
        assert!(
            App::from_bytes(
                br#"{"format":1,"id":"a","version":1,"title":"x","kind":"ready_lights","extra":1}"#
            )
            .is_err()
        );
        assert_ne!(
            App::from_bytes(READY_LIGHTS.as_bytes())
                .unwrap()
                .identity()
                .fingerprint,
            App::from_bytes(format!("{READY_LIGHTS} ").as_bytes())
                .unwrap()
                .identity()
                .fingerprint
        );
    }

    #[test]
    fn switches_play_and_reject_invalid_choices() {
        let app = App::from_bytes(SWITCHES.as_bytes()).unwrap();
        assert_eq!(app.title(), "Twin Switches");
        assert!(!app.is_gravity());
        assert!(
            App::from_bytes(GRAVITY_THREE.as_bytes())
                .unwrap()
                .is_gravity()
        );
        let (mut host, mut guest) = pair(SWITCHES);
        assert!(guest.act(0).is_err());
        assert!(host.act(2).is_err());
        move_to(&mut host, &mut guest, 0);
        assert_eq!(host.view().lines, guest.view().lines);
        assert!(
            guest
                .receive(br#"{"match_id":"match-1","sequence":1,"action":9}"#)
                .is_err()
        );
        move_to(&mut guest, &mut host, 1);
        assert_eq!(host.view().status, "Finished");
        assert!(host.act(0).is_err());
        assert!(host.view().buttons.is_empty());
    }

    #[test]
    fn state_machine_validation_and_view_bounds() {
        let definition: serde_json::Value = serde_json::from_str(SWITCHES).unwrap();
        for (path, value) in [
            ("/states/0/choices/0/next", serde_json::json!(32)),
            (
                "/states/0/choices/0/label",
                serde_json::json!("thirteen chars"),
            ),
            ("/states/0/lines/0", serde_json::json!("x".repeat(49))),
            ("/states/0/lines/0", serde_json::json!("bad\nline")),
            ("/states/0/choices", serde_json::json!([])),
            ("/states/3/terminal", serde_json::json!(false)),
        ] {
            let mut invalid = definition.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(
                App::from_bytes(&serde_json::to_vec(&invalid).unwrap()).is_err(),
                "{path}"
            );
        }
        for builtin in [GRAVITY_THREE, READY_LIGHTS, SWITCHES] {
            let (host, _) = pair(builtin);
            let view = host.view();
            assert!(view.lines.len() <= 4);
            assert!(view.lines.iter().all(|line| printable(line, 48)));
            assert!(
                view.buttons
                    .iter()
                    .all(|button| printable(&button.label, 12))
            );
        }
    }

    #[test]
    fn state_machine_cycles_stop_before_sequence_wrap() {
        let (mut host, mut guest) = pair(SWITCHES);
        for n in 0..255 {
            if n % 2 == 0 {
                move_to(&mut host, &mut guest, 0);
            } else {
                move_to(&mut guest, &mut host, 0);
            }
        }
        assert_eq!(host.view().status, "Move limit reached");
        assert!(guest.act(0).is_err());
        assert!(host.view().buttons.iter().all(|button| !button.enabled));
    }

    #[test]
    fn canvas_draw_erase_pass_finish_and_reject_invalid_moves() {
        let app = App::from_bytes(PIXEL_CANVAS.as_bytes()).unwrap();
        assert!(app.is_canvas());
        assert!(!app.is_gravity());
        assert!(!App::from_bytes(SWITCHES.as_bytes()).unwrap().is_canvas());
        let (mut host, mut guest) = pair(PIXEL_CANVAS);
        let view = host.view();
        assert_eq!(view.lines, vec!["........"; 8]);
        assert_eq!(view.buttons.len(), 66);
        for (i, button) in view.buttons[..64].iter().enumerate() {
            assert_eq!(button.action, i as u8);
            assert_eq!(button.label, (i + 1).to_string());
            assert!(button.enabled);
        }
        assert_eq!(
            (view.buttons[64].action, view.buttons[64].label.as_str()),
            (64, "Pass")
        );
        assert_eq!(
            (view.buttons[65].action, view.buttons[65].label.as_str()),
            (65, "Finish")
        );
        assert!(guest.act(0).is_err());
        assert!(host.act(66).is_err());
        move_to(&mut host, &mut guest, 0);
        assert!(!guest.view().buttons[0].enabled);
        assert!(guest.act(0).is_err());
        assert!(
            host.receive(br#"{"match_id":"match-1","sequence":1,"action":0}"#)
                .is_err()
        );
        move_to(&mut guest, &mut host, 63);
        assert_eq!(host.view().lines[0], "X.......");
        assert_eq!(host.view().lines[7], ".......O");
        assert!(!host.view().buttons[63].enabled);
        move_to(&mut host, &mut guest, 0);
        assert_eq!(guest.view().lines[0], "........");
        move_to(&mut guest, &mut host, 64);
        move_to(&mut host, &mut guest, 8);
        move_to(&mut guest, &mut host, 65);
        assert_eq!(host.view().lines, guest.view().lines);
        assert_eq!(host.view().lines[1], "X.......");
        assert_eq!(host.view().lines[7], ".......O");
        assert_eq!(host.view().status, "Finished");
        assert!(host.view().buttons.iter().all(|button| !button.enabled));
        assert!(guest.view().buttons.iter().all(|button| !button.enabled));
        assert!(host.act(64).is_err());
    }

    #[test]
    fn canvas_stops_at_move_limit() {
        let (mut host, mut guest) = pair(PIXEL_CANVAS);
        for n in 0..255 {
            if n % 2 == 0 {
                move_to(&mut host, &mut guest, 64);
            } else {
                move_to(&mut guest, &mut host, 64);
            }
        }
        assert_eq!(host.view().status, "Move limit reached");
        assert!(host.view().buttons.iter().all(|button| !button.enabled));
        assert!(guest.act(65).is_err());
    }
}
