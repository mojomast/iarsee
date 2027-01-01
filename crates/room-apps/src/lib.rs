//! Data-only, bounded room applications. See README for the host security contract.
#![forbid(unsafe_code)]

/// Wire protocol version. The host must reject unknown versions before applying.
pub const VERSION: u8 = 1;
pub const BOARD_SIDE: usize = 16;
pub const PALETTE_SIZE: u8 = 16;
pub const CHECKLIST_SIZE: usize = 32;
pub const LABEL_BYTES: usize = 64;

/// Opaque identifiers assigned and authenticated by the host, not by app data.
pub type Id = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Package { PixelBoard, Checklist }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub room: Id,
    pub instance: Id,
    pub package: Package,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability { Write }

/// A host-owned, current authorization decision. Never accept this from the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    pub scope: Scope,
    pub actor: Id,
    pub capability: Capability,
    /// Host-managed generation; change on every revocation or regrant.
    pub generation: u64,
    pub active: bool,
}

/// Stamps sort by counter, actor, then value. Counters are logical, not time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp { pub counter: u64, pub actor: Id }

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    Pixel { x: u8, y: u8, color: u8 },
    /// Each fixed slot is an independent LWW register; an empty label clears it.
    Item { slot: u8, label: String, done: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub version: u8,
    pub scope: Scope,
    pub generation: u64,
    pub stamp: Stamp,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Version, Scope, Unauthorized, StaleGrant, InvalidAction,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Register<T> { stamp: Stamp, value: T }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomApp {
    scope: Scope,
    pixels: Vec<Option<Register<u8>>>,
    items: Vec<Option<Register<(String, bool)>>>,
}

impl RoomApp {
    pub fn new(scope: Scope) -> Self {
        Self { scope, pixels: vec![None; BOARD_SIDE * BOARD_SIDE], items: vec![None; CHECKLIST_SIZE] }
    }

    pub fn scope(&self) -> Scope { self.scope }

    /// Revalidate the current host grant on *every* application, including retries
    /// and deferred responses. `authenticated_actor` comes from the secure host.
    pub fn apply(&mut self, event: &Event, authenticated_actor: Id, current: &Grant) -> Result<(), Error> {
        if event.version != VERSION { return Err(Error::Version); }
        if event.scope != self.scope || current.scope != self.scope { return Err(Error::Scope); }
        if !current.active || current.capability != Capability::Write ||
            current.actor != authenticated_actor || event.stamp.actor != authenticated_actor {
            return Err(Error::Unauthorized);
        }
        if event.generation != current.generation { return Err(Error::StaleGrant); }
        if event.stamp.counter == 0 { return Err(Error::InvalidAction); }
        match &event.action {
            Action::Pixel { x, y, color } if self.scope.package == Package::PixelBoard &&
                (*x as usize) < BOARD_SIDE && (*y as usize) < BOARD_SIDE && *color < PALETTE_SIZE => {
                update(&mut self.pixels[*y as usize * BOARD_SIDE + *x as usize],
                    Register { stamp: event.stamp, value: *color });
            }
            Action::Item { slot, label, done } if self.scope.package == Package::Checklist &&
                (*slot as usize) < CHECKLIST_SIZE && label.len() <= LABEL_BYTES &&
                (!label.is_empty() || !done) => {
                update(&mut self.items[*slot as usize],
                    Register { stamp: event.stamp, value: (label.clone(), *done) });
            }
            _ => return Err(Error::InvalidAction),
        }
        Ok(())
    }

    /// Blank cells default to palette entry 0.
    pub fn pixel(&self, x: u8, y: u8) -> Option<u8> {
        if self.scope.package != Package::PixelBoard || x as usize >= BOARD_SIDE || y as usize >= BOARD_SIDE { return None; }
        Some(self.pixels[y as usize * BOARD_SIDE + x as usize].as_ref().map_or(0, |r| r.value))
    }

    pub fn item(&self, slot: u8) -> Option<(&str, bool)> {
        if self.scope.package != Package::Checklist { return None; }
        self.items.get(slot as usize)?.as_ref().and_then(|r| {
            if r.value.0.is_empty() { None } else { Some((r.value.0.as_str(), r.value.1)) }
        })
    }
}

fn update<T: Ord>(slot: &mut Option<Register<T>>, candidate: Register<T>) {
    if slot.as_ref().map_or(true, |old| candidate > *old) { *slot = Some(candidate); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope(package: Package) -> Scope { Scope { room: [1; 32], instance: [2; 32], package } }
    fn grant(s: Scope, actor: Id) -> Grant { Grant { scope: s, actor, capability: Capability::Write, generation: 1, active: true } }
    fn event(s: Scope, actor: Id, counter: u64, action: Action) -> Event {
        Event { version: VERSION, scope: s, generation: 1, stamp: Stamp { counter, actor }, action }
    }
    #[test]
    fn reordered_duplicate_and_equivocation_converge() {
        let s = scope(Package::PixelBoard);
        let a = [3; 32]; let b = [4; 32];
        let events = [
            event(s, a, 1, Action::Pixel { x: 1, y: 2, color: 4 }),
            event(s, b, 1, Action::Pixel { x: 1, y: 2, color: 5 }),
            event(s, b, 1, Action::Pixel { x: 1, y: 2, color: 6 }),
        ];
        let mut x = RoomApp::new(s); let mut y = x.clone();
        for i in [0, 1, 2, 1] { let e = &events[i]; x.apply(e, e.stamp.actor, &grant(s, e.stamp.actor)).unwrap(); }
        for i in [2, 1, 0, 2] { let e = &events[i]; y.apply(e, e.stamp.actor, &grant(s, e.stamp.actor)).unwrap(); }
        assert_eq!(x, y); assert_eq!(x.pixel(1, 2), Some(6));
    }
    #[test]
    fn grants_checked_on_every_action() {
        let s = scope(Package::Checklist); let a = [3; 32];
        let e = event(s, a, 1, Action::Item { slot: 0, label: "Milk".into(), done: false });
        let mut app = RoomApp::new(s); let mut g = grant(s, a);
        app.apply(&e, a, &g).unwrap();
        g.active = false; assert_eq!(app.apply(&e, a, &g), Err(Error::Unauthorized));
        g.active = true; g.generation += 1;
        assert_eq!(app.apply(&e, a, &g), Err(Error::StaleGrant));
        g.scope.instance = [9; 32]; assert_eq!(app.apply(&e, a, &g), Err(Error::Scope));
        assert_eq!(app.item(0), Some(("Milk", false)));
    }
    #[test]
    fn checklist_converges_and_rejects_invalid() {
        let s = scope(Package::Checklist); let a = [3; 32]; let b = [4; 32];
        let e = event(s, a, 1, Action::Item { slot: 31, label: "One".into(), done: false });
        let f = event(s, b, 2, Action::Item { slot: 31, label: "Two".into(), done: true });
        let mut x = RoomApp::new(s); let mut y = x.clone();
        for v in [&e, &f, &e] { x.apply(v, v.stamp.actor, &grant(s, v.stamp.actor)).unwrap(); }
        for v in [&f, &e] { y.apply(v, v.stamp.actor, &grant(s, v.stamp.actor)).unwrap(); }
        assert_eq!(x, y); assert_eq!(x.item(31), Some(("Two", true)));
        let bad = event(s, a, 4, Action::Item { slot: 32, label: "x".into(), done: false });
        assert_eq!(x.apply(&bad, a, &grant(s, a)), Err(Error::InvalidAction));
        let bad = event(s, a, 4, Action::Item { slot: 1, label: "x".repeat(65), done: false });
        assert_eq!(x.apply(&bad, a, &grant(s, a)), Err(Error::InvalidAction));
    }
}
