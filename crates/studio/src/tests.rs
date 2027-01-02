use crate::*;

#[test]
fn resume_local_preserves_the_draft_identity_and_drops_history() {
    let starter = bundled_project();
    assert!(Editor::resume_local(starter.clone()).is_err());
    let mut draft = Editor::reviewed_remix(&starter, "Test", |_| Ok(true)).unwrap();
    draft.set_poll_title("poll", "Where next?").unwrap();
    let mut copy =
        Editor::resume_local(decode(&export(draft.project()).unwrap()).unwrap()).unwrap();
    assert_eq!(draft.project(), copy.project());
    assert!(copy.undo().is_err());
    copy.set_poll_title("poll", "Changed").unwrap();
    copy.undo().unwrap();
    assert_eq!(draft.project(), copy.project());
}

#[test]
fn remix_preserves_origin_and_preview_is_isolated() {
    let source = bundled_project();
    assert!(Editor::remix(&source, "Me", "wrong", "CC0-1.0").is_err());
    assert!(Editor::remix(&source, "Me", "bundled:community-poll-v1", "wrong").is_err());
    let mut editor = Editor::remix(&source, "Me", "bundled:community-poll-v1", "CC0-1.0").unwrap();
    let second = Editor::remix(&source, "Me", "bundled:community-poll-v1", "CC0-1.0").unwrap();
    assert_ne!(editor.project().id, second.project().id);
    assert_ne!(editor.project().id, source.id);
    assert_eq!(
        editor.project().parent,
        Some(SourceVersion {
            id: source.id.clone(),
            revision: source.revision,
            schema_version: source.version,
        })
    );
    assert!(Editor::remix(
        editor.project(),
        "Me",
        "bundled:community-poll-v1",
        "CC0-1.0"
    )
    .is_err());
    let mut forged = source.clone();
    forged.lineage.push(Attribution {
        project: "other".into(),
        revision: 1,
        author: "Other".into(),
        license: "Unspecified".into(),
        source: "unknown".into(),
    });
    assert!(Editor::remix(&forged, "Me", "bundled:community-poll-v1", "CC0-1.0").is_err());
    let mut altered_license = source.clone();
    altered_license.lineage[0].license = "Unspecified".into();
    assert!(Editor::remix(
        &altered_license,
        "Me",
        "bundled:community-poll-v1",
        "CC0-1.0"
    )
    .is_err());
    editor.set_appearance("New title", "#112233").unwrap();
    editor.set_counter_step("counter", 3).unwrap();
    editor
        .set_poll_options("poll", vec!["A".into(), "B".into()])
        .unwrap();
    assert_eq!(editor.project().lineage[0], source.lineage[0]);
    assert_eq!(editor.project().lineage[1].project, editor.project().id);
    assert_eq!(
        editor.project().lineage[1].revision,
        editor.project().revision
    );
    let mut preview = editor.preview().unwrap();
    preview
        .apply(Action::Increment {
            control: "counter".into(),
        })
        .unwrap();
    preview
        .apply(Action::Vote {
            control: "poll".into(),
            participant: "alice".into(),
            option: 1,
        })
        .unwrap();
    assert_eq!(preview.view().controls[1].value, "3");
    assert_eq!(preview.view().controls[2].value, "A: 0, B: 1");
    let restored = decode(&export(editor.project()).unwrap()).unwrap();
    assert_eq!(
        Session::new(&restored).unwrap().view().controls[1].value,
        "0"
    );
    assert_eq!(source.controls[1], bundled_project().controls[1]);
}

#[test]
fn lineage_must_connect_the_immediate_source_and_current_revision() {
    let source = bundled_project();
    let editor = Editor::reviewed_remix(&source, "Kai", |_| Ok(true)).unwrap();
    let project = editor.project();
    let reject = |mutate: fn(&mut Project)| {
        let mut invalid = project.clone();
        mutate(&mut invalid);
        assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
        assert!(Session::new(&invalid).is_err());
    };
    reject(|p| p.revision += 1);
    reject(|p| p.parent = None);
    reject(|p| p.parent.as_mut().unwrap().revision += 1);
    reject(|p| p.parent.as_mut().unwrap().id = "another".into());
    reject(|p| p.lineage.insert(0, p.lineage[0].clone()));
    reject(|p| p.lineage[1].project = "another".into());
}

#[test]
fn reviewed_remix_checks_all_claims_and_preserves_arbitrary_control_ids() {
    let mut source = bundled_project();
    source.title = "Changed starter".into();
    assert!(Editor::reviewed_remix(&source, "Kai", |_| panic!()).is_err());
    source.id = "example".into();
    source.lineage[0].project = source.id.clone();
    source.lineage[0].source = "offline example".into();
    source.revision = 5;
    source.lineage[0].revision = 5;
    source.controls[0] = Control::Text {
        id: "note".into(),
        label: "First".into(),
    };
    let mut editor = Editor::reviewed_remix(&source, "Kai", |_| Ok(true)).unwrap();
    assert_eq!(editor.project().parent.as_ref().unwrap().revision, 5);
    assert!(editor.set_label("hello", "Missing").is_err());
    assert!(editor.set_label("note", "\x1b").is_err());
    assert_eq!(editor.project().controls, source.controls);
    editor.set_label("note", "Second").unwrap();
    assert_eq!(editor.preview().unwrap().view().controls[0].label, "Second");
    assert!(Editor::reviewed_remix(editor.project(), "Jay", |_| panic!()).is_err());
    editor.offer_cc0();
    let mut conflict = editor.project().clone();
    conflict.lineage[0].license = "Unknown".into();
    assert!(Editor::reviewed_remix(&conflict, "Jay", |_| panic!()).is_err());
    let mut seen = Vec::new();
    let next = Editor::reviewed_remix(editor.project(), "Jay", |claim| {
        seen.push(claim.clone());
        Ok(true)
    })
    .unwrap();
    assert_eq!(seen, editor.project().lineage);
    assert_eq!(next.project().lineage[..2], seen);
    assert_eq!(next.project().lineage[2].license, "Unspecified");
}

