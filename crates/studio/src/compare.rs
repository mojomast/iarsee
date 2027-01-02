//! Read-only snapshot differences. Attribution and license values are claims,
//! never verification or permission to remix.
// Both the CLI and library roots provide these types.
use super::{Attribution, Control, Project};
use std::fmt::Debug;

/// Positions start at one. A move means a different absolute position,
/// including shifts caused by insertion or deletion.
#[derive(Debug, PartialEq, Eq)]
pub enum Change<'a, T> {
    Added { item: &'a T, at: usize },
    Removed { item: &'a T, from: usize },
    Moved { item: &'a T, from: usize, to: usize },
    Changed { before: &'a T, after: &'a T },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Comparison<'a> {
    /// Full metadata, including identity, revision, parent, title and accent.
    pub before: &'a Project,
    pub after: &'a Project,
    pub controls: Vec<Change<'a, Control>>,
    /// Matched by project ID, retaining exact author, revision, source and license.
    pub lineage: Vec<Change<'a, Attribution>>,
}

/// Validate both snapshots before computing any changes. In new display order,
/// moves precede edits of the same ID; removals follow in original order.
/// Each pair yields at most two events, each unmatched entry one, so the
/// v2 limits are 24 control events and 32 attribution events.
pub fn compare<'a>(before: &'a Project, after: &'a Project) -> Result<Comparison<'a>, String> {
    for project in [before, after] {
        // Direct callers can bypass the package size limit. Check v2 lengths
        // before validation trims text or allocates the option uniqueness set.
        if project.controls.len() > 12
            || project.lineage.len() > 16
            || project.title.len() > 160
            || project
                .lineage
                .iter()
                .any(|a| a.author.len() > 160 || a.license.len() > 160 || a.source.len() > 160)
            || project.controls.iter().any(|c| c.label().len() > 160)
        {
            return Err("project exceeds comparison limits".into());
        }
        for control in &project.controls {
            if let Control::Poll { options, .. } = control {
                if options.len() > 8 || options.iter().any(|o| o.len() > 160) {
                    return Err("invalid poll options".into());
                }
            }
        }
        project.validate()?;
    }
    Ok(Comparison {
        before,
        after,
        controls: changes(&before.controls, &after.controls, Control::id),
        lineage: changes(&before.lineage, &after.lineage, |a| &a.project),
    })
}

fn changes<'a, T: PartialEq>(old: &'a [T], new: &'a [T], id: fn(&T) -> &str) -> Vec<Change<'a, T>> {
    let mut result = Vec::new();
    for (i, item) in new.iter().enumerate() {
        if let Some(j) = old.iter().position(|v| id(v) == id(item)) {
            if i != j {
                result.push(Change::Moved {
                    item,
                    from: j + 1,
                    to: i + 1,
                });
            }
            if old[j] != *item {
                result.push(Change::Changed {
                    before: &old[j],
                    after: item,
                });
            }
        } else {
            result.push(Change::Added { item, at: i + 1 });
        }
    }
    for (i, item) in old.iter().enumerate() {
        if !new.iter().any(|v| id(v) == id(item)) {
            result.push(Change::Removed { item, from: i + 1 });
        }
    }
    result
}

/// Print the CLI report for two previously validated snapshots.
pub fn report(old: &Project, new: &Project) {
    let diff = match compare(old, new) {
        Ok(diff) => diff,
        Err(error) => return eprintln!("{error}"),
    };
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
        let source = |project: &Project| match &project.parent {
            Some(p) => format!("{} r{} (schema {})", p.id, p.revision, p.schema_version),
            None => "none".into(),
        };
        println!("Immediate source: {} -> {}", source(old), source(new));
    }
    field("title", Some(&old.title), Some(&new.title));
    field("accent", Some(&old.accent), Some(&new.accent));
    entries(
        "Controls",
        &diff.controls,
        (old.controls.len(), new.controls.len()),
        Control::id,
        control_changes,
    );
    entries(
        "Attribution (oldest first)",
        &diff.lineage,
        (old.lineage.len(), new.lineage.len()),
        |a| &a.project,
        claim_changes,
    );
}

fn entries<T>(
    heading: &str,
    events: &[Change<'_, T>],
    (old, new): (usize, usize),
    id: fn(&T) -> &str,
    changes: fn(Option<&T>, Option<&T>),
) {
    if events.is_empty() {
        println!("{heading}: unchanged");
        return;
    }
    println!("{heading}: {old} -> {new}");
    for event in events {
        match event {
            Change::Moved { item, from, to } => {
                println!("  [{}] position {from} -> {to}", id(item));
            }
            Change::Changed { before, after } => {
                println!("  [{}] changed", id(after));
                changes(Some(before), Some(after));
            }
            Change::Added { item, at } => {
                println!("  [{}] added at {at}", id(item));
                changes(None, Some(item));
            }
            Change::Removed { item, from } => {
                println!("  [{}] removed from {from}", id(item));
                changes(Some(item), None);
            }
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

#[cfg(test)]
mod tests {
    use super::super::bundled_project;
    use super::*;

    #[test]
    fn moved_and_replaced_control_retains_both_events() {
        let old = bundled_project();
        let mut new = old.clone();
        new.controls = vec![
            Control::Counter {
                id: "poll".into(),
                label: "Votes".into(),
                step: 100,
            },
            old.controls[1].clone(),
            Control::Text {
                id: "intro".into(),
                label: "Bienvenue".into(),
            },
        ];
        let diff = compare(&old, &new).unwrap();
        assert_eq!(
            diff.controls,
            [
                Change::Moved {
                    item: &new.controls[0],
                    from: 3,
                    to: 1
                },
                Change::Changed {
                    before: &old.controls[2],
                    after: &new.controls[0]
                },
                Change::Added {
                    item: &new.controls[2],
                    at: 3
                },
                Change::Removed {
                    item: &old.controls[0],
                    from: 1
                },
            ]
        );
        assert!(diff.lineage.is_empty());
    }

    #[test]
    fn license_only_edit_preserves_exact_claims() {
        let old = bundled_project();
        let mut new = old.clone();
        new.lineage[0].license.push('\u{200b}');
        let diff = compare(&old, &new).unwrap();
        assert!(diff.controls.is_empty());
        assert_eq!(
            diff.lineage,
            [Change::Changed {
                before: &old.lineage[0],
                after: &new.lineage[0],
            }]
        );
        assert!(compare(&old, &old).unwrap().lineage.is_empty());
    }

    #[test]
    fn full_disjoint_snapshots_reach_both_bounds() {
        fn full(prefix: &str) -> Project {
            let mut p = bundled_project();
            let claim = p.lineage[0].clone();
            p.lineage = (1..=16)
                .map(|i| Attribution {
                    project: format!("{prefix}{i}"),
                    ..claim.clone()
                })
                .collect();
            p.id = p.lineage[15].project.clone();
            p.parent = Some(
                serde_json::from_value(serde_json::json!({
                    "id": p.lineage[14].project,
                    "revision": p.revision,
                    "schema_version": p.version
                }))
                .unwrap(),
            );
            p.controls = (1..=12)
                .map(|i| Control::Text {
                    id: format!("{prefix}{i}"),
                    label: "題".into(),
                })
                .collect();
            p
        }
        let (old, new) = (full("a"), full("b"));
        let diff = compare(&old, &new).unwrap();
        assert_ne!(diff.before.parent, diff.after.parent);
        assert_eq!(diff.controls.len(), 24);
        assert_eq!(diff.lineage.len(), 32);
        assert!(matches!(diff.lineage[15], Change::Added { at: 16, .. }));
        assert!(matches!(diff.lineage[31], Change::Removed { from: 16, .. }));
    }

    #[test]
    fn invalid_inputs_never_return_partial_or_equal_results() {
        let valid = bundled_project();
        let mut bad = valid.clone();
        bad.controls.push(bad.controls[0].clone());
        assert!(compare(&bad, &valid).is_err());
        assert!(compare(&bad, &bad).is_err());
        bad = valid.clone();
        bad.lineage[0].source.clear();
        assert!(compare(&valid, &bad).is_err());
        bad = valid.clone();
        bad.controls[2] = Control::Poll {
            id: "poll".into(),
            label: "Pick".into(),
            options: (0..9).map(|i| i.to_string()).collect(),
        };
        assert!(compare(&valid, &bad).is_err());
    }
}
