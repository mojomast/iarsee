//! Single-process, synthetic Creative Studio. No files, network or saved grants.
#![forbid(unsafe_code)]

use iarsee_room_apps::{
    sprite::{
        Direction, PendingSprite, Provenance, SpriteBroker, SpriteViewer, TransferError,
        TransferGrant, ViewerScope,
    },
    Action, Capability, Event, Grant, Id, Package, RoomApp, Scope, Stamp, BOARD_SIDE, VERSION,
};
use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, Launcher, Panel, PixelBoard, Surface,
};
use std::io::{self, BufRead, Read, Write};

const HELP: &str = "Creative Studio | local 16x16 scratch board | no files or network
edit = enable local Pixel Board only; close = disable it and discard pending work
paint X Y COLOR (decimal 0..15) | row Y HEX (16 digits) | clear | show
offer = freeze and preview one sprite for this room's read-only Sprite Viewer
approve export | approve import | revoke export | revoke import | cancel
deliver = consume prepared snapshot | view = inspect last delivery | help | quit";
const BOARD: Panel = Panel::Application(Application::PixelBoard);
type Result<T> = std::result::Result<T, &'static str>;

fn fresh() -> Result<Id> {
    let mut id = [0; 32];
    getrandom::fill(&mut id).map_err(|_| "Randomness unavailable.")?;
    Ok(id)
}

fn board(launcher: &mut Launcher) -> Result<&mut PixelBoard> {
    match launcher.launch(BOARD) {
        Ok(Surface::PixelBoard(board)) => Ok(board),
        _ => Err("Use edit to enable the local Pixel Board first."),
    }
}

fn grid(pixel: impl Fn(usize, usize) -> u8) -> String {
    let mut text = String::from("              111111\n    0123456789012345");
    for y in 0..BOARD_SIDE {
        text.push_str(&format!("\n{y:2}  "));
        for x in 0..BOARD_SIDE {
            text.push(b".123456789ABCDEF"[pixel(x, y) as usize] as char);
        }
    }
    text
}

// A fresh, throwaway RoomApp instance per offer. Its local write grant only
// populates the broker's source model; it cannot authorize either transfer leg.
fn project(pixels: &PixelBoard, p: Provenance) -> Result<RoomApp> {
    let actor = p.producer;
    let grant = Grant {
        scope: p.source,
        actor,
        capability: Capability::Write,
        generation: 1,
        active: true,
    };
    let mut source = RoomApp::new(p.source);
    for y in 0..BOARD_SIDE {
        for x in 0..BOARD_SIDE {
            let color = pixels.pixel(x, y).ok_or("Incompatible board size.")?;
            let event = Event {
                version: VERSION,
                scope: grant.scope,
                generation: grant.generation,
                stamp: Stamp {
                    counter: (y * BOARD_SIDE + x + 1) as u64,
                    actor,
                },
                action: Action::Pixel {
                    x: x as u8,
                    y: y as u8,
                    color,
                },
            };
            source
                .apply(&event, actor, &grant)
                .map_err(|_| "Invalid local pixel.")?;
        }
    }
    Ok(source)
}

struct Offer {
    export: TransferGrant,
    import: TransferGrant,
    pending: Option<PendingSprite>,
}

impl Offer {
    fn new(room: Id, destination: ViewerScope, consumer: Id) -> Result<Self> {
        if room != destination.room {
            return Err("Viewer belongs to a different room.");
        }
        let provenance = Provenance {
            transfer: fresh()?,
            source: Scope {
                room,
                instance: fresh()?,
                package: Package::PixelBoard,
            },
            destination,
            producer: fresh()?,
            consumer,
        };
        let grant = |direction| TransferGrant {
            provenance,
            direction,
            generation: 0,
            active: false,
        };
        Ok(Self {
            export: grant(Direction::Export),
            import: grant(Direction::Import),
            pending: None,
        })
    }
}

// One private authorization domain per fresh launcher. The command loop
// serializes review, revocation and delivery. No command accepts IDs or grants.
struct Studio {
    room: Id,
    launcher: Launcher,
    broker: SpriteBroker,
    viewer: SpriteViewer,
    consumer: Id,
    offer: Option<Offer>,
}

impl Studio {
    fn new() -> Result<Self> {
        let room = fresh()?;
        Ok(Self {
            room,
            launcher: Launcher::new(&BundledTemplate::CreativeStudio.template())
                .map_err(|_| "Cannot start Creative Studio.")?,
            broker: SpriteBroker::new(),
            viewer: SpriteViewer::new(ViewerScope {
                room,
                instance: fresh()?,
            }),
            consumer: fresh()?,
            offer: None,
        })
    }

