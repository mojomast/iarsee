//! Run from sdk: cargo run --offline --locked -j1 --example permission_journey
//! Add `-- --ask` to decide the final transfer. All data is local and fictional.

use iarsee_sdk::{
    host::{Access, Budget, Consent, Host, TaskWidget, Ticket},
    shared::{
        Error, Grant, Participant, Permission, Replica, Scope, SharedApp, VERSION,
        checklist::{Checklist, Item},
    },
    transfer::{Direction, Payload, Request, TASK_WIDGET},
};
use std::io::{self, BufRead};

// These fixed identities are for one isolated run. A real host authenticates
// both ends, assigns fresh instances and keeps this mapping outside app input.
fn writer(package: &'static str, instance: u8) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                room: [1; 32],
                instance: [instance; 32],
                package,
            },
            pseudonym: [instance + 10; 32],
        },
        generation: 1,
        permission: Permission::Write,
    }
}

struct LocalTask {
    label: &'static str,
    selected: bool,
    done: bool,
}

const TASKS: &[LocalTask] = &[
    LocalTask {
        label: "Draft",
        selected: true,
        done: false,
    },
    LocalTask {
        label: "Private appointment",
        selected: false,
        done: true,
    },
    LocalTask {
        label: "Proofread",
        selected: true,
        done: true,
    },
];

fn project(rows: &[LocalTask]) -> Result<(Host<Checklist>, Request), Error> {
    let mut route = Request {
        producer: writer(Checklist::PACKAGE, 2),
        consumer: writer(TASK_WIDGET, 3),
        resource: [4; 32], // This run's selected checklist.
        revision: 0,
    };
    let source = Replica::open(VERSION, route.producer, 0)?;
    let mut host = Host::<Checklist>::new(source, route, Budget::new(1, 2))?;
    // Filter before numbering. No private row changes a slot, count or revision.
    for (slot, row) in rows
        .iter()
        .filter(|row| row.selected && !row.label.is_empty())
        .enumerate()
    {
        route.revision = host.commit(
            route,
            Item {
                slot: slot.try_into().map_err(|_| Error::Capacity)?,
                label: "Selected".into(), // The real label stays in the local editor.
                done: row.done,
            },
        )?;
    }
    if route.revision == 0 {
        return Err(Error::InvalidOperation);
    }
    Ok((host, route))
}

// The trusted UI keeps the ticket. Only the two aggregate fields are displayed.
fn review(
    host: &mut Host<Checklist>,
    access: &Access,
    show: &mut impl FnMut(String),
) -> Result<Ticket, Error> {
    let (ticket, route, payload) = host.review(access)?;
    let Payload::TaskCounts { open, done } = payload else {
        return Err(Error::InvalidOperation);
    };
    show(format!(
        "Review once: {} -> {} | selected checklist r{} | {open} open, {done} done (2 bytes)",
        route.producer.participant.scope.package,
        route.consumer.participant.scope.package,
        route.revision,
    ));
    Ok(ticket)
}

fn journey(
    rows: &[LocalTask],
    mut show: impl FnMut(String),
    approve: impl FnOnce() -> bool,
) -> Result<(), Error> {
    let (mut host, route) = project(rows)?;
    // Simulate independent decisions in a single-threaded host registry.
    let mut export = Consent::issue(Direction::Export, route);
    let missing = Access::lookup(route, Some(&export), None);
    assert!(matches!(host.review(&missing), Err(Error::Unauthorized)));
    show("Export alone: review denied.".into());
    let mut import = Consent::issue(Direction::Import, route);

    // Simulate a delayed click across each permission change. The writer
    // grants, resource, revision and even the payload remain identical.
    for side in [Direction::Export, Direction::Import] {
        let before = Access::lookup(route, Some(&export), Some(&import));
        let stale = review(&mut host, &before, &mut show)?;
        let record = match side {
            Direction::Export => &mut export,
            Direction::Import => &mut import,
        };
        record.withdraw();
        *record = Consent::issue(side, route);
        let renewed = Access::lookup(route, Some(&export), Some(&import));
        assert_eq!(host.confirm(stale, &renewed), Err(Error::Unauthorized));
        assert_eq!(host.widget(&renewed), Err(Error::Unauthorized));
        assert!(matches!(host.review(&before), Err(Error::Unauthorized)));
        show(format!(
            "{side:?} re-granted: stale confirmation denied; widget empty."
        ));
    }

    let current = Access::lookup(route, Some(&export), Some(&import));
    let ticket = review(&mut host, &current, &mut show)?;
    if !approve() {
        host.cancel();
        assert_eq!(host.widget(&current), Err(Error::Unauthorized));
        show("Cancelled. Widget empty.".into());
        return Ok(());
    }

    // Look up authority again at the effect. confirm consumes the ticket;
    // Rust will reject a second use. The independent budget caps new reviews.
    let live = Access::lookup(route, Some(&export), Some(&import));
    host.confirm(ticket, &live)?;
    let TaskWidget { open, done } = host.widget(&live)?;
    show(format!("Applied once: {open} open, {done} done."));
    assert!(matches!(host.review(&live), Err(Error::Capacity)));

    // A re-grant cannot resurrect a previously delivered view either.
    import.withdraw();
    assert_eq!(host.widget(&live), Err(Error::Unauthorized));
    import = Consent::issue(Direction::Import, route);
    let renewed = Access::lookup(route, Some(&export), Some(&import));
    assert_eq!(host.widget(&renewed), Err(Error::Unauthorized));
    show("Import withdrawn and re-granted: prior totals unavailable.".into());
    host.revoke();
    assert_eq!(host.widget(&renewed), Err(Error::Revoked));
    Ok(())
}

