//! Read-only comparison of two already validated project snapshots.
use iarsee_studio::{Attribution, Control, Project, SourceVersion};
use std::fmt::Debug;

pub(super) fn report(old: &Project, new: &Project) {
    println!("Provenance: unverified claims. Check sources and licenses independently.");
    println!("No execution, grants or remix approval. - before, + after.");
    if old == new {
        println!("No project changes.");
        return;
    }

    println!(
        "Project: {} r{} -> {} r{} (schema {})",
        old.id, old.revision, new.id, new.revision, new.version
    );
    if old.parent != new.parent {
        let source = |parent: &Option<SourceVersion>| match parent {
            Some(p) => format!("{} r{} (schema {})", p.id, p.revision, p.schema_version),
            None => "none".into(),
        };
        println!(
            "Immediate source: {} -> {}",
            source(&old.parent),
            source(&new.parent)
        );
    }
    field("title", Some(&old.title), Some(&new.title));
    field("accent", Some(&old.accent), Some(&new.accent));
    entries(
        "Controls",
        &old.controls,
        &new.controls,
        Control::id,
        control_changes,
    );
    entries(
        "Attribution (oldest first)",
        &old.lineage,
        &new.lineage,
        |a| &a.project,
        claim_changes,
    );
}

// Validation guarantees unique IDs and at most 12 controls or 16 claims.
// Walk in display order, then list removals in their original order.
fn entries<T: PartialEq>(
    heading: &str,
    old: &[T],
    new: &[T],
    id: fn(&T) -> &str,
    changes: fn(Option<&T>, Option<&T>),
) {
    if old == new {
        println!("{heading}: unchanged");
        return;
    }
    println!("{heading}: {} -> {}", old.len(), new.len());
    for (i, item) in new.iter().enumerate() {
        let key = id(item);
        if let Some(j) = old.iter().position(|v| id(v) == key) {
            if i != j {
                println!("  [{key}] position {} -> {}", j + 1, i + 1);
            }
            if old[j] != *item {
                println!("  [{key}] changed");
                changes(Some(&old[j]), Some(item));
            }
        } else {
            println!("  [{key}] added at {}", i + 1);
            changes(None, Some(item));
        }
    }
    for (i, item) in old.iter().enumerate() {
        let key = id(item);
        if !new.iter().any(|v| id(v) == key) {
            println!("  [{key}] removed from {}", i + 1);
            changes(Some(item), None);
        }
    }
}

// One bounded value per line. Debug quotes strings and escapes invisible
// formatting characters; never abbreviate a changed license or source.
fn field<T: Debug + PartialEq>(name: &str, old: Option<T>, new: Option<T>) {
    if old != new {
        if let Some(value) = old {
            println!("    - {name}: {value:?}");
        }
        if let Some(value) = new {
            println!("    + {name}: {value:?}");
        }
    }
}

fn claim_changes(old: Option<&Attribution>, new: Option<&Attribution>) {
    field("revision", old.map(|a| a.revision), new.map(|a| a.revision));
    field("author", old.map(|a| &a.author), new.map(|a| &a.author));
    field("license", old.map(|a| &a.license), new.map(|a| &a.license));
    field("source", old.map(|a| &a.source), new.map(|a| &a.source));
}

fn control_changes(old: Option<&Control>, new: Option<&Control>) {
    let kind = |c: &Control| match c {
        Control::Text { .. } => "Text",
        Control::Counter { .. } => "Counter",
        Control::Poll { .. } => "Poll",
    };
    let step = |c: &Control| match c {
        Control::Counter { step, .. } => Some(*step),
        _ => None,
    };
    fn options(c: Option<&Control>) -> &[String] {
        match c {
            Some(Control::Poll { options, .. }) => options,
            _ => &[],
        }
    }

    field("kind", old.map(kind), new.map(kind));
    field("label", old.map(Control::label), new.map(Control::label));
    field("step", old.and_then(step), new.and_then(step));
    let (before, after) = (options(old), options(new));
    for i in 0..before.len().max(after.len()) {
        field(&format!("option {}", i + 1), before.get(i), after.get(i));
    }
}
