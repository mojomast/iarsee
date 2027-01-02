//! Editing a complete, inert Studio document in a text buffer.
use crate::{decode, export, Control, Editor, Project};
use std::collections::BTreeSet;

/// Return the validated, size-checked JSON shown in the source editor.
/// Keep this exact string as the base and edit a separate copy.
pub fn source_json(project: &Project) -> Result<String, String> {
    String::from_utf8(export(project)?).map_err(|_| "invalid source encoding".into())
}

/// Apply one edit against the snapshot returned by [`source_json`].
/// Refresh the base after a successful edit, undo, or redo. A formatting-only
/// change is a no-op. Control order and content can change, but IDs must stay.
pub fn apply_source(editor: &mut Editor, base: &str, edited: &str) -> Result<(), String> {
    let next = preview_source(editor.project(), base, edited)?;
    editor.commit(next)
}

/// Build an inert candidate, using the same checks as Apply. The caller must
/// still recheck the exact base at commit time, even for the same revision.
pub fn preview_source(current: &Project, base: &str, edited: &str) -> Result<Project, String> {
    // Ordinary edits do not advance the project's revision.
    if source_json(current)? != base {
        return Err("project changed; reload the source before applying edits".into());
    }
    let next = decode(edited.as_bytes()).map_err(|message| match message.as_str() {
        "invalid counter step" => "Counter step must be an integer from 1 to 100.".into(),
        "invalid poll options" => {
            "Polls need 2–8 distinct, nonempty options of at most 160 bytes each.".into()
        }
        "invalid or duplicate control" => {
            "Keep control IDs unique and labels nonempty (maximum 160 bytes).".into()
        }
        _ => message,
    })?;
    // Serde can also read structs as positional arrays and infer missing
    // optional fields. Require the complete named document shown to the user.
    let document: serde_json::Value =
        serde_json::from_str(edited).map_err(|_| "invalid source document")?;
    if document != serde_json::to_value(&next).map_err(|_| "invalid source document")? {
        return Err("expected a complete project with named fields".into());
    }
    if next.version != current.version
        || next.id != current.id
        || next.revision != current.revision
        || next.parent != current.parent
        || next.lineage != current.lineage
    {
        return Err(
            "schema, project identity, revision, parent and attribution are read-only".into(),
        );
    }
    if control_ids(&next) != control_ids(current) {
        return Err("control IDs cannot be added, removed or renamed in source".into());
    }
    // Recheck the size in exported form before recording a single history entry.
    export(&next)?;
    Ok(next)
}

