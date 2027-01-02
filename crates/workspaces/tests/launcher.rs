#![cfg(not(target_family = "wasm"))]

use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, Checklist, LaunchError, Launcher, Panel, Permission,
    PermissionRequest, PersonalPreferences, PixelBoard, Placement, Surface, Template, Theme,
    Widget, WindowBounds, SEALED_BYTES,
};

const BOARD: Panel = Panel::Application(Application::PixelBoard);
const LIST: Panel = Panel::Application(Application::Checklist);
const WINDOW: WindowBounds = WindowBounds {
    x: -800,
    y: 30,
    width: 720,
    height: 480,
};

fn studio() -> Launcher {
    Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap()
}

fn list(launcher: &mut Launcher) -> &mut Checklist {
    let Surface::Checklist(list) = launcher.launch(LIST).unwrap() else {
        panic!()
    };
    list
}

#[test]
fn earlier_studio_exports_keep_the_original_tool_selection() {
    let old = br#"{
        "version":1,
        "shared":{
            "layout":{
                "primary":["chat",{"application":"pixel_board"}],
                "secondary":[{"widget":"channel_list"}]
            },
            "theme":"studio",
            "resources":["chat_help","pixel_board_help"],
            "permission_requests":[]
        }
    }"#;
    let mut local = Launcher::import_json(old).unwrap();
    assert_eq!(local.entries().count(), 3);
    assert!(matches!(local.launch(LIST), Err(LaunchError::MissingPanel)));
    assert!(matches!(
        local.launch(BOARD),
        Err(LaunchError::ReviewRequired)
    ));
    assert_eq!(
        local.export_json().unwrap(),
        Template::import_json(old).unwrap().export_json().unwrap()
    );
}

#[test]
fn friends_has_host_chat_members_and_a_separately_reviewed_list() {
    let mut local = Launcher::new(&BundledTemplate::Friends.template()).unwrap();
    assert!(matches!(local.launch(Panel::Chat), Ok(Surface::Chat)));
    let members = Panel::Widget(Widget::MemberList);
    assert!(matches!(
        local.launch(members),
        Ok(Surface::Widget(Widget::MemberList))
    ));
    assert!(matches!(
        local.launch(LIST),
        Err(LaunchError::ReviewRequired)
    ));
    assert_eq!(
        local.review(Application::PixelBoard, AppReview::Enabled),
        Err(LaunchError::MissingPanel)
    );
    assert!(matches!(
        local.launch(BOARD),
        Err(LaunchError::MissingPanel)
    ));
    local
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    list(&mut local).set_item(1, "Picnic", false).unwrap();
    local
        .review(Application::Checklist, AppReview::Declined)
        .unwrap();
    assert!(matches!(local.launch(LIST), Err(LaunchError::Declined)));
}

#[test]
fn imports_and_duplicates_start_clean_with_independent_decisions() {
    let mut local = studio();
    local.place(LIST, Placement::Detached(WINDOW)).unwrap();
    let personal = local.entries().collect::<Vec<_>>();

    // Publish a different docking order while keeping the sender's detached list.
    let channels = Panel::Widget(Widget::ChannelList);
    let mut shared = local.manifest().shared().clone();
    shared.layout.primary = vec![LIST, Panel::Chat];
    shared.layout.secondary = vec![BOARD, channels];
    shared.permission_requests.push(PermissionRequest {
        application: Application::Checklist,
        permission: Permission::EditSharedContent,
    });
    let published = Template::new(shared).unwrap();
    local.update_shared(&published).unwrap();
    assert_eq!(local.manifest().revision().get(), 2);
    assert_eq!(local.entries().collect::<Vec<_>>(), personal);
    local
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    assert!(matches!(
        local.launch(BOARD),
        Err(LaunchError::ReviewRequired)
    ));
    local
        .review(Application::PixelBoard, AppReview::Declined)
        .unwrap();
    list(&mut local).set_item(0, "private label", true).unwrap();
    local.preferences_mut().compact = true;
    let bytes = local.export_json().unwrap();
    assert_eq!(bytes, published.export_json().unwrap());
    let mut duplicate = local.duplicate().unwrap();
    let mut imported = Launcher::import_json(&bytes).unwrap();
    assert_ne!(duplicate.manifest().id(), imported.manifest().id());
    for clean in [&mut duplicate, &mut imported] {
        assert_ne!(clean.manifest().id(), local.manifest().id());
        assert_eq!(clean.manifest().revision().get(), 1);
        assert_eq!(clean.preferences(), &PersonalPreferences::default());
        assert_eq!(
            clean
                .entries()
                .map(|e| (e.panel, e.placement, e.review))
                .collect::<Vec<_>>(),
            [
                (LIST, Placement::Primary(0), Some(AppReview::Pending)),
                (Panel::Chat, Placement::Primary(1), None),
                (BOARD, Placement::Secondary(0), Some(AppReview::Pending)),
                (channels, Placement::Secondary(1), None),
            ]
        );
        for panel in [LIST, BOARD] {
            assert!(matches!(
                clean.launch(panel),
                Err(LaunchError::ReviewRequired)
            ));
        }
        clean
            .review(Application::Checklist, AppReview::Enabled)
            .unwrap();
        assert_eq!(list(clean).item(0), None);
        assert_eq!(clean.export_json().unwrap(), bytes);
    }
    imported.place(LIST, Placement::Secondary(0)).unwrap();
    imported
        .review(Application::Checklist, AppReview::Declined)
        .unwrap();
    assert!(matches!(imported.launch(LIST), Err(LaunchError::Declined)));
    assert_eq!(imported.export_json().unwrap(), bytes);
    assert_eq!(list(&mut duplicate).item(0), None);
    for (instance, expected) in [
        (&local, Placement::Detached(WINDOW)),
        (&duplicate, Placement::Primary(0)),
        (&imported, Placement::Secondary(0)),
    ] {
        let entry = instance.entries().find(|e| e.panel == LIST).unwrap();
        assert_eq!(entry.placement, expected);
    }
    assert!(matches!(local.launch(BOARD), Err(LaunchError::Declined)));
    assert_eq!(list(&mut local).item(0), Some(("private label", true)));
}

