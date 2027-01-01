use iarsee_room_apps::*;

fn main() {
    let scope = Scope { room: [1; 32], instance: [2; 32], package: Package::PixelBoard };
    let actor = [3; 32]; // In production the host supplies a scoped pseudonym.
    let grant = Grant { scope, actor, capability: Capability::Write, generation: 1, active: true };
    let event = Event { version: VERSION, scope, generation: 1,
        stamp: Stamp { counter: 1, actor }, action: Action::Pixel { x: 5, y: 6, color: 7 } };
    let mut alice = RoomApp::new(scope);
    let mut bob = RoomApp::new(scope);
    alice.apply(&event, actor, &grant).unwrap();
    bob.apply(&event, actor, &grant).unwrap();
    bob.apply(&event, actor, &grant).unwrap();
    assert_eq!(alice, bob);
    println!("Converged: pixel (5,6) = {:?}", bob.pixel(5, 6));
}
