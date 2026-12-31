#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CODENAME: &str = "Supernintendo Chalmers";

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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .expect("start IRC runtime");
    let handle = runtime.handle().clone();
    application()
        .with_assets(assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            init(cx);
            cx.text_system()
                .add_fonts(vec![
                    std::borrow::Cow::Borrowed(include_bytes!("../assets/Geist.ttf")),
                    std::borrow::Cow::Borrowed(include_bytes!("../assets/iarseeDisplay.ttf")),
                    std::borrow::Cow::Borrowed(include_bytes!("../assets/iarseePixel.ttf")),
                ])
                .expect("load embedded iarsee fonts");
            let bounds = ui::layout::startup_bounds(cx)
                .unwrap_or_else(|| Bounds::centered(None, size(px(1180.), px(740.)), cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(820.), px(550.))),
                app_id: Some("iarsee".into()),
                ..TitleBar::window_options()
            };
            open_window(options, cx, move |window, cx| {
                window.set_window_title(&format!("iarsee {VERSION} — {CODENAME}"));
                cx.new(|cx| ui::Iarsee::new(handle, window, cx))
            })
            .detach_and_log_err(cx);
        });
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
}