#[test]
fn placements_are_transactional_personal_and_reversible() {
    let mut local = studio();
    let initial: Vec<_> = local.entries().collect();
    let shared = local.export_json().unwrap();
    local.place(BOARD, Placement::Primary(0)).unwrap();
    assert_eq!(local.entries().next().unwrap().panel, BOARD);
    local.place(BOARD, Placement::Secondary(1)).unwrap();
    local.place(BOARD, Placement::Detached(WINDOW)).unwrap();
    let detached: Vec<_> = local.entries().collect();
    assert_eq!(detached.len(), initial.len());
    assert_eq!(
        detached.last().unwrap().placement,
        Placement::Detached(WINDOW)
    );
    for invalid in [
        Placement::Secondary(usize::MAX),
        Placement::Detached(WindowBounds { width: 0, ..WINDOW }),
        Placement::Detached(WindowBounds {
            y: i32::MIN,
            ..WINDOW
        }),
    ] {
        assert_eq!(
            local.place(BOARD, invalid),
            Err(LaunchError::InvalidPlacement)
        );
        assert_eq!(local.entries().collect::<Vec<_>>(), detached);
    }
    assert_eq!(local.export_json().unwrap(), shared);
    local.place(BOARD, Placement::Primary(1)).unwrap();
    assert_eq!(local.entries().collect::<Vec<_>>(), initial);
    local.place(Panel::Chat, Placement::Secondary(0)).unwrap();
    local.reset_layout();
    assert_eq!(local.entries().collect::<Vec<_>>(), initial);
    assert_eq!(local.manifest().revision().get(), 1);
}

#[test]
fn shared_changes_revoke_reviews_but_keep_compatible_personal_choices() {
    let mut local = studio();
    local.preferences_mut().theme_override = Some(Theme::Terminal);
    local
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    local.place(LIST, Placement::Detached(WINDOW)).unwrap();
    let mut shared = local.manifest().shared().clone();
    shared.theme = Theme::Classic;
    local
        .update_shared(&Template::new(shared).unwrap())
        .unwrap();
    assert_eq!(local.manifest().revision().get(), 2);
    assert_eq!(local.effective_theme(), Theme::Terminal);
    assert_eq!(
        local.entries().last().unwrap().placement,
        Placement::Detached(WINDOW)
    );
    assert!(matches!(
        local.launch(LIST),
        Err(LaunchError::ReviewRequired)
    ));
    local
        .update_shared(&BundledTemplate::Classic.template())
        .unwrap();
    assert!(matches!(local.launch(LIST), Err(LaunchError::MissingPanel)));
    assert_eq!(local.entries().count(), 3);
}

fn private_studio() -> Launcher {
    let mut local = studio();
    for app in [Application::PixelBoard, Application::Checklist] {
        local.review(app, AppReview::Enabled).unwrap();
    }
    let Surface::PixelBoard(board) = local.launch(BOARD).unwrap() else {
        panic!()
    };
    board.paint(9, 12, 15).unwrap();
    list(&mut local).set_item(31, "private task", true).unwrap();
    local.preferences_mut().compact = true;
    local.preferences_mut().theme_override = Some(Theme::Classic);
    local.place(BOARD, Placement::Detached(WINDOW)).unwrap();
    local.place(LIST, Placement::Primary(0)).unwrap();
    local
}

