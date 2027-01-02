//! Small synthetic microbenchmark; see README for methodology and limitations.
use iarsee_room_apps::{
    Action, Capability, Event, Grant, Id, Package, RoomApp, Scope, Stamp, BOARD_SIDE,
    CHECKLIST_SIZE, LABEL_BYTES, VERSION,
};
use std::hint::black_box;
use std::mem::size_of;
use std::time::{Duration, Instant};

const STARTUPS: usize = 100_000;
const OPERATIONS: usize = 100_000;
const EVENTS_PER_PEER: usize = 64;
const ROUNDS: usize = 500;

// Approximate private register layout for this build, not a Rust layout guarantee.
#[allow(dead_code)]
struct EstimatedRegister<T> {
    stamp: Stamp,
    value: T,
}

fn scope(package: Package) -> Scope {
    Scope {
        room: [1; 32],
        instance: [2; 32],
        package,
    }
}

fn grant(scope: Scope, actor: Id) -> Grant {
    Grant {
        scope,
        actor,
        capability: Capability::Write,
        generation: 1,
        active: true,
    }
}

fn event(scope: Scope, participant: usize, counter: u64) -> Event {
    let actor = [(participant + 1) as u8; 32];
    let index = (counter as usize - 1) % EVENTS_PER_PEER;
    let action = match scope.package {
        Package::PixelBoard => Action::Pixel {
            x: (index % BOARD_SIDE) as u8,
            y: (index / BOARD_SIDE) as u8,
            color: (participant + 1) as u8,
        },
        Package::Checklist => Action::Item {
            slot: (index % CHECKLIST_SIZE) as u8,
            label: format!("task-{index:02}-participant-{participant}"),
            done: participant.is_multiple_of(2),
        },
    };
    Event {
        version: VERSION,
        scope,
        generation: 1,
        stamp: Stamp { counter, actor },
        action,
    }
}

fn average_ns(duration: Duration, count: usize) -> f64 {
    duration.as_secs_f64() * 1e9 / count as f64
}

fn run(package: Package) {
    let scope = scope(package);
    let mut start = Instant::now();
    for _ in 0..STARTUPS {
        black_box(RoomApp::new(black_box(scope)));
    }
    let startup = start.elapsed();

    let mut app = RoomApp::new(scope);
    let mut edit = event(scope, 0, 1);
    let auth = grant(scope, edit.stamp.actor);
    start = Instant::now();
    for i in 1..=OPERATIONS {
        edit.stamp.counter = i as u64;
        app.apply(
            black_box(&edit),
            black_box(edit.stamp.actor),
            black_box(&auth),
        )
        .unwrap();
    }
    let operation = start.elapsed();
    black_box(&app);

    let events: Vec<Vec<Event>> = (0..3)
        .map(|p| {
            (1..=EVENTS_PER_PEER)
                .map(|i| event(scope, p, i as u64))
                .collect()
        })
        .collect();
    let grants: Vec<Grant> = (0..3)
        .map(|p| grant(scope, events[p][0].stamp.actor))
        .collect();
    let mut sync_time = Duration::ZERO;
    for _ in 0..ROUNDS {
        let mut peers = [
            RoomApp::new(scope),
            RoomApp::new(scope),
            RoomApp::new(scope),
        ];
        // Offline window: each participant applies their own 64 edits.
        for p in 0..3 {
            for e in &events[p] {
                peers[p].apply(e, e.stamp.actor, &grants[p]).unwrap();
            }
        }
        start = Instant::now();
        // Deliver other participants in reverse order, with one retry per peer.
        for (p, peer) in peers.iter_mut().enumerate() {
            for sender in (0..3).rev().filter(|&sender| sender != p) {
                for e in events[sender].iter().rev() {
                    peer.apply(black_box(e), e.stamp.actor, &grants[sender])
                        .unwrap();
                }
            }
            let sender = (p + 1) % 3;
            let e = &events[sender][0];
            peer.apply(black_box(e), e.stamp.actor, &grants[sender])
                .unwrap();
        }
        sync_time += start.elapsed();
        assert_eq!(peers[0], peers[1]);
        assert_eq!(peers[1], peers[2]);
        black_box(peers);
    }
    let delivered = 3 * (2 * EVENTS_PER_PEER + 1);
    println!(
        "{package:?}: startup {:.1} ns/instance; apply {:.1} ns/op; catch-up {:.1} us/round ({delivered} deliveries, {:.1} ns/delivery)",
        average_ns(startup, STARTUPS),
        average_ns(operation, OPERATIONS),
        sync_time.as_secs_f64() * 1e6 / ROUNDS as f64,
        average_ns(sync_time, ROUNDS * delivered)
    );
}

fn main() {
    println!("Release benchmark: startups={STARTUPS}, applies={OPERATIONS}, rounds={ROUNDS}, offline edits/peer={EVENTS_PER_PEER}");
    run(Package::PixelBoard);
    run(Package::Checklist);
    let inline = size_of::<RoomApp>();
    let board_heap = BOARD_SIDE * BOARD_SIDE * size_of::<Option<EstimatedRegister<u8>>>();
    let checklist_heap = CHECKLIST_SIZE * size_of::<Option<EstimatedRegister<(String, bool)>>>();
    let string_heap = CHECKLIST_SIZE * LABEL_BYTES;
    println!(
        "Estimated bytes per instance: inline={inline}, vector elements={}, assumed populated checklist label allocation={string_heap}; total board~{}, checklist~{} (excludes allocator overhead and external data)",
        board_heap + checklist_heap, inline + board_heap + checklist_heap,
        inline + board_heap + checklist_heap + string_heap
    );
}
