//! Static Studio reports for plain-text display. No file access, session,
//! consent or grants. Package formatting and object key order are immaterial.
use crate::{bundled_project, decode, Attribution, Control, Project, MAX_ACTIONS, MAX_COUNT};
use std::fmt::Debug;

const NOTICE: &str = "Attribution: unverified claims. Verify sources and licenses independently.";
const CAPABILITIES: &str =
    "Requested capabilities: none. No code, grants, network access or session state imported.";

/// Inspect an in-memory source or draft, including its full attribution chain.
pub fn inspect(project: &Project) -> Result<String, String> {
    validate(project)?;
    Ok(summary(project))
}

/// Decode a bounded v2 JSON package and produce the same review as its source.
pub fn inspect_package(bytes: &[u8]) -> Result<String, String> {
    Ok(summary(&decode(bytes)?))
}

/// Compare two snapshots in display order. Validate both before rendering either.
pub fn compare(before: &Project, after: &Project) -> Result<String, String> {
    validate(before)?;
    validate(after)?;
    Ok(differences(before, after))
}

/// As for [`compare`], with the package size and parsing checks of [`decode`].
pub fn compare_packages(before: &[u8], after: &[u8]) -> Result<String, String> {
    Ok(differences(&decode(before)?, &decode(after)?))
}

fn validate(project: &Project) -> Result<(), String> {
    // Unlike decoded packages, direct inputs have no byte limit. Check sizes
    // before Project::validate trims text or builds option uniqueness sets.
    use crate::{MAX_CONTROLS, MAX_LINEAGE, MAX_TEXT};
    if project.title.len() > MAX_TEXT
        || project.lineage.len() > MAX_LINEAGE
        || project.controls.len() > MAX_CONTROLS
        || project.lineage.iter().any(|a| {
            a.author.len() > MAX_TEXT || a.license.len() > MAX_TEXT || a.source.len() > MAX_TEXT
        })
        || project.controls.iter().any(|c| c.label().len() > MAX_TEXT)
    {
        return Err("project exceeds review limits".into());
    }
    for c in &project.controls {
        if let Control::Poll { options, .. } = c {
            if options.len() > 8 || options.iter().any(|o| o.len() > MAX_TEXT) {
                return Err("invalid poll options".into());
            }
        }
    }
    project.validate()
}

fn identity(p: &Project) -> String {
    format!("{} r{} (schema {})", p.id, p.revision, p.version)
}

fn parent(p: &Project) -> String {
    match &p.parent {
        Some(s) => format!("{} r{} (schema {})", s.id, s.revision, s.schema_version),
        None => "none".into(),
    }
}

// Mirror Editor::reviewed_remix's claim checks without invoking the editor.
// A structurally valid but disputed claim must remain visible for inspection.
fn warnings(lines: &mut Vec<String>, prefix: &str, p: &Project) {
    let starter = bundled_project();
    let original = &starter.lineage[0];
    if p.lineage.iter().enumerate().any(|(i, claim)| {
        (claim.project == starter.id || claim.source == original.source)
            && (i != 0 || claim != original || (p.id == starter.id && p != &starter))
    }) {
        lines.push(format!(
            "{prefix}Remix blocked: conflicting bundled starter claim."
        ));
    }
    if p.lineage.iter().any(|claim| claim.license != "CC0-1.0") {
        lines.push(format!(
            "{prefix}Remix blocked: every contribution requires CC0-1.0."
        ));
    }
}

// Share the normalized fields between inspection and comparison. Only validated
// ASCII IDs appear unquoted. Debug quotes text and escapes invisible formatting.
type Field = (String, String);

fn field(name: &str, value: impl Debug) -> Field {
    (name.into(), format!("{value:?}"))
}

fn appearance(p: &Project) -> Vec<Field> {
    vec![field("title", &p.title), field("accent", &p.accent)]
}

#[derive(PartialEq)]
struct Entry<'a> {
    id: &'a str,
    fields: Vec<Field>,
}

fn claim(a: &Attribution) -> Entry<'_> {
    Entry {
        id: &a.project,
        fields: vec![
            field("revision", a.revision),
            field("author", &a.author),
            field("license", &a.license),
            field("source", &a.source),
        ],
    }
}