fn ask(input: impl BufRead) -> bool {
    let mut line = String::new();
    input.take(16).read_line(&mut line).is_ok()
        && matches!(line.as_str(), "apply" | "apply\n" | "apply\r\n")
}

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let interactive = match (args.next().as_deref(), args.next()) {
        (None, None) => false,
        (Some("--ask"), None) => true,
        _ => return Err(Error::InvalidOperation),
    };
    println!("Offline simulation: fictional checklist, scripted permission changes.");
    journey(
        TASKS,
        |line| println!("{line}"),
        || {
            if interactive {
                println!("Type apply to send these counts once. Anything else cancels.");
                ask(io::stdin().lock())
            } else {
                println!("Scripted decision: apply.");
                true
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(rows: &[LocalTask], apply: bool) -> Vec<String> {
        let mut lines = Vec::new();
        journey(rows, |line| lines.push(line), || apply).unwrap();
        lines
    }

    #[test]
    fn regrant_requires_fresh_review_and_only_one_delivery() {
        let lines = transcript(TASKS, true);
        for side in ["Export", "Import"] {
            assert!(lines.contains(&format!(
                "{side} re-granted: stale confirmation denied; widget empty."
            )));
        }
        assert_eq!(lines.iter().filter(|s| s.starts_with("Applied")).count(), 1);
        assert!(lines.contains(&"Applied once: 1 open, 1 done.".into()));
        assert!(lines.last().unwrap().ends_with("prior totals unavailable."));
    }

    #[test]
    fn excluded_rows_and_labels_do_not_change_the_transcript() {
        let lines = transcript(TASKS, true);
        let selected = [
            LocalTask {
                label: "Other name",
                selected: true,
                done: false,
            },
            LocalTask {
                label: "Another name",
                selected: true,
                done: true,
            },
        ];
        assert_eq!(lines, transcript(&selected, true));
        assert!(
            TASKS
                .iter()
                .all(|row| !lines.iter().any(|s| s.contains(row.label)))
        );
        assert!(matches!(
            project(&TASKS[1..2]),
            Err(Error::InvalidOperation)
        ));
    }

    #[test]
    fn another_widget_instance_cannot_read_or_apply_the_review() -> Result<(), Error> {
        let (mut host, route) = project(TASKS)?;
        let other = Request {
            consumer: writer(TASK_WIDGET, 5),
            ..route
        };
        let export = Consent::issue(Direction::Export, route);
        let import = Consent::issue(Direction::Import, route);
        let access = Access::lookup(route, Some(&export), Some(&import));
        let wrong = Access::lookup(other, Some(&export), Some(&import));
        assert!(matches!(host.review(&wrong), Err(Error::StaleGrant)));
        let ticket = host.review(&access)?.0;
        assert_eq!(host.confirm(ticket, &wrong), Err(Error::StaleGrant));
        assert_eq!(host.widget(&access), Err(Error::Unauthorized));
        let fresh = host.review(&access)?.0;
        host.confirm(fresh, &access)?;
        assert_eq!(host.widget(&wrong), Err(Error::StaleGrant));
        assert_eq!(host.widget(&access)?, TaskWidget { open: 1, done: 1 });
        Ok(())
    }

    #[test]
    fn only_explicit_apply_accepts_the_final_preview() {
        assert!(ask(&b"apply\r\n"[..]));
        for answer in ["", "\n", "yes\n", "apply later\n"] {
            assert!(!ask(answer.as_bytes()));
        }
        let lines = transcript(TASKS, false);
        assert!(lines.last().unwrap().starts_with("Cancelled"));
        assert!(!lines.iter().any(|s| s.starts_with("Applied")));
    }
}
