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
}

pub(super) type Gate = Arc<[AtomicU64; 2]>;
pub(super) enum Command {
    Text(u64, String),
    Allow(Panel, bool, u64),
    Edit(Panel, [u8; 16], sdk::Action),
}

impl Service {
    pub fn allow(&mut self, panel: Panel, enable: bool) -> Result<(), String> {
        let session = self.session.as_mut().filter(|s| s.connected).ok_or(LOST)?;
        let slot = panel as usize;
        let permit = session.commands.try_reserve().map_err(|_| BUSY)?;
        // Invalidate queued edits before the worker sees a revoke.
        let serial = session.gate[slot].fetch_add(1, Ordering::AcqRel) + 1;
        session.displayed[slot] = None;
        permit.send(Command::Allow(panel, enable, serial));
        Ok(())
    }
    pub fn paint(&mut self, x: u8, y: u8, color: u8) -> Result<(), String> {
        self.edit(Panel::Board, sdk::Action::Pixel { x, y, color })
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
    fn consent(&mut self, side: usize, enable: bool, room: [u8; 32]) {
        self.serial[side] += 1;
        self.allowed[side] = enable;
        if !enable {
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
            Command::Text(..) => unreachable!(),
            Command::Allow(panel, enable, serial) => {
                let slot = &mut self.slots[panel as usize];
                if serial != slot.serial[self.local] + 1 {
                    return Err(INVALID);
                }
                slot.consent(self.local, enable, self.room);
                (slot.key, [0; 16], vec![u8::from(enable)])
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
            let enable = match op.data.as_slice() {
                [0] => false,
                [1] => true,
                _ => return Err(INVALID),
            };
            if enable && slot.allowed[peer] {
                return Err(INVALID);
            }
            slot.consent(peer, enable, self.room);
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
            board_allowed: board.allowed[self.local],
            list_allowed: list.allowed[self.local],
            instances: [board.instance(), list.instance()],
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
