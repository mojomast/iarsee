//! Check the portable SDK against the native codec without coupling the
//! independently packaged SDK to a sibling source tree.
#![cfg(not(target_family = "wasm"))]

use iarsee_room_apps as room;
use iarsee_sdk::shared::{
    Delivery, Error, Grant, Participant, Permission, Replica, Scope, SharedApp, VERSION,
    checklist::{CHECKLIST_SIZE, Checklist, Item, LABEL_BYTES},
    pixel_board::{BOARD_SIDE, PALETTE_SIZE, Pixel, PixelBoard},
};

fn writer<A: SharedApp>(id: u8) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [2; 32],
                package: A::PACKAGE,
            },
            pseudonym: [id; 32],
        },
        generation: 1,
        permission: Permission::Write,
    }
}

#[test]
fn pixel_field_ranges_match_room_codec() {
    assert_eq!(
        (BOARD_SIDE, PALETTE_SIZE),
        (room::BOARD_SIDE, room::PALETTE_SIZE)
    );
    let board = Replica::<PixelBoard>::open(VERSION, writer::<PixelBoard>(3), 0).unwrap();
    for n in 0..=u8::MAX {
        for (x, y, color) in [(n, 15, 15), (15, n, 15), (15, 15, n)] {
            let accepted = room::encode_action(&room::Action::Pixel { x, y, color }).is_ok();
            assert_eq!(board.propose(Pixel { x, y, color }).is_ok(), accepted);
        }
    }
}

#[test]
fn checklist_slots_byte_limits_and_control_characters_match_room_codec() {
    assert_eq!(
        (CHECKLIST_SIZE, LABEL_BYTES),
        (room::CHECKLIST_SIZE, room::LABEL_BYTES)
    );
    let list = Replica::<Checklist>::open(VERSION, writer::<Checklist>(3), 0).unwrap();
    let compare = |slot, label: &str, done| {
        let item = Item {
            slot,
            label: label.into(),
            done,
        };
        let action = room::Action::Item {
            slot,
            label: label.into(),
            done,
        };
        assert_eq!(
            list.propose(item).is_ok(),
            room::encode_action(&action).is_ok(),
            "{action:?}"
        );
    };
    for slot in 0..=u8::MAX {
        compare(slot, "x", false);
    }
    for done in [false, true] {
        compare(31, "", done);
        compare(31, &"é".repeat(32), done);
        compare(31, &format!("{}x", "é".repeat(32)), done);
        for code in (0..=0x9f)
            .chain([0x61b, 0x61c, 0x61d])
            .chain(0x200d..=0x200f)
            .chain(0x2029..=0x202f)
            .chain(0x2065..=0x2070)
        {
            compare(31, &format!("a{}b", char::from_u32(code).unwrap()), done);
        }
    }
}

fn reference(package: room::Package) -> room::RoomApp {
    room::RoomApp::new(room::Scope {
        room: [1; 32],
        instance: [2; 32],
        package,
    })
}

// Use the SDK's host revision as a strictly increasing room-apps stamp.
fn apply<A: SharedApp>(
    sdk: &mut Replica<A>,
    model: &mut room::RoomApp,
    grant: Grant,
    op: A::Operation,
    action: room::Action,
) {
    let revision = sdk.revision() + 1;
    let scope = model.scope();
    let actor = grant.participant.pseudonym;
    let generation = grant.generation;
    let current = room::Grant {
        scope,
        actor,
        generation,
        capability: room::Capability::Write,
        active: true,
    };
    let bytes = room::encode_action(&action).unwrap();
    let event = room::Event {
        version: room::VERSION,
        scope,
        generation,
        stamp: room::Stamp {
            counter: revision,
            actor,
        },
        action: room::decode_action(&bytes).unwrap(),
    };
    model.apply(&event, actor, &current).unwrap();
    let effect = Replica::<A>::open(VERSION, grant, 0)
        .unwrap()
        .propose(op)
        .unwrap();
    assert_eq!(
        sdk.receive(revision, &effect, grant.participant, grant),
        Ok(Delivery::Applied)
    );
    assert_eq!(
        sdk.receive(revision, &effect, grant.participant, grant),
        Ok(Delivery::Duplicate)
    );
}

#[test]
fn board_matches_room_state_after_conflicting_writes_and_reset() {
    let mut sdk = Replica::<PixelBoard>::open(VERSION, writer::<PixelBoard>(3), 0).unwrap();
    let mut model = reference(room::Package::PixelBoard);
    for (id, x, y, color) in [(3, 15, 2, 15), (4, 15, 2, 5), (4, 2, 15, 6), (3, 15, 2, 0)] {
        apply(
            &mut sdk,
            &mut model,
            writer::<PixelBoard>(id),
            Pixel { x, y, color },
            room::Action::Pixel { x, y, color },
        );
        for y in 0..=16 {
            for x in 0..=16 {
                assert_eq!(sdk.state().unwrap().pixel(x, y), model.pixel(x, y));
            }
        }
    }
}

#[test]
fn checklist_matches_room_state_through_replace_check_and_clear() {
    let mut sdk = Replica::<Checklist>::open(VERSION, writer::<Checklist>(3), 0).unwrap();
    let mut model = reference(room::Package::Checklist);
    for (id, slot, label, done) in [
        (3, 31, "One", false),
        (4, 0, "Two", true),
        (4, 31, "Café", false),
        (3, 31, "Café", true),
        (3, 31, "", false),
    ] {
        apply(
            &mut sdk,
            &mut model,
            writer::<Checklist>(id),
            Item {
                slot,
                label: label.into(),
                done,
            },
            room::Action::Item {
                slot,
                label: label.into(),
                done,
            },
        );
        for slot in 0..=32 {
            assert_eq!(sdk.state().unwrap().item(slot), model.item(slot));
        }
    }
    assert_eq!(
        sdk.propose(Item {
            slot: 0,
            label: "".into(),
            done: true
        }),
        Err(Error::InvalidOperation)
    );
}
