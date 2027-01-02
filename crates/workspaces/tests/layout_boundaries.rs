use iarsee_workspaces::{BundledTemplate, PersonalLayout, Template, WindowRect};

const LEFT: WindowRect = WindowRect {
    x: -12_345,
    y: -6_789,
    width: 640,
    height: 480,
};
const ABOVE: WindowRect = WindowRect {
    y: -543_210,
    ..LEFT
};

#[test]
fn personal_records_and_portable_templates_reject_each_other_and_mixed_input() {
    for preset in [
        BundledTemplate::Classic,
        BundledTemplate::Friends,
        BundledTemplate::CreativeStudio,
        BundledTemplate::Developer,
    ] {
        let template = preset.template();
        let json = template.export_json().unwrap();
        assert_eq!(Template::import_json(&json).unwrap(), template);
        assert!(PersonalLayout::decode(&json).is_err());

        for board in [None, Some(LEFT)] {
            for checklist in [None, Some(ABOVE)] {
                let layout = PersonalLayout {
                    preset,
                    board,
                    checklist,
                };
                let record = layout.encode();
                assert_eq!(PersonalLayout::decode(&record), Ok(layout));
                assert!(Template::import_json(&record).is_err());
                #[cfg(not(target_family = "wasm"))]
                assert!(iarsee_workspaces::Launcher::import_json(&record).is_err());

                for mixed in [[&json[..], &record].concat(), [&record[..], &json].concat()] {
                    assert!(Template::import_json(&mixed).is_err());
                    assert!(PersonalLayout::decode(&mixed).is_err());
                }
            }
        }
    }
}

#[test]
fn template_json_cannot_embed_personal_fields() {
    let template = BundledTemplate::CreativeStudio.template();
    for path in ["", "/shared", "/shared/layout"] {
        for (field, value) in [
            ("preset", serde_json::json!("friends")),
            (
                "board",
                serde_json::json!({"x": LEFT.x, "y": LEFT.y, "width": 640, "height": 480}),
            ),
            ("checklist", serde_json::Value::Null),
        ] {
            let mut doc = serde_json::to_value(&template).unwrap();
            doc.pointer_mut(path).unwrap()[field] = value;
            assert!(Template::import_json(&serde_json::to_vec(&doc).unwrap()).is_err());
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn only_template_bytes_cross_between_profiles() {
    use iarsee_workspaces::{
        AppReview, Application, LaunchError, Launcher, Panel, Permission, PermissionRequest,
        PersonalPreferences, Placement, Surface, WindowBounds,
    };

    // Model the sender's two private slots independently of its public Studio template.
    let personal = PersonalLayout {
        preset: BundledTemplate::Friends,
        board: Some(LEFT),
        checklist: Some(ABOVE),
    };
    let record = personal.encode();
    let mut shared = BundledTemplate::CreativeStudio.template().shared().clone();
    shared.permission_requests.push(PermissionRequest {
        application: Application::Checklist,
        permission: Permission::EditSharedContent,
    });
    let public = Template::new(shared).unwrap();
    let mut sender = Launcher::new(&public).unwrap();
    let board = Panel::Application(Application::PixelBoard);
    let list = Panel::Application(Application::Checklist);
    let detached = Placement::Detached(WindowBounds {
        x: LEFT.x,
        y: LEFT.y,
        width: 640,
        height: 480,
    });
    sender.place(board, detached).unwrap();
    sender.preferences_mut().compact = true;
    sender
        .review(Application::PixelBoard, AppReview::Declined)
        .unwrap();
    sender
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    let Surface::Checklist(items) = sender.launch(list).unwrap() else {
        panic!()
    };
    items.set_item(17, "sender only", true).unwrap();

    let key = [37; 32];
    let sealed = sender.seal(&key).unwrap();
    let transfer = sender.export_json().unwrap();
    assert_eq!(transfer, public.export_json().unwrap());
    assert!(PersonalLayout::decode(&transfer).is_err());
    assert!(PersonalLayout::decode(&sealed).is_err());
    assert!(Template::import_json(&sealed).is_err());
    assert!(Launcher::open(&key, &record).is_err());
    assert!(Launcher::open(&key, &transfer).is_err());

    // The recipient receives only the JSON, with no saved layout or workspace.
    let mut recipient = Launcher::import_json(&transfer).unwrap();
    assert_ne!(recipient.manifest().id(), sender.manifest().id());
    assert_eq!(recipient.manifest().revision().get(), 1);
    assert_eq!(recipient.manifest().shared(), public.shared());
    assert_eq!(recipient.preferences(), &PersonalPreferences::default());
    assert!(recipient
        .entries()
        .eq(Launcher::new(&public).unwrap().entries()));

    let mut reopened = Launcher::open(&key, &sealed).unwrap();
    assert_eq!(PersonalLayout::decode(&record), Ok(personal));
    assert_eq!(reopened.manifest().id(), sender.manifest().id());
    assert!(reopened
        .entries()
        .any(|e| e.panel == board && e.placement == detached));
    for (launcher, expected) in [
        (&mut recipient, None),
        (&mut reopened, Some(("sender only", true))),
    ] {
        for panel in [board, list] {
            assert!(matches!(
                launcher.launch(panel),
                Err(LaunchError::ReviewRequired)
            ));
        }
        launcher
            .review(Application::Checklist, AppReview::Enabled)
            .unwrap();
        let Surface::Checklist(items) = launcher.launch(list).unwrap() else {
            panic!()
        };
        assert_eq!(items.item(17), expected);
        assert_eq!(launcher.export_json().unwrap(), transfer);
    }

    // A fresh profile saves its own default presentation and uses a separate key.
    let recipient_record = PersonalLayout::default().encode();
    let recipient_key = [83; 32];
    let recipient_sealed = recipient.seal(&recipient_key).unwrap();
    assert!(Launcher::open(&recipient_key, &sealed).is_err());
    assert!(Launcher::open(&key, &recipient_sealed).is_err());
    let restored = PersonalLayout::decode(&recipient_record).unwrap();
    assert_eq!(restored.preset, BundledTemplate::Classic);
    assert_eq!((restored.board, restored.checklist), (None, None));
    let mut restored = Launcher::open(&recipient_key, &recipient_sealed).unwrap();
    assert_eq!(restored.manifest(), recipient.manifest());
    assert!(matches!(
        restored.launch(list),
        Err(LaunchError::ReviewRequired)
    ));
}