#[test]
fn studio_exports_only_public_suggestions_before_and_after_protected_reload() {
    let public = BundledTemplate::CreativeStudio.template();
    let expected = public.export_json().unwrap();
    let defaults = studio().entries().collect::<Vec<_>>();
    let local = private_studio();
    let mut ids = std::collections::HashSet::from([local.manifest().id()]);
    let key = [17; 32];
    let mut restored = Launcher::open(&key, &local.seal(&key).unwrap()).unwrap();
    assert_eq!(restored.export_json().unwrap(), expected);
    for app in [Application::PixelBoard, Application::Checklist] {
        restored.review(app, AppReview::Enabled).unwrap();
    }
    assert!(restored.entries().eq(local.entries()));

    for (source, import_key) in [(&local, [18; 32]), (&restored, [19; 32])] {
        let exported = source.export_json().unwrap();
        assert_eq!(exported, expected);
        let mut imported = Launcher::import_json(&exported).unwrap();
        let id = imported.manifest().id();
        assert!(ids.insert(id), "each import must create a fresh identity");

        let check_clean = |launcher: &mut Launcher| {
            assert_eq!(launcher.manifest().id(), id);
            assert_eq!(launcher.manifest().revision().get(), 1);
            assert_eq!(launcher.preferences(), &PersonalPreferences::default());
            assert_eq!(launcher.effective_theme(), public.shared().theme);
            assert_eq!(launcher.entries().collect::<Vec<_>>(), defaults);
            for app in [Application::PixelBoard, Application::Checklist] {
                assert!(matches!(
                    launcher.launch(Panel::Application(app)),
                    Err(LaunchError::ReviewRequired)
                ));
                launcher.review(app, AppReview::Enabled).unwrap();
            }
            let Surface::PixelBoard(board) = launcher.launch(BOARD).unwrap() else {
                panic!()
            };
            for y in 0..PixelBoard::SIDE {
                for x in 0..PixelBoard::SIDE {
                    assert_eq!(board.pixel(x, y), Some(0));
                }
            }
            let checklist = list(launcher);
            assert!((0..Checklist::SLOTS).all(|slot| checklist.item(slot).is_none()));
        };
        check_clean(&mut imported);
        let sealed = imported.seal(&import_key).unwrap();
        check_clean(&mut Launcher::open(&import_key, &sealed).unwrap());
    }
}

#[test]
fn authenticated_snapshot_restores_both_models_and_layout_without_review_decisions() {
    let local = private_studio();
    let key = [42; 32];
    let sealed = local.seal(&key).unwrap();
    assert_eq!(sealed.len(), SEALED_BYTES);
    assert_ne!(sealed, local.seal(&key).unwrap());
    for needle in [
        b"private task".as_slice(),
        b"manifest",
        b"pixel_board",
        b"compact",
        &key,
    ] {
        assert!(!sealed.windows(needle.len()).any(|w| w == needle));
    }
    assert!(Launcher::import_json(&sealed).is_err());
    let mut restored = Launcher::open(&key, &sealed).unwrap();
    assert_eq!(restored.manifest(), local.manifest());
    assert_eq!(restored.preferences(), local.preferences());
    assert_eq!(
        restored.entries().last().unwrap().placement,
        Placement::Detached(WINDOW)
    );
    for panel in [BOARD, LIST] {
        assert!(matches!(
            restored.launch(panel),
            Err(LaunchError::ReviewRequired)
        ));
    }
    restored
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    assert_eq!(list(&mut restored).item(31), Some(("private task", true)));
    restored
        .review(Application::PixelBoard, AppReview::Enabled)
        .unwrap();
    let Surface::PixelBoard(board) = restored.launch(BOARD).unwrap() else {
        panic!()
    };
    assert_eq!(board.pixel(9, 12), Some(15));
    assert!(Launcher::open(&[43; 32], &sealed).is_err());
    assert!(Launcher::open(&key, &sealed[1..]).is_err());
    for i in [0, SEALED_BYTES / 2, SEALED_BYTES - 1] {
        let mut damaged = sealed.clone();
        damaged[i] ^= 1;
        assert!(matches!(
            Launcher::open(&key, &damaged),
            Err(LaunchError::ProtectedState)
        ));
    }
}

#[test]
fn maximum_escaped_labels_fit_the_same_protected_size_as_an_empty_workspace() {
    let mut local = studio();
    local
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    let label = "\0".repeat(Checklist::LABEL_BYTES);
    for slot in 0..Checklist::SLOTS {
        list(&mut local).set_item(slot, &label, true).unwrap();
    }
    for panel in local.entries().map(|e| e.panel).collect::<Vec<_>>() {
        local.place(panel, Placement::Detached(WINDOW)).unwrap();
    }
    let key = [88; 32];
    let sealed = local.seal(&key).unwrap();
    assert_eq!(sealed.len(), studio().seal(&key).unwrap().len());
    let mut restored = Launcher::open(&key, &sealed).unwrap();
    restored
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    assert_eq!(list(&mut restored).item(31), Some((label.as_str(), true)));
}
