//! Built-in data-only packages. Each side has an independent grant serial.
//! The pair of serials and room define an instance, discarded on revocation.
use super::{BUSY, Event, Events, INVALID, LOST, Service};
use iarsee_room_apps as sdk;
use iarsee_room_core::{AppId, InstanceId, Operation, RoomId};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Board,
    List,
}

#[derive(Default)]
pub struct Snapshot {
    pub board: Option<[u8; 256]>,
    pub list: Option<Vec<Option<(String, bool)>>>,
    pub board_allowed: bool,
    pub list_allowed: bool,
    pub(super) instances: [Option<[u8; 16]>; 2],
    pub(super) confirmed: [u64; 2],
    pub(super) peer_revoked: [u64; 2],
    pending: [bool; 2],
}

impl Snapshot {
    /// Ephemeral identity for binding a local view to this exact bilateral
    /// sharing instance. Recheck against the latest snapshot on each render.
    /// This identifier grants no permission to read or edit an app.
    pub fn instance_id(&self, panel: Panel) -> Option<[u8; 16]> {
        self.instances[panel as usize]
    }

    /// A local change has not reached the worker yet. No grant, instance
    /// or data is exposed for this panel until its serial catches up.
    pub fn pending(&self, panel: Panel) -> bool {
        self.pending[panel as usize]
    }

    // Each app has its own consent stream. Never discard a peer revoke
    // because a local change in the other app is still in flight.
    pub(super) fn reconcile(&mut self, gate: &Gate, requested: &mut [bool; 2]) {
        for (i, allowed) in [&mut self.board_allowed, &mut self.list_allowed]
            .into_iter()
            .enumerate()
        {
            if self.confirmed[i] == gate[i].load(Ordering::Acquire) {
                requested[i] = *allowed;
            } else {
                self.pending[i] = true;
                *allowed = false;
                self.instances[i] = None;
            }
        }
        if self.pending(Panel::Board) {
            self.board = None;
        }
        if self.pending(Panel::List) {
            self.list = None;
        }
    }
}

// Each device creates rows in its own half of the index space. Both devices
// may edit any existing row. Reserve queued additions until the UI catches up.
pub(super) struct ChecklistSlots {
    parity: usize,
    instance: Option<[u8; 16]>,
    occupied: u32,
    reserved: u32,
}

impl ChecklistSlots {
    pub(super) fn new(creator: bool) -> Self {
        Self {
            parity: usize::from(!creator),
            instance: None,
            occupied: 0,
            reserved: 0,
        }
    }

    pub(super) fn observe(&mut self, snapshot: &Snapshot) {
        let instance = snapshot.instance_id(Panel::List);
        if instance != self.instance {
            self.reserved = 0;
            self.instance = instance;
        }
        self.occupied = snapshot
            .list
            .iter()
            .flatten()
            .enumerate()
            .fold(0, |bits, (i, row)| bits | (u32::from(row.is_some()) << i));
        self.reserved &= !self.occupied;
    }

    fn available(&self) -> Option<u8> {
        (self.parity..sdk::CHECKLIST_SIZE)
            .step_by(2)
            .find(|i| (self.occupied | self.reserved) & (1 << i) == 0)
            .map(|i| i as u8)
    }
}

pub(super) type Gate = Arc<[AtomicU64; 2]>;
pub(super) enum Command {
    Text(u64, String),
    Studio(Option<[u8; 16]>, Box<super::studio::Request>),
    Workspace(Operation),
    Allow(Panel, bool, u64, u64),
    Edit(Panel, [u8; 16], sdk::Action),
}

