//! cargo run --offline --locked --release --example live_bench
//! In-memory reducer only. The host supplies authenticated actor slots 0 and 1.
use iarsee_studio::{
    decode, export,
    live::{Edit, Live},
    Attribution, Control, Project, SourceVersion, MAX_PACKAGE_BYTES,
};
use std::hint::black_box;
use std::time::{Duration, Instant};

const ROUNDS: usize = 500;
const EDITS: usize = 50;
const POLLS: usize = 11;

fn max_package() -> Vec<u8> {
    let mut project = Project {
        version: 2,
        id: "bench15".into(),
        revision: 1,
        parent: Some(SourceVersion {
            id: "bench14".into(),
            revision: 1,
            schema_version: 2,
        }),
        title: "t".repeat(160),
        accent: "#336699".into(),
        lineage: (0..16)
            .map(|i| Attribution {
                project: format!("bench{i}"),
                revision: 1,
                author: "a".repeat(160),
                license: "CC0-1.0".into(),
                source: "s".repeat(160),
            })
            .collect(),
        controls: (0..POLLS)
            .map(|i| Control::Poll {
                id: format!("poll{i}"),
                label: "p".repeat(160),
                options: (0..8).map(|n| format!("{n:0160}")).collect(),
            })
            .collect(),
    };
    project.controls.push(Control::Counter {
        id: "count".into(),
        label: "c".repeat(160),
        step: 100,
    });

    // Each escaped backslash adds one exported byte without growing a field.
    // Keep the distinct final digit of every option.
    let mut remaining = MAX_PACKAGE_BYTES - export(&project).unwrap().len();
    for control in &mut project.controls {
        if let Control::Poll { options, .. } = control {
            for option in options {
                let n = remaining.min(159);
                option.replace_range(..n, &"\\".repeat(n));
                remaining -= n;
            }
        }
    }
    let bytes = export(&project).unwrap();
    assert_eq!(bytes.len(), MAX_PACKAGE_BYTES);
    bytes
}

fn edits(actor: usize) -> Vec<Edit> {
    // Four passes over all polls, then six maximum-step increments.
    (0..EDITS)
        .map(|i| {
            if i < 4 * POLLS {
                Edit::Vote {
                    control: i % POLLS,
                    option: 2 * (i / POLLS) + actor,
                }
            } else {
                Edit::Increment { control: POLLS }
            }
        })
        .collect()
}

fn deliver(session: &mut Live, actor: usize, edits: &[Edit]) {
    for (i, edit) in edits.iter().enumerate() {
        assert!(session.apply(actor, i as u64 + 1, edit.clone()).unwrap());
    }
}

fn main() {
    let bytes = max_package();
    let project = decode(&bytes).unwrap();
    let streams = [edits(0), edits(1)];
    let mut startup = Duration::ZERO;
    let mut local = Duration::ZERO;
    let mut catch_up = Duration::ZERO;
    let mut render = Duration::ZERO;

    for _ in 0..ROUNDS {
        let start = Instant::now();
        let mut a = Live::new(black_box(&project)).unwrap();
        let mut b = Live::new(black_box(&project)).unwrap();
        startup += start.elapsed();

        let start = Instant::now();
        deliver(&mut a, 0, black_box(&streams[0]));
        deliver(&mut b, 1, black_box(&streams[1]));
        local += start.elapsed();

        let start = Instant::now();
        deliver(&mut a, 1, black_box(&streams[1]));
        deliver(&mut b, 0, black_box(&streams[0]));
        catch_up += start.elapsed();

        let start = Instant::now();
        let left = black_box(a.view());
        let right = black_box(b.view());
        render += start.elapsed();

        assert_eq!(a.progress(), [EDITS as u64; 2]);
        assert_eq!(b.progress(), a.progress());
        assert!(left == right, "live views diverged");
        assert!(left.controls[POLLS].value == "1200");
        for poll in &left.controls[..POLLS] {
            let tallies = poll
                .value
                .split(", ")
                .map(|s| s.rsplit_once(": ").unwrap().1);
            assert!(tallies.eq(["0", "0", "0", "0", "0", "0", "1", "1"]));
        }
    }

    let per_session = |d: Duration| d.as_secs_f64() * 1e9 / (2 * ROUNDS) as f64;
    println!(
        "package_bytes={} rounds={ROUNDS} sessions_per_round=2 edits_per_actor={EDITS} \
         converged_rounds={ROUNDS} startup_ns_per_session={:.1} local_ns_per_edit={:.1} \
         catch_up_us_per_pair={:.1} view_ns_per_session={:.1}",
        bytes.len(),
        per_session(startup),
        per_session(local) / EDITS as f64,
        catch_up.as_secs_f64() * 1e6 / ROUNDS as f64,
        per_session(render),
    );
}