#[test]
fn history_is_bounded_and_never_reverts_to_the_source() {
    let mut editor = Editor::reviewed_remix(&bundled_project(), "Me", |_| Ok(true)).unwrap();
    let initial = editor.project().clone();
    assert!(editor.undo().is_err());
    editor.offer_cc0();
    editor.undo().unwrap();
    assert_eq!(editor.project(), &initial);
    editor.redo().unwrap();
    assert_eq!(editor.project().lineage[1].license, "CC0-1.0");
    editor.undo().unwrap();
    for index in 0..=MAX_HISTORY {
        editor.set_label("hello", &index.to_string()).unwrap();
    }
    assert!(editor.redo().is_err());
    for _ in 0..MAX_HISTORY {
        editor.undo().unwrap();
    }
    assert!(editor.undo().is_err());
    assert_eq!(editor.project().controls[0].label(), "0");
    assert_eq!(editor.project().lineage, initial.lineage);
    assert_eq!(editor.project().parent, initial.parent);
    for _ in 0..MAX_HISTORY {
        editor.redo().unwrap();
    }
    assert!(editor.redo().is_err());
    assert_eq!(
        editor.project().controls[0].label(),
        MAX_HISTORY.to_string()
    );
}

#[test]
fn builder_validates_structure_and_preserves_redo_until_a_real_edit() {
    let mut editor = Editor::reviewed_remix(&bundled_project(), "Me", |_| Ok(true)).unwrap();
    editor.remove_control("hello").unwrap();
    editor.remove_control("counter").unwrap();
    assert!(editor.remove_control("poll").is_err());
    editor.undo().unwrap();
    let before = editor.project().clone();
    assert!(editor.move_control("counter", 0).is_err());
    assert!(editor.move_control("poll", usize::MAX).is_err());
    assert!(editor.add_control(before.controls[0].clone()).is_err());
    assert!(editor
        .set_label("counter", &"x".repeat(MAX_TEXT + 1))
        .is_err());
    editor.move_control("counter", 1).unwrap();
    assert_eq!(editor.project(), &before);
    editor.redo().unwrap();
    assert_eq!(editor.project().controls.len(), 1);
    editor.undo().unwrap();
    editor.move_control("counter", 2).unwrap();
    assert!(editor.redo().is_err());
    let text = |index| Control::Text {
        id: format!("name{index}"),
        label: "x".repeat(MAX_TEXT),
    };
    for index in 2..MAX_CONTROLS {
        editor.add_control(text(index)).unwrap();
    }
    assert!(editor.add_control(text(MAX_CONTROLS)).is_err());
    assert_eq!(editor.project().controls.len(), MAX_CONTROLS);
}

#[test]
fn rejects_untrusted_or_unbounded_data() {
    let p = bundled_project();
    let mut json = serde_json::to_value(&p).unwrap();
    json["executable"] = "malicious".into();
    assert!(decode(&serde_json::to_vec(&json).unwrap()).is_err());
    json = serde_json::to_value(&p).unwrap();
    json["capabilities"] = serde_json::json!(["network"]);
    assert!(decode(&serde_json::to_vec(&json).unwrap()).is_err());
    json = serde_json::to_value(&p).unwrap();
    json["controls"][0]["kind"] = "script".into();
    assert!(decode(&serde_json::to_vec(&json).unwrap()).is_err());
    json = serde_json::to_value(&p).unwrap();
    json["version"] = 1.into();
    assert!(decode(&serde_json::to_vec(&json).unwrap()).is_err());
    assert!(decode(&vec![b' '; MAX_PACKAGE_BYTES + 1]).is_err());
    let mut e = Editor::remix(&p, "Me", "bundled:community-poll-v1", "CC0-1.0").unwrap();
    assert!(e.set_counter_step("counter", 0).is_err());
    assert!(e
        .set_poll_options("poll", vec!["A".into(), "A".into()])
        .is_err());
    assert_eq!(e.project().controls, p.controls);
}

#[test]
fn deterministic_votes_and_action_limit() {
    let mut s = Session::new(&bundled_project()).unwrap();
    for option in [0, 1] {
        s.apply(Action::Vote {
            control: "poll".into(),
            participant: "alice".into(),
            option,
        })
        .unwrap();
    }
    assert_eq!(s.view().controls[2].value, "Art: 0, Science: 1");
    assert!(s
        .apply(Action::Vote {
            control: "poll".into(),
            participant: "bad person".into(),
            option: 0
        })
        .is_err());
    for _ in 0..98 {
        s.apply(Action::Increment {
            control: "counter".into(),
        })
        .unwrap();
    }
    assert!(s
        .apply(Action::Increment {
            control: "counter".into()
        })
        .is_err());
}
