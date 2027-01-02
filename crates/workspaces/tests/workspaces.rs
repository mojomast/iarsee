use iarsee_workspaces::{
    Application, BundledTemplate, Error, Panel, Permission, PermissionRequest, PersonalPreferences,
    Resource, Template, Theme, Workspace, WorkspaceId, WorkspaceManifest, MAX_PANELS_PER_REGION,
    MAX_TEMPLATE_BYTES, VERSION,
};
use serde_json::{json, Value};

fn template_json() -> Value {
    serde_json::to_value(BundledTemplate::CreativeStudio.template()).unwrap()
}

#[test]
fn bundled_templates_round_trip_and_activate_their_local_components() {
    for (index, builtin) in [
        BundledTemplate::Classic,
        BundledTemplate::Friends,
        BundledTemplate::CreativeStudio,
        BundledTemplate::Developer,
    ]
    .into_iter()
    .enumerate()
    {
        let template = builtin.template();
        let bytes = template.export_json().unwrap();
        let imported = Template::import_json(&bytes).unwrap();
        assert_eq!(imported, template);
        assert_eq!(imported.export_json().unwrap(), bytes);

        let id = WorkspaceId::new([index as u8 + 1; 16]).unwrap();
        let mut workspace = Workspace::create(id, &imported);
        let manifest = serde_json::to_vec(workspace.manifest()).unwrap();
        let restored: WorkspaceManifest = serde_json::from_slice(&manifest).unwrap();
        assert_eq!(&restored, workspace.manifest());
        assert_eq!(restored.id(), id);
        assert_eq!(restored.revision().get(), 1);
        assert_eq!(restored.template(), template);
        assert!(restored.shared().layout.primary.contains(&Panel::Chat));

        match builtin {
            BundledTemplate::Classic => {
                assert!(workspace.pixel_board().is_none());
                assert!(workspace.checklist().is_none());
            }
            BundledTemplate::CreativeStudio => {
                let board = workspace.pixel_board_mut().unwrap();
                assert_eq!(board.paint(15, 15, 7), Some(()));
                assert_eq!(board.paint(15, 15, 16), None);
                assert_eq!(board.paint(16, 15, 1), None);
                assert_eq!(board.pixel(15, 15), Some(7));
                assert_eq!(board.pixel(15, 16), None);
                assert!(workspace.checklist().is_some());
            }
            BundledTemplate::Developer | BundledTemplate::Friends => {
                let checklist = workspace.checklist_mut().unwrap();
                assert_eq!(checklist.set_item(31, "Ship it", true), Some(()));
                assert_eq!(checklist.set_item(31, &"é".repeat(33), true), None);
                assert_eq!(checklist.set_item(31, "", true), None);
                assert_eq!(checklist.set_item(32, "Out of bounds", false), None);
                assert_eq!(checklist.item(31), Some(("Ship it", true)));
                assert_eq!(checklist.set_item(31, "", false), Some(()));
                assert_eq!(checklist.item(31), None);
                assert!(workspace.pixel_board().is_none());
            }
        }
    }
}

#[test]
fn lifecycle_keeps_local_state_out_of_portable_templates_and_duplicates() {
    let developer = BundledTemplate::Developer.template();
    let classic = BundledTemplate::Classic.template();
    let id = WorkspaceId::new([5; 16]).unwrap();
    let new_id = WorkspaceId::new([6; 16]).unwrap();
    let mut original = Workspace::create(id, &developer);
    original.preferences.theme_override = Some(Theme::Studio);
    original.preferences.compact = true;
    original
        .checklist_mut()
        .unwrap()
        .set_item(0, r"C:\private\contacts", true)
        .unwrap();

    assert_eq!(original.effective_theme(), Theme::Studio);
    assert_eq!(original.manifest().shared().theme, Theme::Terminal);
    assert_eq!(
        original.manifest().template().export_json().unwrap(),
        developer.export_json().unwrap()
    );
    assert!(matches!(original.duplicate(id), Err(Error::ReusedId)));

    original.reset(&classic).unwrap();
    assert_eq!(original.manifest().id(), id);
    assert_eq!(original.manifest().revision().get(), 2);
    assert_eq!(original.manifest().template(), classic);
    assert_eq!(original.effective_theme(), Theme::Studio);
    assert!(original.checklist().is_none());
    original.reset(&classic).unwrap();
    assert_eq!(original.manifest().revision().get(), 2);

    original.reset(&developer).unwrap();
    let duplicate = original.duplicate(new_id).unwrap();
    assert_eq!(duplicate.manifest().id(), new_id);
    assert_eq!(duplicate.manifest().revision().get(), 1);
    assert_eq!(duplicate.manifest().template(), developer);
    assert_eq!(duplicate.preferences, PersonalPreferences::default());
    assert_eq!(duplicate.checklist().unwrap().item(0), None);
    assert_eq!(
        original.checklist().unwrap().item(0),
        Some((r"C:\private\contacts", true))
    );
}

