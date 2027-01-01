use iarsee_room_apps::*;

fn main() {
    let scope = Scope {
        room: [1; 32],
        instance: [2; 32],
        package: Package::PixelBoard,
    };
    // In production these are authenticated, scoped pseudonyms.
    let actors = [[3; 32], [4; 32], [5; 32]];
    let events: Vec<_> = actors
        .iter()
        .enumerate()
        .map(|(i, actor)| {
            let action = Action::Pixel {
                x: 5,
                y: 6,
                color: (i + 1) as u8,
            };
            let payload = encode_action(&action).unwrap();
            Event {
                version: VERSION,
                scope,
                generation: 1,
                stamp: Stamp {
                    counter: 1,
                    actor: *actor,
                },
                action: decode_action(&payload).unwrap(),
            }
        })
        .collect();
    let mut peers = [
        RoomApp::new(scope),
        RoomApp::new(scope),
        RoomApp::new(scope),
    ];
    let deliver = |peer: &mut RoomApp, index: usize| {
        let actor = actors[index];
        let grant = Grant {
            scope,
            actor,
            capability: Capability::Write,
            generation: 1,
            active: true,
        };
        peer.apply(&events[index], actor, &grant).unwrap();
    };
    // Carol disconnects after her own edit; Alice and Bob edit concurrently.
    deliver(&mut peers[2], 2);
    for peer in &mut peers[..2] {
        deliver(peer, 0);
        deliver(peer, 1);
    }
    // Carol rejoins; catch-up is reordered and duplicated. All see the same set.
    for i in [1, 0, 1] {
        deliver(&mut peers[2], i);
    }
    for peer in &mut peers[..2] {
        deliver(peer, 2);
    }
    assert_eq!(peers[0], peers[1]);
    assert_eq!(peers[1], peers[2]);
    println!(
        "Three peers converged after rejoin: pixel (5,6) = {:?}",
        peers[2].pixel(5, 6)
    );
}
