use iarsee_workspaces::{
    Application, BundledTemplate, Error, Panel, Permission, PixelBoard, RecipePosition, Template,
    Theme, Widget, WorkspaceRecipe, MAX_TEMPLATE_BYTES,
};
use serde_json::json;

const BOARD: Panel = Panel::Application(Application::PixelBoard);
const CHANNELS: Panel = Panel::Widget(Widget::ChannelList);

#[test]
fn presets_preview_and_export_as_plain_v1_templates() {
    for preset in [
        BundledTemplate::Classic,
        BundledTemplate::Friends,
        BundledTemplate::CreativeStudio,
        BundledTemplate::Developer,
    ] {
        let recipe = WorkspaceRecipe::from_preset(preset);
        let original = preset.template();
        assert_eq!(recipe.preview(), original.shared());
        assert!(!recipe.can_revert());
        assert_eq!(
            recipe.export_json().unwrap(),
            original.export_json().unwrap()
        );
    }
}

#[test]
fn editing_an_older_v1_keeps_its_tools_resources_and_requests() {
    let old = br#"{"version":1,"shared":{
        "layout":{"primary":["chat",{"application":"pixel_board"}],
                  "secondary":[{"widget":"channel_list"}]},
        "theme":"studio","resources":["pixel_board_help","chat_help"],
        "permission_requests":[{"application":"pixel_board","permission":"edit_shared_content"}]
    }}"#;
    let original = Template::import_json(old).unwrap();
    let mut recipe = WorkspaceRecipe::import_json(old).unwrap();
    assert_eq!(recipe.template(), &original);
    assert!(recipe.set_theme(Theme::Terminal).unwrap());
    assert!(recipe
        .move_panel(BOARD, RecipePosition::Primary(0))
        .unwrap());
    assert_eq!(recipe.preview().layout.primary, [BOARD, Panel::Chat]);
    assert!(recipe
        .move_panel(BOARD, RecipePosition::Secondary(1))
        .unwrap());
    let shared = recipe.preview();
    assert_eq!(shared.layout.primary, [Panel::Chat]);
    assert_eq!(shared.layout.secondary, [CHANNELS, BOARD]);
    assert_eq!(shared.theme, Theme::Terminal);
    assert_eq!(shared.resources, original.shared().resources);
    assert_eq!(
        shared.permission_requests,
        original.shared().permission_requests
    );
    assert_eq!(
        shared.permission_requests[0].permission,
        Permission::EditSharedContent
    );

    let bytes = recipe.export_json().unwrap();
    assert_eq!(Template::import_json(&bytes).unwrap().shared(), shared);
    let imported = WorkspaceRecipe::import_json(&bytes).unwrap();
    assert_eq!(imported.preview(), shared);
    assert!(!imported.can_revert());
    #[cfg(not(target_family = "wasm"))]
    {
        let mut copy = imported.duplicate().unwrap();
        assert!(matches!(
            copy.launch(BOARD),
            Err(iarsee_workspaces::LaunchError::ReviewRequired)
        ));
    }
    assert!(recipe.revert());
    assert_eq!(recipe.preview().layout.primary, [BOARD, Panel::Chat]);
    assert!(recipe.revert());
    assert_eq!(recipe.preview().layout, original.shared().layout);
    assert!(recipe.revert());
    assert_eq!(recipe.template(), &original);
    assert!(!recipe.revert());
    assert_eq!(imported.export_json().unwrap(), bytes);
}

#[test]
fn invalid_and_unchanged_edits_leave_history_intact() {
    let mut recipe = WorkspaceRecipe::from_preset(BundledTemplate::Classic);
    let original = recipe.export_json().unwrap();
    recipe.set_theme(Theme::Studio).unwrap();
    let edited = recipe.export_json().unwrap();
    assert!(!recipe.set_theme(Theme::Studio).unwrap());
    assert!(!recipe
        .move_panel(CHANNELS, RecipePosition::Secondary(0))
        .unwrap());
    for (panel, to) in [
        (BOARD, RecipePosition::Primary(0)),
        (Panel::Chat, RecipePosition::Secondary(0)),
        (CHANNELS, RecipePosition::Secondary(2)),
        (CHANNELS, RecipePosition::Primary(usize::MAX)),
    ] {
        assert!(recipe.move_panel(panel, to).is_err());
        assert_eq!(recipe.export_json().unwrap(), edited);
    }
    assert!(recipe.revert());
    assert_eq!(recipe.export_json().unwrap(), original);
    assert!(!recipe.can_revert());
}