#[test]
fn import_rejects_oversized_ambiguous_and_unrecognized_data() {
    assert!(matches!(
        Template::import_json(&vec![b' '; MAX_TEMPLATE_BYTES + 1]),
        Err(Error::TemplateTooLarge)
    ));
    let mut at_limit = BundledTemplate::Classic.template().export_json().unwrap();
    at_limit.resize(MAX_TEMPLATE_BYTES, b' ');
    assert!(Template::import_json(&at_limit).is_ok());
    let shared = &template_json()["shared"];
    let duplicate_field =
        format!(r#"{{"version":{VERSION},"version":{VERSION},"shared":{shared}}}"#);
    assert!(Template::import_json(duplicate_field.as_bytes()).is_err());
    assert!(Template::import_json(b"{").is_err());
    assert!(Template::import_json(&[0xff]).is_err());

    for key in [
        "id",
        "revision",
        "preferences",
        "contacts",
        "path",
        "grants",
    ] {
        let mut value = template_json();
        value[key] = json!("private data");
        assert!(Template::import_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    let mut trailing = BundledTemplate::Classic.template().export_json().unwrap();
    trailing.extend_from_slice(b"{}");
    assert!(Template::import_json(&trailing).is_err());

    let mut value = template_json();
    value["version"] = json!(VERSION + 1);
    assert!(Template::import_json(&serde_json::to_vec(&value).unwrap()).is_err());
    for (key, invalid) in [
        ("contacts", json!(["#private"])),
        ("resources", json!(["https://example.invalid/plugin"])),
        (
            "layout",
            json!({"primary": ["chat"], "secondary": [], "path": "/tmp"}),
        ),
        (
            "layout",
            json!({"primary": [{"application": "shell"}], "secondary": []}),
        ),
        (
            "layout",
            json!({"primary": [{"application": "pixel_board", "url": "https://example.invalid"}], "secondary": []}),
        ),
        (
            "permission_requests",
            json!([{"application": "pixel_board", "permission": "edit_shared_content", "granted": true}]),
        ),
    ] {
        let mut value = template_json();
        value["shared"][key] = invalid;
        assert!(Template::import_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
}

#[test]
fn validation_checks_layout_bounds_duplicates_and_permission_targets() {
    let mut shared = BundledTemplate::CreativeStudio.template().shared().clone();
    let request = PermissionRequest {
        application: Application::PixelBoard,
        permission: Permission::EditSharedContent,
    };
    shared.permission_requests.push(request);
    let template = Template::new(shared.clone()).unwrap();
    assert_eq!(
        Template::import_json(&template.export_json().unwrap()).unwrap(),
        template
    );

    shared.permission_requests.push(request);
    assert!(Template::new(shared).is_err());

    let mut shared = template.shared().clone();
    shared.layout.primary.pop();
    assert!(Template::new(shared.clone()).is_err());
    assert!(Template::import_json(
        &serde_json::to_vec(&json!({
            "version": VERSION, "shared": shared
        }))
        .unwrap()
    )
    .is_err());

    let mut shared = template.shared().clone();
    shared.layout.secondary.push(Panel::Chat);
    assert!(Template::new(shared).is_err());

    let mut shared = template.shared().clone();
    shared.layout.primary.clear();
    assert!(Template::new(shared).is_err());

    let mut shared = template.shared().clone();
    shared
        .layout
        .primary
        .resize(MAX_PANELS_PER_REGION + 1, Panel::Chat);
    assert!(Template::new(shared).is_err());

    let mut shared = template.shared().clone();
    shared.resources.push(Resource::ChatHelp);
    assert!(Template::new(shared).is_err());
}

#[test]
fn manifest_rejects_invalid_metadata_and_reset_is_atomic_on_revision_overflow() {
    let classic = BundledTemplate::Classic.template();
    let developer = BundledTemplate::Developer.template();
    let id = WorkspaceId::new([1; 16]).unwrap();
    assert!(matches!(WorkspaceId::new([0; 16]), Err(Error::InvalidId)));
    let workspace = Workspace::create(id, &classic);
    let value = serde_json::to_value(workspace.manifest()).unwrap();
    for (key, invalid) in [
        ("version", json!(VERSION + 1)),
        ("revision", json!(0)),
        ("id", json!([0; 16].to_vec())),
        ("preferences", json!({})),
        ("shared", json!({"unexpected": true})),
    ] {
        let mut invalid_manifest = value.clone();
        invalid_manifest[key] = invalid;
        assert!(serde_json::from_value::<WorkspaceManifest>(invalid_manifest).is_err());
    }
    let mut at_limit = value;
    at_limit["revision"] = json!(u32::MAX);
    let manifest: WorkspaceManifest = serde_json::from_value(at_limit).unwrap();
    let mut workspace = Workspace::from_manifest(manifest.clone());
    assert!(matches!(
        workspace.reset(&developer),
        Err(Error::RevisionExhausted)
    ));
    assert_eq!(workspace.manifest(), &manifest);
    assert!(workspace.reset(&classic).is_ok());
}