fn control(c: &Control) -> Entry<'_> {
    let (kind, effect) = match c {
        Control::Text { .. } => ("Text", "Display only."),
        Control::Counter { .. } => ("Counter", "Start at 0; add the step per increment."),
        Control::Poll { .. } => (
            "Poll",
            "Start at 0 votes; one choice per synthetic participant, replaced on revote.",
        ),
    };
    let mut fields = vec![field("kind", kind), field("label", c.label())];
    match c {
        Control::Counter { step, .. } => {
            fields.push(field("step", step));
            fields.push(field("maximum", MAX_COUNT));
        }
        Control::Poll { options, .. } => {
            for (i, option) in options.iter().enumerate() {
                fields.push(field(&format!("option {}", i + 1), option));
            }
        }
        Control::Text { .. } => {}
    }
    fields.push(field("effect", effect));
    Entry { id: c.id(), fields }
}

fn summary(p: &Project) -> String {
    let mut lines = vec![
        format!("Project: {}", identity(p)),
        format!("Immediate source: {}", parent(p)),
        NOTICE.into(),
        CAPABILITIES.into(),
    ];
    warnings(&mut lines, "", p);
    for (name, value) in appearance(p) {
        lines.push(format!("{name}: {value}"));
    }
    lines.push("Attribution (oldest first):".into());
    entries(&mut lines, p.lineage.iter().map(claim));
    lines.push(format!(
        "Synthetic effects: local session only, up to {MAX_ACTIONS} actions. Nothing runs during review."
    ));
    entries(&mut lines, p.controls.iter().map(control));
    lines.join("\n")
}

fn entries<'a>(lines: &mut Vec<String>, items: impl Iterator<Item = Entry<'a>>) {
    for (i, item) in items.enumerate() {
        lines.push(format!("  {}. [{}]", i + 1, item.id));
        for (name, value) in item.fields {
            lines.push(format!("    {name}: {value}"));
        }
    }
}

fn differences(old: &Project, new: &Project) -> String {
    let mut lines = vec![
        NOTICE.into(),
        CAPABILITIES.into(),
        "No execution or remix approval. - before, + after.".into(),
    ];
    if old == new {
        warnings(&mut lines, "", old);
        lines.push("No project changes.".into());
        return lines.join("\n");
    }
    warnings(&mut lines, "Before: ", old);
    warnings(&mut lines, "After: ", new);
    lines.push(format!("Project: {} -> {}", identity(old), identity(new)));
    if old.id == new.id && old.revision == new.revision {
        lines.push("Warning: different content under the same project ID and revision.".into());
    }
    if old.parent != new.parent {
        lines.push(format!(
            "Immediate source: {} -> {}",
            parent(old),
            parent(new)
        ));
    }
    changed_fields(&mut lines, &appearance(old), &appearance(new));
    changed_entries(
        &mut lines,
        "Controls",
        &old.controls.iter().map(control).collect::<Vec<_>>(),
        &new.controls.iter().map(control).collect::<Vec<_>>(),
    );
    changed_entries(
        &mut lines,
        "Attribution (oldest first)",
        &old.lineage.iter().map(claim).collect::<Vec<_>>(),
        &new.lineage.iter().map(claim).collect::<Vec<_>>(),
    );
    lines.join("\n")
}

// As in the CLI's compare.rs, match by unique ID, then show removals in
// original order. At most 12 controls or 16 claims per side.
fn changed_entries(lines: &mut Vec<String>, heading: &str, old: &[Entry], new: &[Entry]) {
    if old == new {
        lines.push(format!("{heading}: unchanged"));
        return;
    }
    lines.push(format!("{heading}: {} -> {}", old.len(), new.len()));
    for (i, item) in new.iter().enumerate() {
        let id = item.id;
        if let Some(j) = old.iter().position(|v| v.id == id) {
            if i != j {
                lines.push(format!("  [{id}] position {} -> {}", j + 1, i + 1));
            }
            if old[j] != *item {
                lines.push(format!("  [{id}] changed"));
                changed_fields(lines, &old[j].fields, &item.fields);
            }
        } else {
            lines.push(format!("  [{id}] added at {}", i + 1));
            changed_fields(lines, &[], &item.fields);
        }
    }
    for (i, item) in old.iter().enumerate() {
        if !new.iter().any(|v| v.id == item.id) {
            lines.push(format!("  [{}] removed from {}", item.id, i + 1));
            changed_fields(lines, &item.fields, &[]);
        }
    }
}