    fn decide(&mut self, side: &str, active: bool) -> Result<String> {
        let offer = self.offer.as_mut().ok_or("Preview an offer first.")?;
        let grant = match side {
            "export" => &mut offer.export,
            "import" => &mut offer.import,
            _ => return Err("Choose export or import."),
        };
        if grant.active == active {
            return Err("Decision unchanged.");
        }
        grant.generation = grant
            .generation
            .checked_add(1)
            .ok_or("Cancel this offer.")?;
        grant.active = active;
        if !active {
            return Ok(format!(
                "Revoked {side}. Any prepared snapshot is now invalid."
            ));
        }
        if offer.pending.is_some() {
            return Ok("Old snapshot remains stale. Cancel and make a new offer.".into());
        }
        if !(offer.export.active && offer.import.active) {
            return Ok(format!(
                "Approved {side} only. The other side must decide separately."
            ));
        }
        let provenance = offer.export.provenance;
        if provenance.source.room != self.room
            || provenance.destination != self.viewer.scope()
            || provenance.consumer != self.consumer
        {
            return Err("Offer belongs to a different session.");
        }
        let source = project(board(&mut self.launcher)?, provenance)?;
        offer.pending = Some(
            self.broker
                .prepare(&source, provenance, &offer.export, &offer.import)
                .map_err(|_| "Broker refused preparation. Cancel this offer.")?,
        );
        Ok("Both sides approved. Use deliver, revoke export, revoke import or cancel.".into())
    }

    fn deliver(&mut self) -> Result<String> {
        let offer = self.offer.take().ok_or("No offer.")?;
        let pending = offer
            .pending
            .ok_or("Unprepared offer discarded. Both approvals required.")?;
        board(&mut self.launcher)?;
        self.viewer
            .deliver(pending, &offer.export, &offer.import)
            .map_err(|e| match e {
                TransferError::Unauthorized => "Revoked. Snapshot discarded.",
                TransferError::StaleGrant => "Stale approval. Snapshot discarded.",
                TransferError::Scope => "Wrong viewer or room. Snapshot discarded.",
                _ => "Transfer refused. Snapshot discarded.",
            })?;
        self.view()
    }

    fn view(&self) -> Result<String> {
        self.viewer.provenance().ok_or("Viewer is empty.")?;
        let text = grid(|x, y| self.viewer.pixel(x as u8, y as u8).unwrap());
        Ok(format!("Sprite Viewer | read-only\n{text}"))
    }

    fn command(&mut self, line: &str) -> Result<String> {
        let words = line.split_ascii_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["help"] => return Ok(HELP.into()),
            ["edit"] | ["close"] => {
                let decision = if words[0] == "edit" {
                    AppReview::Enabled
                } else {
                    self.offer = None;
                    AppReview::Declined
                };
                self.launcher
                    .review(Application::PixelBoard, decision)
                    .map_err(|_| "No editor.")?;
                return Ok(format!("Pixel Board: {decision:?}"));
            }
            ["view"] => return self.view(),
            ["approve" | "revoke", side] => return self.decide(side, words[0] == "approve"),
            ["deliver"] => return self.deliver(),
            ["cancel"] => {
                self.offer = None;
                return Ok("Offer cleared.".into());
            }
            ["show"] => {}
            _ if self.offer.is_some() => return Err("Editor frozen. Deliver or cancel first."),
            ["offer"] => {
                board(&mut self.launcher)?;
                self.offer = Some(Offer::new(self.room, self.viewer.scope(), self.consumer)?);
            }
            ["clear"] => *board(&mut self.launcher)? = PixelBoard::default(),
            ["paint", x, y, color] => {
                board(&mut self.launcher)?
                    .paint(
                        coord(x)?,
                        coord(y)?,
                        color.parse().map_err(|_| "Invalid color.")?,
                    )
                    .ok_or("Color must be 0..15.")?;
            }
            ["row", y, digits] => {
                let y = coord(y)?;
                if digits.len() != BOARD_SIDE || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("Supply exactly 16 hex digits.");
                }
                let editor = board(&mut self.launcher)?;
                for (x, digit) in digits.chars().enumerate() {
                    editor
                        .paint(x, y, digit.to_digit(16).unwrap() as u8)
                        .unwrap();
                }
            }
            _ => return Err("Unknown command. Type help."),
        }
        let editor = board(&mut self.launcher)?;
        let text = grid(|x, y| editor.pixel(x, y).unwrap());
        let caption = if self.offer.is_some() {
            "Pixel Board -> local Sprite Viewer | replace one 256-pixel image\nSource: approve export | Destination: approve import | Either: cancel"
        } else {
            "Pixel Board | local editor"
        };
        Ok(format!("{caption}\n{text}"))
    }
}

fn coord(s: &str) -> Result<usize> {
    s.parse()
        .ok()
        .filter(|&v| v < BOARD_SIDE)
        .ok_or("Coordinate must be 0..15.")
}

fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut studio = Studio::new().map_err(io::Error::other)?;
    writeln!(output, "{HELP}")?;
    loop {
        write!(output, "> ")?;
        output.flush()?;
        let mut line = String::new();
        if input.by_ref().take(96).read_line(&mut line)? == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') {
            return Err(io::Error::other("Incomplete or oversized command."));
        }
        if line.trim() == "quit" {
            return Ok(());
        }
        match studio.command(&line) {
            Ok(text) => writeln!(output, "{text}")?,
            Err(error) => writeln!(output, "Blocked: {error}")?,
        }
    }
}