fn control_ids(project: &Project) -> BTreeSet<&str> {
    project.controls.iter().map(Control::id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bundled_project, MAX_CONTROLS, MAX_PACKAGE_BYTES};
    use serde_json::json;

    fn editor() -> Editor {
        Editor::reviewed_remix(&bundled_project(), "Sam", |_| Ok(true)).unwrap()
    }

    #[test]
    fn preview_is_inert_and_apply_rechecks_the_base() {
        let mut editor = editor();
        let base = source_json(editor.project()).unwrap();
        let edited = base.replace("Cheers", "Claps");
        let preview = preview_source(editor.project(), &base, &edited).unwrap();
        assert_ne!(&preview, editor.project());
        assert!(editor.undo().is_err());
        editor.set_counter_step("counter", 7).unwrap();
        assert!(apply_source(&mut editor, &base, &edited).is_err());
        editor.undo().unwrap();
        apply_source(&mut editor, &base, &edited).unwrap();
        assert_eq!(editor.project(), &preview);
    }

    #[test]
    fn preview_errors_are_actionable_and_do_not_echo_input() {
        let editor = editor();
        let p = editor.project();
        let base = source_json(p).unwrap();
        let bad = base.replacen('{', "{\n\"private value\":1,", 1);
        let message = preview_source(p, &base, &bad).unwrap_err();
        assert!(message.contains("line 2, column"));
        assert!(!message.contains("private"));
        let bad = base.replace("\"step\": 1", "\"step\": 0");
        assert!(preview_source(p, &base, &bad)
            .unwrap_err()
            .contains("1 to 100"));
        assert!(preview_source(p, &base, &" ".repeat(MAX_PACKAGE_BYTES + 1)).is_err());
    }

    #[test]
    fn source_changes_form_one_undoable_edit() {
        let mut editor = editor();
        let before = editor.project().clone();
        let base = source_json(&before).unwrap();
        assert_eq!(decode(base.as_bytes()).unwrap(), before);
        let mut edited = serde_json::to_value(&before).unwrap();
        edited["title"] = json!("Café");
        edited["accent"] = json!("#abcdef");
        edited["controls"][0]["label"] = json!("Welcome");
        edited["controls"][1]["step"] = json!(7);
        edited["controls"][2]["options"] = json!(["Red", "Blue"]);
        edited["controls"].as_array_mut().unwrap().reverse();
        let text = edited.to_string();
        apply_source(&mut editor, &base, &text).unwrap();
        let after = decode(text.as_bytes()).unwrap();
        assert_eq!(editor.project(), &after);
        editor.undo().unwrap();
        assert_eq!(editor.project(), &before);
        assert!(editor.undo().is_err());
        editor.redo().unwrap();
        assert_eq!(editor.project(), &after);
    }

    #[test]
    fn even_valid_replacements_cannot_change_protected_fields() {
        let mut editor = editor();
        let before = editor.project().clone();
        let base = source_json(&before).unwrap();
        let mut reject = |change: fn(&mut Project)| {
            let mut next = before.clone();
            change(&mut next);
            let edited = source_json(&next).unwrap();
            assert!(apply_source(&mut editor, &base, &edited).is_err());
            assert_eq!(editor.project(), &before);
        };
        reject(|p| p.lineage[0].author = "Someone else".into());
        reject(|p| p.lineage[1].license = "CC0-1.0".into());
        reject(|p| {
            p.id = "another".into();
            p.lineage[1].project = p.id.clone();
        });
        reject(|p| {
            p.revision += 1;
            p.lineage[1].revision = p.revision;
        });
        reject(|p| {
            p.parent.as_mut().unwrap().revision += 1;
            p.lineage[0].revision += 1;
        });
        reject(|p| {
            p.controls.remove(0);
        });
        reject(|p| {
            p.controls.push(Control::Text {
                id: "extra".into(),
                label: "Extra".into(),
            });
        });
        reject(|p| {
            p.controls[0] = Control::Text {
                id: "renamed".into(),
                label: "Hello".into(),
            };
        });
        assert!(editor.undo().is_err());
    }

    #[test]
    fn stale_source_cannot_overwrite_an_intervening_edit() {
        let mut editor = editor();
        let base = source_json(editor.project()).unwrap();
        let edited = base.replace("Cheers", "Claps");
        editor.set_label("hello", "New greeting").unwrap();
        let current = editor.project().clone();
        assert!(apply_source(&mut editor, &base, &edited).is_err());
        assert_eq!(editor.project(), &current);
        editor.undo().unwrap();
        apply_source(&mut editor, &base, &edited).unwrap();
        assert!(editor.redo().is_err());
    }

    #[test]
    fn incomplete_invalid_and_unchanged_buffers_preserve_redo() {
        let mut editor = editor();
        editor.set_counter_step("counter", 3).unwrap();
        let redo = editor.project().clone();
        editor.undo().unwrap();
        let before = editor.project().clone();
        let base = source_json(&before).unwrap();
        let mut positional = serde_json::to_value(&before).unwrap();
        positional["parent"] = json!(["community-poll", 1, 2]);
        let mut missing = serde_json::to_value(&before).unwrap();
        missing.as_object_mut().unwrap().remove("controls");
        let mut padded = base.clone();
        padded.push_str(&" ".repeat(MAX_PACKAGE_BYTES - base.len()));
        for bad in [
            String::new(),
            base[..base.len() - 1].into(),
            format!("{base} {{}}"),
            format!("{padded} "),
            positional.to_string(),
            missing.to_string(),
            base.replacen('{', r#"{"script":"run","#, 1),
            base.replacen('{', r#"{"title":"duplicate","#, 1),
            base.replace(r#""step": 1"#, r#""step": 0"#),
            base.replace("Science", "Art"),
            base.replace("hello", "counter"),
            base.replace("Cheers", r"bad\u0000label"),
        ] {
            assert!(apply_source(&mut editor, &base, &bad).is_err());
            assert_eq!(editor.project(), &before);
        }
        apply_source(&mut editor, &base, &padded).unwrap();
        editor.redo().unwrap();
        assert_eq!(editor.project(), &redo);
    }

    #[test]
    fn compact_input_must_still_fit_after_export() {
        let mut editor = editor();
        for i in editor.project().controls.len()..MAX_CONTROLS {
            editor
                .add_control(Control::Text {
                    id: format!("item{i}"),
                    label: "Item".into(),
                })
                .unwrap();
        }
        let before = editor.project().clone();
        let base = source_json(&before).unwrap();
        let mut next = before.clone();
        for control in &mut next.controls {
            *control = Control::Poll {
                id: control.id().into(),
                label: "x".repeat(80),
                options: (0..8).map(|i| format!("{i}{}", "\"".repeat(155))).collect(),
            };
        }
        let edited = serde_json::to_string(&next).unwrap();
        assert_eq!(decode(edited.as_bytes()).unwrap(), next);
        assert!(source_json(&next).is_err());
        assert!(apply_source(&mut editor, &base, &edited).is_err());
        assert_eq!(editor.project(), &before);
    }
}
