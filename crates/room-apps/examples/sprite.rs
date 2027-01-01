use iarsee_room_apps::sprite::{
    Direction, Provenance, SpriteBroker, SpriteViewer, TransferGrant, ViewerScope,
};
use iarsee_room_apps::{Package, RoomApp, Scope};

fn main() {
    let source = Scope {
        room: [1; 32],
        instance: [2; 32],
        package: Package::PixelBoard,
    };
    let destination = ViewerScope {
        room: source.room,
        instance: [3; 32],
    };
    let provenance = Provenance {
        transfer: [4; 32],
        source,
        destination,
        producer: [5; 32],
        consumer: [6; 32],
    };
    // Synthetic grants: a real host obtains explicit consent and current grants.
    let export = TransferGrant {
        provenance,
        direction: Direction::Export,
        generation: 1,
        active: true,
    };
    let import = TransferGrant {
        provenance,
        direction: Direction::Import,
        generation: 1,
        active: true,
    };
    let board = RoomApp::new(source);
    let mut broker = SpriteBroker::new();
    let pending = broker
        .prepare(&board, provenance, &export, &import)
        .unwrap();
    let mut viewer = SpriteViewer::new(destination);
    // Re-fetch both grants under the host's authorization lock before delivery.
    viewer.deliver(pending, &export, &import).unwrap();
    assert_eq!(viewer.provenance(), Some(provenance));
    println!("Viewer pixel (0,0): {:?}", viewer.pixel(0, 0));
}