impl Service {
    pub fn allow(&mut self, panel: Panel, enable: bool) -> Result<(), String> {
        let session = self.session.as_mut().filter(|s| s.connected).ok_or(LOST)?;
        let slot = panel as usize;
        if session.requested[slot] == enable {
            return Ok(());
        }
        if enable && session.confirmed[slot] != session.gate[slot].load(Ordering::Acquire) {
            return Err(BUSY.into());
        }
        // A second approval must wait for the previous revoke's snapshot.
        // Thus a full data queue cannot consume the reserved cancellation slot.
        let permit = session.controls.try_reserve().map_err(|_| LOST)?;
        // Invalidate queued edits before the worker sees a revoke.
        let serial = session.gate[slot].fetch_add(1, Ordering::AcqRel) + 1;
        session.displayed[slot] = None;
        session.requested[slot] = enable;
        permit.send(Command::Allow(
            panel,
            enable,
            serial,
            session.peer_revoked[slot],
        ));
        Ok(())
    }
    pub fn paint(&mut self, x: u8, y: u8, color: u8) -> Result<(), String> {
        self.edit(Panel::Board, sdk::Action::Pixel { x, y, color })
    }
    pub fn add_item(&mut self, label: &str) -> Result<(), String> {
        if label.trim().is_empty() {
            return Err("Enter a checklist item.".into());
        }
        let slot = self
            .session
            .as_ref()
            .ok_or(LOST)?
            .checklist
            .available()
            .ok_or("All 16 of your checklist slots are in use. Remove one of your items first.")?;
        self.item(slot, label, false)?;
        self.session.as_mut().ok_or(LOST)?.checklist.reserved |= 1 << slot;
        Ok(())
    }
    pub fn item(&mut self, slot: u8, label: &str, done: bool) -> Result<(), String> {
        if label.len() > sdk::LABEL_BYTES {
            return Err("Item too long.".into());
        }
        self.edit(
            Panel::List,
            sdk::Action::Item {
                slot,
                label: label.into(),
                done,
            },
        )
    }
    fn edit(&mut self, panel: Panel, action: sdk::Action) -> Result<(), String> {
        let session = self.session.as_mut().filter(|s| s.connected).ok_or(LOST)?;
        let instance =
            session.displayed[panel as usize].ok_or("Both devices must allow this app.")?;
        sdk::encode_action(&action).map_err(|_| "Invalid app action.")?;
        session
            .commands
            .try_send(Command::Edit(panel, instance, action))
            .map_err(|_| BUSY.into())
    }
}