fn main() -> io::Result<()> {
    run(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Studio {
        let mut s = Studio::new().unwrap();
        s.command("edit").unwrap();
        s
    }

    fn prepare(s: &mut Studio) {
        for line in ["offer", "approve export", "approve import"] {
            s.command(line).unwrap();
        }
        assert!(s.offer.as_ref().unwrap().pending.is_some());
    }

    #[test]
    fn exact_palette_grid_round_trip_is_one_shot_and_independent_of_later_edits() {
        let mut s = editor();
        let template = s.launcher.export_json().unwrap();
        for y in 0..16 {
            s.command(&format!("row {y} 0123456789abcdef")).unwrap();
        }
        s.command("paint 0 15 11").unwrap();
        prepare(&mut s);
        assert!(s.view().is_err());
        let first = s.command("deliver").unwrap();
        assert!(first.contains("15  B123456789ABCDEF"));
        let p = s.viewer.provenance().unwrap();
        assert_ne!(p.producer, p.consumer);
        assert_ne!(p.source.instance, p.destination.instance);
        assert_eq!(p.source.room, s.room);
        for y in 0..16 {
            for x in 0..16 {
                let expected = if (x, y) == (0, 15) { 11 } else { x };
                assert_eq!(s.viewer.pixel(x, y), Some(expected));
            }
        }
        s.command("clear").unwrap();
        assert!(s.command("deliver").is_err());
        assert_eq!(s.command("view").unwrap(), first);
        prepare(&mut s);
        s.deliver().unwrap();
        assert_ne!(s.viewer.provenance().unwrap().transfer, p.transfer);
        assert_eq!(s.viewer.pixel(15, 15), Some(0));
        assert_eq!(s.launcher.export_json().unwrap(), template);
    }

    #[test]
    fn local_access_and_each_leg_are_independent_and_review_freezes_the_editor() {
        let mut s = Studio::new().unwrap();
        for line in ["offer", "paint 1 2 3", "approve export", "view"] {
            assert!(s.command(line).is_err());
        }
        s.command("edit").unwrap();
        for side in ["approve import", "approve export"] {
            s.command("offer").unwrap();
            s.command(side).unwrap();
            assert!(s.offer.as_ref().unwrap().pending.is_none());
            for line in [
                "clear",
                "paint 1 2 3",
                "row 0 123456789ABCDEF0",
                "offer",
                "deliver",
            ] {
                assert!(s.command(line).is_err());
            }
            assert!(s.view().is_err());
        }
        for cancel in ["cancel", "close"] {
            prepare(&mut s);
            s.command(cancel).unwrap();
            s.command("edit").unwrap();
            assert!(s.deliver().is_err());
            assert!(s.viewer.provenance().is_none());
        }
    }

    #[test]
    fn either_revocation_or_regrant_consumes_pending_and_preserves_previous_display() {
        let mut s = editor();
        prepare(&mut s);
        let original = s.deliver().unwrap();
        let p = s.viewer.provenance();
        s.command("paint 4 6 9").unwrap();
        for side in ["export", "import"] {
            for regrant in [false, true] {
                prepare(&mut s);
                s.command(&format!("revoke {side}")).unwrap();
                let expected = if regrant {
                    s.command(&format!("approve {side}")).unwrap();
                    "Stale approval. Snapshot discarded."
                } else {
                    "Revoked. Snapshot discarded."
                };
                assert_eq!(s.deliver().unwrap_err(), expected);
                assert!(s.offer.is_none());
                assert_eq!(s.view().unwrap(), original);
                assert_eq!(s.viewer.provenance(), p);
            }
        }
    }

    #[test]
    fn another_room_cannot_receive_an_offer_or_a_prepared_snapshot() {
        let mut a = editor();
        let mut b = editor();
        assert!(Offer::new(a.room, b.viewer.scope(), b.consumer).is_err());
        a.command("paint 15 15 8").unwrap();
        prepare(&mut a);
        b.offer = a.offer.take();
        assert_eq!(
            b.deliver().unwrap_err(),
            "Wrong viewer or room. Snapshot discarded."
        );
        assert!(b.viewer.provenance().is_none());
        assert_eq!(board(&mut b.launcher).unwrap().pixel(15, 15), Some(0));
        a.command("offer").unwrap();
        a.command("approve export").unwrap();
        b.offer = a.offer.take();
        assert!(b.command("approve import").is_err());
        assert!(b.deliver().is_err());
    }

    #[test]
    fn input_is_bounded_and_invalid_edits_are_atomic() {
        let mut s = editor();
        let before = s.command("show").unwrap();
        for line in [
            "paint 16 0 1",
            "paint 0 0 16",
            "row 4 123456789abcdefX",
            "row 0 1",
        ] {
            assert!(s.command(line).is_err());
            assert_eq!(s.command("show").unwrap(), before);
        }
        for input in [
            "approve import".to_owned(),
            format!("approve import{}\ndeliver\n", " ".repeat(96)),
        ] {
            let script = format!("edit\noffer\napprove export\n{input}");
            let mut out = Vec::new();
            assert!(run(script.as_bytes(), &mut out).is_err());
            assert!(!String::from_utf8(out)
                .unwrap()
                .contains("Both sides approved"));
        }
    }
}
