use crate::*;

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
fn rejects_untrusted_or_unbounded_data() {
    let p = bundled_project();
    let mut json = serde_json::to_value(&p).unwrap();
    json["executable"] = "malicious".into();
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