struct Slot {
    package: sdk::Package,
    key: AppId,
    serial: [u64; 2],
    revoked: [u64; 2],
    allowed: [bool; 2],
    clock: u64,
    model: Option<sdk::RoomApp>,
}
impl Slot {
    fn new(package: sdk::Package, name: &str) -> Self {
        Self {
            package,
            key: AppId(Sha256::digest(name.as_bytes()).into()),
            serial: [0; 2],
            revoked: [0; 2],
            allowed: [false; 2],
            clock: 0,
            model: None,
        }
    }
    fn instance(&self) -> Option<[u8; 16]> {
        self.model
            .as_ref()
            .map(|m| m.scope().instance[..16].try_into().unwrap())
    }
    fn consent(
        &mut self,
        side: usize,
        enable: bool,
        seen: u64,
        room: [u8; 32],
    ) -> Result<(), &'static str> {
        // The ordered stream counts each side independently. A revoke wins
        // against every approval issued before that revoke was observed.
        if seen > self.revoked[1 - side] || (enable && self.allowed[side]) {
            return Err(INVALID);
        }
        self.serial[side] += 1;
        self.allowed[side] = enable && seen == self.revoked[1 - side];
        if !enable {
            self.revoked[side] = self.serial[side];
            self.allowed = [false; 2];
        }
        self.clock = 0;
        self.model = self.allowed.iter().all(|v| *v).then(|| {
            let instance = Sha256::new()
                .chain_update(room)
                .chain_update(self.key.0)
                .chain_update(self.serial[0].to_be_bytes())
                .chain_update(self.serial[1].to_be_bytes())
                .finalize()
                .into();
            sdk::RoomApp::new(sdk::Scope {
                room,
                instance,
                package: self.package,
            })
        });
        Ok(())
    }
    fn apply(
        &mut self,
        side: usize,
        pin: [u8; 32],
        counter: u64,
        action: sdk::Action,
    ) -> Result<(), &'static str> {
        if counter == 0 || counter > self.clock + 1 || !self.allowed[side] {
            return Err(INVALID);
        }
        let app = self.model.as_mut().ok_or(INVALID)?;
        let scope = app.scope();
        let actor = Sha256::new()
            .chain_update(scope.instance)
            .chain_update(pin)
            .finalize()
            .into();
        let generation = self.serial[side];
        let grant = sdk::Grant {
            scope,
            actor,
            capability: sdk::Capability::Write,
            generation,
            active: true,
        };
        let event = sdk::Event {
            version: sdk::VERSION,
            scope,
            generation,
            stamp: sdk::Stamp { actor, counter },
            action,
        };
        app.apply(&event, actor, &grant).map_err(|_| INVALID)?;
        self.clock = self.clock.max(counter);
        Ok(())
    }
}
pub(super) struct Apps {
    pub(super) studio: super::studio::Studio,
    room: [u8; 32],
    slots: [Slot; 2],
    local: usize,
    mine: [u8; 32],
    peer: [u8; 32],
    gate: Gate,
}
impl Apps {
    pub(super) fn new(
        id: RoomId,
        mine: [u8; 32],
        peer: [u8; 32],
        creator: bool,
        gate: Gate,
    ) -> Self {
        Self {
            studio: super::studio::Studio::new(id, creator),
            room: Sha256::digest(id.0).into(),
            slots: [
                Slot::new(sdk::Package::PixelBoard, "iarsee.pixel-board/1"),
                Slot::new(sdk::Package::Checklist, "iarsee.checklist/1"),
            ],
            local: usize::from(!creator),
            mine,
            peer,
            gate,
        }
    }
    pub(super) fn local(&mut self, cmd: Command) -> Result<Option<Operation>, &'static str> {
        let (app, instance, data) = match cmd {
            Command::Text(..) | Command::Studio(..) | Command::Workspace(_) => unreachable!(),
            Command::Allow(panel, enable, serial, seen) => {
                let slot = &mut self.slots[panel as usize];
                if serial != slot.serial[self.local] + 1 {
                    return Err(INVALID);
                }
                slot.consent(self.local, enable, seen, self.room)?;
                let mut data = vec![2, u8::from(enable)];
                data.extend_from_slice(&seen.to_be_bytes());
                (slot.key, [0; 16], data)
            }
            Command::Edit(panel, id, action) => {
                let idx = panel as usize;
                let slot = &mut self.slots[idx];
                if self.gate[idx].load(Ordering::Acquire) != slot.serial[self.local]
                    || slot.instance() != Some(id)
                {
                    return Ok(None);
                }
                let counter = slot.clock + 1;
                let mut data = counter.to_be_bytes().to_vec();
                data.extend(sdk::encode_action(&action).map_err(|_| INVALID)?);
                slot.apply(self.local, self.mine, counter, action)?;
                (slot.key, id, data)
            }
        };
        Ok(Some(Operation {
            app,
            instance: InstanceId(instance),
            data,
        }))
    }
    pub(super) fn remote(&mut self, op: Operation) -> Result<(), &'static str> {
        let idx = self
            .slots
            .iter()
            .position(|s| s.key == op.app)
            .ok_or(INVALID)?;
        let slot = &mut self.slots[idx];
        let peer = 1 - self.local;
        if op.instance.0 == [0; 16] {
            let [2, flag @ 0..=1, rest @ ..] = op.data.as_slice() else {
                return Err(INVALID);
            };
            let seen = u64::from_be_bytes(rest.try_into().map_err(|_| INVALID)?);
            slot.consent(peer, *flag == 1, seen, self.room)?;
        } else if slot.instance() == Some(op.instance.0)
            && self.gate[idx].load(Ordering::Acquire) == slot.serial[self.local]
        {
            let (counter, bytes) = op.data.split_at_checked(8).ok_or(INVALID)?;
            slot.apply(
                peer,
                self.peer,
                u64::from_be_bytes(counter.try_into().unwrap()),
                sdk::decode_action(bytes).map_err(|_| INVALID)?,
            )?;
        }
        Ok(())
    }
    pub(super) fn notify(&self, events: &Events) -> Result<(), &'static str> {
        let [board, list] = &self.slots;
        let snapshot = Snapshot {
            pending: [false; 2],
            board_allowed: board.allowed[self.local],
            list_allowed: list.allowed[self.local],
            instances: [board.instance(), list.instance()],
            confirmed: self.slots.each_ref().map(|slot| slot.serial[self.local]),
            peer_revoked: self
                .slots
                .each_ref()
                .map(|slot| slot.revoked[1 - self.local]),
            board: board
                .model
                .as_ref()
                .map(|m| std::array::from_fn(|i| m.pixel((i % 16) as u8, (i / 16) as u8).unwrap())),
            list: list.model.as_ref().map(|m| {
                (0..32)
                    .map(|i| m.item(i).map(|(s, d)| (s.to_owned(), d)))
                    .collect()
            }),
        };
        events
            .try_send(Event::Apps(Box::new(snapshot)))
            .map_err(|_| super::LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_consent_redacts_only_its_own_panel_and_preserves_peer_revoke() {
        for stale in [Panel::Board, Panel::List] {
            let i = stale as usize;
            let gate = Gate::default();
            gate[i].store(2, Ordering::Release);
            let mut requested = [true; 2];
            let mut snapshot = Snapshot::default();
            snapshot.peer_revoked[1 - i] = 3;
            snapshot.instances[i] = Some([1; 16]);
            match stale {
                Panel::Board => {
                    snapshot.board_allowed = true;
                    snapshot.board = Some([1; 256]);
                }
                Panel::List => {
                    snapshot.list_allowed = true;
                    snapshot.list = Some(vec![Some(("stale".into(), false))]);
                }
            }
            snapshot.reconcile(&gate, &mut requested);
            assert!(snapshot.pending(stale));
            assert_eq!(snapshot.peer_revoked[1 - i], 3);
            assert!(requested[i] && !requested[1 - i]);
            assert_eq!(snapshot.instances, [None; 2]);
            assert!(!snapshot.board_allowed && !snapshot.list_allowed);
            assert!(snapshot.board.is_none() && snapshot.list.is_none());
        }
    }

    #[test]
    fn crossed_revoke_cancels_unobserved_approval_on_both_devices() {
        let mut a = Apps::new(RoomId([3; 16]), [1; 32], [2; 32], true, Gate::default());
        let mut b = Apps::new(RoomId([3; 16]), [2; 32], [1; 32], false, Gate::default());
        let allow = |enabled, serial, seen| Command::Allow(Panel::Board, enabled, serial, seen);
        b.remote(a.local(allow(true, 1, 0)).unwrap().unwrap())
            .unwrap();
        let revoke = a.local(allow(false, 2, 0)).unwrap().unwrap();
        let crossed = b.local(allow(true, 1, 0)).unwrap().unwrap();
        let stale = b.slots[0].instance().unwrap();
        a.remote(crossed).unwrap();
        b.remote(revoke).unwrap();
        for client in [&a, &b] {
            assert_eq!(client.slots[0].allowed, [false; 2]);
            assert!(client.slots[0].instance().is_none());
        }
        b.remote(a.local(allow(true, 3, 0)).unwrap().unwrap())
            .unwrap();
        assert!(b.slots[0].instance().is_none());
        a.remote(b.local(allow(true, 2, 2)).unwrap().unwrap())
            .unwrap();
        assert_eq!(a.slots[0].instance(), b.slots[0].instance());
        assert_ne!(a.slots[0].instance().unwrap(), stale);
        b.gate[0].store(2, Ordering::Release);
        let edit = Command::Edit(
            Panel::Board,
            stale,
            sdk::Action::Pixel {
                x: 1,
                y: 2,
                color: 3,
            },
        );
        assert!(b.local(edit).unwrap().is_none());
    }
}
