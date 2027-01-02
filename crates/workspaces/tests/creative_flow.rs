#![cfg(not(target_family = "wasm"))]

use iarsee_workspaces::{
    AppReview, Application, BundledTemplate, Checklist, LaunchError, Launcher, Panel, Permission,
    PermissionRequest, PersonalPreferences, PixelBoard, Placement, Surface, Template, Theme,
    WindowBounds,
};
use serde_json::json;

const BOARD: Panel = Panel::Application(Application::PixelBoard);
const LIST: Panel = Panel::Application(Application::Checklist);
const AUTHOR_NOTE: &str = "synthetic-private-sketch-8731";
const REMIX_NOTE: &str = "synthetic-private-feedback-5924";

fn board(local: &mut Launcher) -> &mut PixelBoard {
    let Surface::PixelBoard(board) = local.launch(BOARD).unwrap() else {
        panic!("expected Pixel Board")
    };
    board
}

fn checklist(local: &mut Launcher) -> &mut Checklist {
    let Surface::Checklist(list) = local.launch(LIST).unwrap() else {
        panic!("expected Checklist")
    };
    list
}

fn assert_pending(local: &mut Launcher) {
    for panel in [BOARD, LIST] {
        let entry = local.entries().find(|e| e.panel == panel).unwrap();
        assert_eq!(entry.review, Some(AppReview::Pending));
        assert!(matches!(
            local.launch(panel),
            Err(LaunchError::ReviewRequired)
        ));
    }
}

fn activate_empty_apps(local: &mut Launcher) {
    assert_pending(local);
    local
        .review(Application::PixelBoard, AppReview::Enabled)
        .unwrap();
    let pixels = board(local);
    for y in 0..PixelBoard::SIDE {
        for x in 0..PixelBoard::SIDE {
            assert_eq!(pixels.pixel(x, y), Some(0));
        }
    }
    assert!(matches!(
        local.launch(LIST),
        Err(LaunchError::ReviewRequired)
    ));
    local
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    let list = checklist(local);
    assert!((0..Checklist::SLOTS).all(|slot| list.item(slot).is_none()));
}

fn exchange_template(sender: &Launcher, expected: &Template) -> Launcher {
    let bytes = sender.export_json().unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    for marker in [AUTHOR_NOTE, REMIX_NOTE, "-12830"] {
        assert!(!text.contains(marker), "private data in template");
    }
    let shared = expected.shared();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(text).unwrap(),
        json!({"version": 1, "shared": {
            "layout": shared.layout,
            "theme": shared.theme,
            "resources": shared.resources,
            "permission_requests": shared.permission_requests,
        }})
    );

    // Only the unencrypted template crosses to the next workspace.
    let mut fresh = Launcher::import_json(&bytes).unwrap();
    assert_ne!(fresh.manifest().id(), sender.manifest().id());
    assert_eq!(fresh.manifest().revision().get(), 1);
    assert_eq!(fresh.manifest().shared(), shared);
    assert_eq!(fresh.preferences(), &PersonalPreferences::default());
    assert_eq!(fresh.effective_theme(), shared.theme);
    let layout = &shared.layout;
    let primary = layout
        .primary
        .iter()
        .enumerate()
        .map(|(i, &p)| (p, Placement::Primary(i)));
    let secondary = layout
        .secondary
        .iter()
        .enumerate()
        .map(|(i, &p)| (p, Placement::Secondary(i)));
    assert!(fresh
        .entries()
        .map(|e| (e.panel, e.placement))
        .eq(primary.chain(secondary)));
    activate_empty_apps(&mut fresh);
    fresh
}

#[test]
fn creative_studio_copy_returns_as_an_independent_variation() {
    let studio = Launcher::new(&BundledTemplate::CreativeStudio.template()).unwrap();
    let mut copy = studio.duplicate().unwrap();
    assert_ne!(copy.manifest().id(), studio.manifest().id());
    assert_eq!(copy.manifest().shared(), studio.manifest().shared());

    // Suggest a board-first layout and a request, independently of local approval.
    let mut draft = copy.manifest().shared().clone();
    draft.layout.primary = vec![BOARD, Panel::Chat];
    draft.permission_requests.push(PermissionRequest {
        application: Application::PixelBoard,
        permission: Permission::EditSharedContent,
    });
    let outgoing = Template::new(draft).unwrap();
    copy.update_shared(&outgoing).unwrap();
    let detached = Placement::Detached(WindowBounds {
        x: -12830,
        y: 80,
        width: 720,
        height: 540,
    });
    copy.place(BOARD, detached).unwrap();
    copy.preferences_mut().compact = true;
    copy.preferences_mut().theme_override = Some(Theme::Terminal);
    copy.review(Application::Checklist, AppReview::Declined)
        .unwrap();

    let key = [37; 32];
    let snapshot = copy.seal(&key).unwrap();
    let mut author = Launcher::open(&key, &snapshot).unwrap();
    assert_eq!(author.manifest(), copy.manifest());
    assert_eq!(author.preferences(), copy.preferences());
    assert_eq!(author.effective_theme(), Theme::Terminal);
    assert!(author
        .entries()
        .any(|e| e.panel == BOARD && e.placement == detached));
    activate_empty_apps(&mut author);
    board(&mut author).paint(7, 3, 14).unwrap();
    checklist(&mut author)
        .set_item(4, AUTHOR_NOTE, true)
        .unwrap();

    let mut recipient = exchange_template(&author, &outgoing);
    assert_ne!(recipient.manifest().id(), studio.manifest().id());
    recipient.place(LIST, detached).unwrap();
    recipient.preferences_mut().compact = true;
    board(&mut recipient).paint(7, 3, 5).unwrap();
    checklist(&mut recipient)
        .set_item(4, REMIX_NOTE, false)
        .unwrap();

    // Keep both apps, move the list, and withdraw the previous edit request.
    let mut draft = recipient.manifest().shared().clone();
    assert_eq!(draft.permission_requests.len(), 1);
    draft.permission_requests.clear();
    draft.layout.secondary.retain(|&panel| panel != LIST);
    draft.layout.primary.insert(0, LIST);
    draft.theme = Theme::Classic;
    let variation = Template::new(draft).unwrap();
    recipient.update_shared(&variation).unwrap();
    assert_eq!(recipient.manifest().revision().get(), 2);
    assert!(recipient
        .entries()
        .any(|e| e.panel == LIST && e.placement == detached));
    assert_pending(&mut recipient);
    recipient
        .review(Application::PixelBoard, AppReview::Enabled)
        .unwrap();
    assert_eq!(board(&mut recipient).pixel(7, 3), Some(5));
    recipient
        .review(Application::PixelBoard, AppReview::Declined)
        .unwrap();
    assert!(matches!(
        recipient.launch(BOARD),
        Err(LaunchError::Declined)
    ));
    recipient
        .review(Application::Checklist, AppReview::Enabled)
        .unwrap();
    assert_eq!(checklist(&mut recipient).item(4), Some((REMIX_NOTE, false)));

    let returned = exchange_template(&recipient, &variation);
    assert_ne!(returned.manifest().id(), author.manifest().id());
    assert_ne!(returned.manifest().id(), studio.manifest().id());
    assert!(returned.manifest().shared().permission_requests.is_empty());
    assert_eq!(author.manifest().shared(), outgoing.shared());
    assert_eq!(board(&mut author).pixel(7, 3), Some(14));
    assert_eq!(checklist(&mut author).item(4), Some((AUTHOR_NOTE, true)));
}