// Field names are unique within an entry, including one-based poll positions.
fn changed_fields(lines: &mut Vec<String>, old: &[Field], new: &[Field]) {
    for (sign, fields, other) in [('-', old, new), ('+', new, old)] {
        for f in fields {
            if !other.contains(f) {
                lines.push(format!("    {sign} {}: {}", f.0, f.1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export, SourceVersion, MAX_CONTROLS, MAX_LINEAGE, MAX_PACKAGE_BYTES, MAX_TEXT};

    fn child() -> Project {
        let mut p = bundled_project();
        p.parent = Some(SourceVersion {
            id: p.id,
            revision: p.revision,
            schema_version: p.version,
        });
        p.id = "club".into();
        p.lineage.push(Attribution {
            project: p.id.clone(),
            revision: p.revision,
            author: "Kai".into(),
            license: "Unspecified".into(),
            source: "local remix".into(),
        });
        p
    }

    #[test]
    fn source_and_packages_have_one_static_review() {
        let p = child();
        let (compact, pretty) = (serde_json::to_vec(&p).unwrap(), export(&p).unwrap());
        let report = inspect(&p).unwrap();
        assert_eq!(report, inspect_package(&compact).unwrap());
        assert_eq!(report, inspect_package(&pretty).unwrap());
        assert!(compare_packages(&compact, &pretty)
            .unwrap()
            .contains("No project changes."));
        for detail in [
            "Project: club r1 (schema 2)",
            "Immediate source: community-poll r1 (schema 2)",
            "unverified claims",
            "Requested capabilities: none",
            "Remix blocked: every contribution requires CC0-1.0",
            "1. [community-poll]",
            "source: \"bundled:community-poll-v1\"",
            "2. [club]",
            "author: \"Kai\"",
            "license: \"Unspecified\"",
            "local session only, up to 100 actions",
            "Display only.",
            "step: 1",
            "maximum: 10000",
            "option 2: \"Science\"",
            "one choice per synthetic participant, replaced on revote",
        ] {
            assert!(report.contains(detail), "missing {detail}");
        }
        assert!(!report.contains("conflicting bundled starter"));
    }

    #[test]
    fn conflicting_claims_are_visible_and_quoted_without_approval() {
        let original = bundled_project();
        let mut p = original.clone();
        p.lineage[0].license.push('\u{200b}');
        let diff = compare(&original, &p).unwrap();
        assert!(diff.contains("same project ID and revision"));
        assert!(diff.contains("Controls: unchanged"));
        assert!(diff.contains("- license: \"CC0-1.0\""));
        for report in [inspect(&p).unwrap(), diff] {
            assert!(report.contains("conflicting bundled starter claim"));
            assert!(report.contains("every contribution requires CC0-1.0"));
            assert!(report.contains(r#"license: "CC0-1.0\u{200b}""#));
            assert!(!report.contains('\u{200b}'));
        }
        p.id = "different".into();
        assert!(inspect(&p).is_err());
        p.lineage[0].project = p.id.clone();
        p.lineage[0].license = original.lineage[0].license.clone();
        assert!(inspect(&p).unwrap().contains("conflicting bundled starter"));
    }

    #[test]
    fn differences_track_ids_positions_kinds_options_and_claims() {
        let before = bundled_project();
        let mut after = child();
        after.title = "Club \"poll\"\u{202e}".into();
        after.accent = "#123456".into();
        after.controls = vec![
            Control::Poll {
                id: "poll".into(),
                label: "Day?".into(),
                options: vec!["Fri".into(), "Sat".into(), "Sun".into()],
            },
            Control::Counter {
                id: "hello".into(),
                label: "Hello, participants!".into(),
                step: 7,
            },
            Control::Text {
                id: "note".into(),
                label: "Welcome".into(),
            },
        ];
        let diff = compare(&before, &after).unwrap();
        assert_eq!(
            diff,
            compare_packages(&export(&before).unwrap(), &export(&after).unwrap()).unwrap()
        );
        for change in [
            "Immediate source: none -> community-poll r1 (schema 2)",
            r#"+ title: "Club \"poll\"\u{202e}""#,
            "+ accent: \"#123456\"",
            "[poll] position 3 -> 1",
            "- option 1: \"Art\"",
            "+ option 3: \"Sun\"",
            "[hello] changed",
            "- kind: \"Text\"",
            "+ kind: \"Counter\"",
            "+ step: 7",
            "[counter] removed from 2",
            "[note] added at 3",
            "[club] added at 2",
            "+ license: \"Unspecified\"",
        ] {
            assert!(diff.contains(change), "missing {change}");
        }
        assert!(!diff.contains("Hello, participants!"));
        assert!(!diff.contains('\u{202e}'));
    }

    #[test]
    fn either_invalid_side_fails_without_echo_or_partial_report() {
        let good = child();
        let bytes = export(&good).unwrap();
        let mut bad = good.clone();
        bad.parent.as_mut().unwrap().revision += 1;
        let error = inspect(&bad).unwrap_err();
        assert_eq!(error, "attribution does not match immediate source");
        assert_eq!(compare(&good, &bad).unwrap_err(), error);
        assert_eq!(compare(&bad, &good).unwrap_err(), error);

        let mut invalid = vec![
            serde_json::to_vec(&bad).unwrap(),
            vec![b' '; MAX_PACKAGE_BYTES + 1],
        ];
        for key in ["capabilities", "script", "untrusted\x1b[2K"] {
            let mut json = serde_json::to_value(&good).unwrap();
            json[key] = "untrusted".into();
            invalid.push(serde_json::to_vec(&json).unwrap());
        }
        for id in ["a".repeat(49), "untrusted\x1b".into(), "poll".into()] {
            let mut json = serde_json::to_value(&good).unwrap();
            json["controls"][0]["id"] = id.into();
            invalid.push(serde_json::to_vec(&json).unwrap());
        }
        bad = good.clone();
        bad.lineage[1].source = "untrusted\x1b[2K".into();
        invalid.push(serde_json::to_vec(&bad).unwrap());
        for input in invalid {
            let error = inspect_package(&input).unwrap_err();
            assert_eq!(compare_packages(&bytes, &input).unwrap_err(), error);
            assert_eq!(compare_packages(&input, &bytes).unwrap_err(), error);
            assert!(!error.contains("untrusted"));
            assert!(!error.contains("club"));
            assert!(!error.chars().any(char::is_control));
        }
    }

    #[test]
    fn direct_sources_are_bounded_too() {
        let good = bundled_project();
        let mut bad = good.clone();
        bad.controls = vec![good.controls[0].clone(); MAX_CONTROLS + 1];
        assert!(inspect(&bad).is_err());
        bad.controls = vec![Control::Poll {
            id: "poll".into(),
            label: "Choose".into(),
            options: (1..=9).map(|n| n.to_string()).collect(),
        }];
        assert!(compare(&good, &bad).is_err());
        bad.controls = good.controls.clone();
        bad.lineage[0].license = " ".repeat(MAX_TEXT + 1);
        assert!(compare(&bad, &good).is_err());
    }

    #[test]
    fn disjoint_full_projects_have_bounded_complete_reports() {
        let full = |prefix: &str| {
            let mut p = child();
            let text = "\u{ad}".repeat(MAX_TEXT / 2);
            p.lineage = (1..=MAX_LINEAGE)
                .map(|i| Attribution {
                    project: format!("{prefix}{i}"),
                    revision: 1,
                    author: text.clone(),
                    license: text.clone(),
                    source: text.clone(),
                })
                .collect();
            p.id = p.lineage[MAX_LINEAGE - 1].project.clone();
            p.parent.as_mut().unwrap().id = p.lineage[MAX_LINEAGE - 2].project.clone();
            p.controls = (1..=MAX_CONTROLS)
                .map(|i| Control::Poll {
                    id: format!("{prefix}_poll{i}"),
                    label: text.clone(),
                    options: (1..=8).map(|n| format!("{n}{}", &text[2..])).collect(),
                })
                .collect();
            serde_json::to_vec(&p).unwrap()
        };
        let (a, b) = (full("a"), full("b"));
        let report = inspect_package(&a).unwrap();
        let diff = compare_packages(&a, &b).unwrap();
        assert_eq!(diff.matches("option 8:").count(), 2 * MAX_CONTROLS);
        assert_eq!(diff.matches("license:").count(), 2 * MAX_LINEAGE);
        for text in [report, diff] {
            assert!(text.lines().count() <= 512);
            assert!(text.lines().all(|line| line.len() <= 1024));
        }
    }
}
