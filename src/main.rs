#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod automation;
mod channel;
mod city;
mod commands;
mod credentials;
mod demo;
mod formatting;
mod landscape;
mod model;
mod network;
mod orbital;
mod peers;
mod pixel_sky;
mod platform;
mod plugins;
mod portraits;
mod profiles;
mod state;
mod storage;
mod theme;
mod ui;
mod workspace;

use gpui_kit::{component::TitleBar, *};
use iarsee_native as native;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CODENAME: &str = "Independence";

fn spawn_main_window(handle: tokio::runtime::Handle, cx: &mut App) {
    let bounds = ui::layout::startup_bounds(cx)
        .unwrap_or_else(|| Bounds::centered(None, size(px(1180.), px(740.)), cx));
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(820.), px(550.))),
        app_id: Some("iarsee".into()),
        ..TitleBar::window_options()
    };
    #[cfg(target_os = "macos")]
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.traffic_light_position = Some(point(px(12.), px(11.)));
    }
    open_window(options, cx, move |window, cx| {
        window.set_window_title(&format!("iarsee {VERSION} — {CODENAME}"));
        cx.new(|cx| ui::Iarsee::new(handle, window, cx))
    })
    .detach_and_log_err(cx);
}

#[cfg(target_os = "macos")]
fn install_macos_menus(cx: &mut App) {
    use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    use ui::menu_actions::*;

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    cx.bind_keys([
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", Connect, None),
        KeyBinding::new("cmd-t", Join, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-f", Search, None),
        KeyBinding::new("cmd-k", Palette, None),
        KeyBinding::new("cmd-\\", ToggleSplit, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-tab", NextConversation, None),
        KeyBinding::new("ctrl-shift-tab", PrevConversation, None),
    ]);

    cx.set_menus([
        Menu {
            name: "iarsee".into(),
            items: vec![
                MenuItem::action("About iarsee", About),
                MenuItem::separator(),
                MenuItem::action("Settings…", Settings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide iarsee", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit iarsee", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Connect to Network…", Connect),
                MenuItem::action("Join Channel…", Join),
                MenuItem::action("Channel Browser…", Directory),
                MenuItem::action("Friends…", Friends),
                MenuItem::action("Trusted Contacts…", Contacts),
                MenuItem::separator(),
                MenuItem::action("Close Conversation", CloseConversation),
                MenuItem::action("Close Window", CloseWindow),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find in Channel…", Search),
                MenuItem::action("Conversation Links…", Links),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Command Palette…", Palette),
                MenuItem::separator(),
                MenuItem::action("Toggle Split", ToggleSplit),
                MenuItem::action("Float or Dock Conversation", FloatOrDock),
                MenuItem::action("Toggle Members", ToggleMembers),
                MenuItem::separator(),
                MenuItem::action("Theme Gallery…", Themes),
                MenuItem::action("Type & Effects…", Appearance),
                MenuItem::action("Desktop & Theme Editor…", Desktop),
                MenuItem::action("Pixel Portraits…", Avatars),
                MenuItem::action("Keyboard Shortcuts…", Shortcuts),
                MenuItem::action("Next Unread", NextUnread),
                MenuItem::action("Toggle Compact Layout", ToggleCompact),
                MenuItem::separator(),
                MenuItem::action("Toggle Full Screen", ToggleFullscreen),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                MenuItem::separator(),
                MenuItem::action("Next Conversation", NextConversation),
                MenuItem::action("Previous Conversation", PrevConversation),
            ],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Command Help", CommandHelp),
                MenuItem::action("App Demos", Demos),
                MenuItem::action("Extensions", Plugins),
                MenuItem::action("Plugin Marketplace…", Marketplace),
                MenuItem::action("Script Studio…", ScriptStudio),
                MenuItem::action("App Studio…", AppStudio),
                MenuItem::action("Workspace Manager…", Workspaces),
                MenuItem::action("Sprite Editor…", Pixels),
                MenuItem::separator(),
                MenuItem::action("About iarsee", About),
            ],
            disabled: false,
        },
    ]);
}

fn main() {
    if plugins::wasm_worker::maybe_run() {
        return;
    }
    if let Some(result) = plugins::packages::cli() {
        match result {
            Ok(status) => println!("{status}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    // Tailcat uses the default TLS provider. IRC explicitly selects ring.
    let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .expect("start IRC runtime");
    let handle = runtime.handle().clone();
    #[cfg(target_os = "macos")]
    let reopen_handle = handle.clone();
    let app =
        application()
            .with_assets(assets::AllAssets)
            .with_quit_mode(if cfg!(target_os = "macos") {
                QuitMode::Default
            } else {
                QuitMode::LastWindowClosed
            });
    #[cfg(target_os = "macos")]
    app.on_reopen(move |cx| {
        if let Some(window) = cx.windows().first().copied() {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        } else {
            spawn_main_window(reopen_handle.clone(), cx);
        }
    });
    app.run(move |cx| {
        init(cx);
        ui::bind_room_keys(cx);
        #[cfg(target_os = "macos")]
        install_macos_menus(cx);
        cx.text_system()
            .add_fonts(vec![
                std::borrow::Cow::Borrowed(include_bytes!("../assets/Geist.ttf")),
                std::borrow::Cow::Borrowed(include_bytes!("../assets/iarseeDisplay.ttf")),
                std::borrow::Cow::Borrowed(include_bytes!("../assets/iarseePixel.ttf")),
            ])
            .expect("load embedded iarsee fonts");
        spawn_main_window(handle, cx);
        #[cfg(target_os = "macos")]
        cx.activate(true);
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
}