#[test]
fn history_evicts_the_oldest_edit() {
    let mut recipe = WorkspaceRecipe::from_preset(BundledTemplate::Friends);
    recipe.set_theme(Theme::Terminal).unwrap();
    for i in 0..WorkspaceRecipe::HISTORY_LIMIT {
        let theme = [Theme::Studio, Theme::Classic][i % 2];
        assert!(recipe.set_theme(theme).unwrap());
    }
    for _ in 0..WorkspaceRecipe::HISTORY_LIMIT {
        assert!(recipe.revert());
    }
    assert_eq!(recipe.preview().theme, Theme::Terminal);
    assert!(!recipe.revert());
}

#[test]
fn import_rejects_private_or_invalid_input_without_echoing_it() {
    let base = serde_json::to_value(BundledTemplate::Friends.template()).unwrap();
    let private = r"C:\private\synthetic";
    for (field, value) in [
        ("theme", json!(private)),
        ("resources", json!([private])),
        ("windows", json!([])),
        ("grants", json!(true)),
        ("id", json!(1)),
        ("checklist", json!([private])),
        (private, json!(false)),
    ] {
        let mut document = base.clone();
        document["shared"][field] = value;
        let bytes = serde_json::to_vec(&document).unwrap();
        assert!(matches!(
            WorkspaceRecipe::import_json(&bytes),
            Err(Error::InvalidSuggestions("invalid workspace template"))
        ));
    }
    let mut future = base;
    future["version"] = json!(2);
    assert!(WorkspaceRecipe::import_json(&serde_json::to_vec(&future).unwrap()).is_err());
    assert!(matches!(
        WorkspaceRecipe::import_json(&vec![b' '; MAX_TEMPLATE_BYTES + 1]),
        Err(Error::TemplateTooLarge)
    ));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn duplicates_have_fresh_state_and_separate_app_reviews() {
    use iarsee_workspaces::{
        AppReview, LaunchError, PersonalPreferences, Placement, Surface, WindowBounds,
    };

    let mut recipe = WorkspaceRecipe::from_preset(BundledTemplate::CreativeStudio);
    recipe
        .move_panel(BOARD, RecipePosition::Primary(0))
        .unwrap();
    recipe.set_theme(Theme::Terminal).unwrap();
    let bytes = recipe.export_json().unwrap();
    let mut first = recipe.duplicate().unwrap();
    first.preferences_mut().theme_override = Some(Theme::Classic);
    let window = WindowBounds {
        x: 20,
        y: 40,
        width: 640,
        height: 480,
    };
    first.place(BOARD, Placement::Detached(window)).unwrap();
    first
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    first
        .review(Application::PixelBoard, AppReview::Declined)
        .unwrap();
    let list = Panel::Application(Application::Checklist);
    let Surface::Checklist(items) = first.launch(list).unwrap() else {
        panic!()
    };
    items.set_item(0, r"C:\private\synthetic", true).unwrap();

    let projected = WorkspaceRecipe::from_template(first.manifest().template());
    assert_eq!(projected.export_json().unwrap(), bytes);
    let mut second = recipe.duplicate().unwrap();
    assert_ne!(first.manifest().id(), second.manifest().id());
    assert_eq!(second.manifest().revision().get(), 1);
    assert_eq!(second.preferences(), &PersonalPreferences::default());
    assert_eq!(second.effective_theme(), Theme::Terminal);
    assert_eq!(
        second.entries().next().unwrap().placement,
        Placement::Primary(0)
    );
    for panel in [list, BOARD] {
        assert!(matches!(
            second.launch(panel),
            Err(LaunchError::ReviewRequired)
        ));
    }
    second
        .review(Application::PixelBoard, AppReview::Enabled)
        .unwrap();
    assert!(matches!(second.launch(BOARD), Ok(Surface::PixelBoard(_))));
    assert!(matches!(first.launch(BOARD), Err(LaunchError::Declined)));
    assert!(matches!(
        second.launch(list),
        Err(LaunchError::ReviewRequired)
    ));
    second
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    let Surface::Checklist(items) = second.launch(list).unwrap() else {
        panic!()
    };
    assert_eq!(items.item(0), None);
    assert!(recipe.revert());
    assert_eq!(first.export_json().unwrap(), bytes);
    assert_eq!(second.export_json().unwrap(), bytes);
}

#[test]
fn sprite_v1_round_trip_contains_only_numeric_pixels_and_version() {
    let mut pixels = [[0; 16]; 16];
    for color in 0..PixelBoard::PALETTE_SIZE {
        pixels[3][usize::from(color)] = color;
    }
    pixels[15][0] = 11;
    let bytes = PixelBoard::export_sprite_json(&pixels).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(document, json!({"version": 1, "pixels": pixels}));
    assert_eq!(PixelBoard::import_sprite_json(&bytes).unwrap(), pixels);
    assert!(WorkspaceRecipe::import_json(&bytes).is_err());
    let template = BundledTemplate::CreativeStudio
        .template()
        .export_json()
        .unwrap();
    assert!(PixelBoard::import_sprite_json(&template).is_err());
}

#[test]
fn sprite_size_limit_includes_whitespace_and_trailing_bytes() {
    let pixels = [[15; 16]; 16];
    let mut bytes = PixelBoard::export_sprite_json(&pixels).unwrap();
    assert!(bytes.len() < PixelBoard::MAX_SPRITE_BYTES);
    bytes.push(b'!');
    assert!(PixelBoard::import_sprite_json(&bytes).is_err());
    bytes.pop();
    bytes.resize(PixelBoard::MAX_SPRITE_BYTES, b' ');
    assert_eq!(PixelBoard::import_sprite_json(&bytes).unwrap(), pixels);
    bytes.push(b' ');
    assert!(PixelBoard::import_sprite_json(&bytes).is_err());
}

#[test]
fn sprite_rejects_wrong_dimensions_and_invalid_palette_indices() {
    for (rows, columns) in [(15, 16), (17, 16), (16, 15), (16, 17), (8, 32)] {
        let document = json!({"version": 1, "pixels": vec![vec![0; columns]; rows]});
        assert!(PixelBoard::import_sprite_json(&serde_json::to_vec(&document).unwrap()).is_err());
    }
    let mut pixels = [[0; 16]; 16];
    let mut document = json!({"version": 1, "pixels": pixels});
    for color in [PixelBoard::PALETTE_SIZE, u8::MAX] {
        pixels[15][15] = color;
        assert!(PixelBoard::export_sprite_json(&pixels).is_err());
    }
    for invalid in [
        json!(16),
        json!(255),
        json!(-1),
        json!(0.5),
        json!("1"),
        json!(null),
    ] {
        document["pixels"][15][15] = invalid;
        assert!(PixelBoard::import_sprite_json(&serde_json::to_vec(&document).unwrap()).is_err());
    }
}

#[test]
fn sprite_import_rejects_metadata_and_ambiguous_documents() {
    let pixels = [[0; 16]; 16];
    let base = json!({"version": 1, "pixels": pixels});
    for key in [
        "name",
        "origin",
        "text",
        "url",
        "id",
        "permissions",
        "room",
        "other",
    ] {
        let mut document = base.clone();
        document[key] = json!("private-sentinel");
        let bytes = serde_json::to_vec(&document).unwrap();
        let error = PixelBoard::import_sprite_json(&bytes).unwrap_err();
        assert!(!format!("{error:?} {error}").contains("private-sentinel"));
    }
    for document in [
        json!({"version": 2, "pixels": pixels}),
        json!({"pixels": pixels}),
        json!({"version": 1}),
        json!([1, pixels]),
    ] {
        assert!(PixelBoard::import_sprite_json(&serde_json::to_vec(&document).unwrap()).is_err());
    }
    let duplicate = format!(r#"{{"version":1,"version":1,"pixels":{}}}"#, base["pixels"]);
    assert!(PixelBoard::import_sprite_json(duplicate.as_bytes()).is_err());
}
