//! The host retains the grant and all state. A pop-out only holds a weak
//! reference to the main view and its own form field.
use super::*;

struct AppWindow {
    host: WeakEntity<Iarsee>,
    id: String,
    field: Entity<InputState>,
}

impl Iarsee {
    pub(super) fn app_dock(&self, width: f32, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let id = self.app_id.clone();
        col()
            .w(px(width))
            .h_full()
            .flex_none()
            .bg(rgb(t.surface))
            .border_l_1()
            .border_color(rgb(t.border))
            .child(
                row()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(self.icon(Glyph::Puzzle, 15., t.accent))
                    .child(div().flex_1().truncate().child(format!("/app {id}")))
                    .child(
                        self.tap("app-pop", Choice::PopApp, cx)
                            .child(tag("Pop out", t.secondary)),
                    )
                    .child(self.tap("app-hide", Choice::DockApp, cx).child(self.icon(
                        Glyph::X,
                        14.,
                        t.muted,
                    ))),
            )
            .child(
                col()
                    .id("dock-content")
                    .overflow_y_scroll()
                    .p_3()
                    .flex_1()
                    .child(self.app_surface(&id, &self.form_input, false, cx)),
            )
            .child(
                self.tap("app-settings", Choice::Open(Overlay::Plugins), cx)
                    .px_3()
                    .h(px(34.))
                    .child(tag("Manage permissions", t.accent)),
            )
    }

    pub(super) fn pop_app(&mut self, cx: &mut Context<Self>) {
        let id = self.app_id.clone();
        let host = cx.weak_entity();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(448.), px(540.)),
                cx,
            ))),
            window_min_size: Some(size(px(290.), px(225.))),
            ..Default::default()
        };
        open_window(options, cx, move |window, cx| {
            window.set_window_title(&format!("iarsee  /  {id}"));
            cx.new(|cx: &mut Context<AppWindow>| {
                let field = cx.new(|cx| InputState::new(window, cx));
                cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        let _ = this.host.update(cx, |app, cx| {
                            app.submit_field(&this.id, &this.field, window, cx)
                        });
                    }
                })
                .detach();
                if let Some(owner) = host.upgrade() {
                    cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                    cx.observe_release_in(&owner, window, |_, _, window, _| window.remove_window())
                        .detach();
                }
                AppWindow { host, id, field }
            })
        })
        .detach_and_log_err(cx);
    }
}
impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Ok(surface) = self.host.update(cx, |app, cx| {
            let t = &app.ws.theme;
            let scope = app
                .ws
                .plugins
                .entries()
                .into_iter()
                .find(|e| e.id == self.id)
                .and_then(|e| e.scope)
                .map(|s| s.label())
                .unwrap_or_default();
            col()
                .size_full()
                .on_action(|_: &menu_actions::CloseWindow, window, _| window.remove_window())
                .on_action(|_: &menu_actions::Minimize, window, _| window.minimize_window())
                .on_action(|_: &menu_actions::ToggleFullscreen, window, _| {
                    window.toggle_fullscreen()
                })
                .bg(rgb(t.surface))
                .text_color(rgb(t.text))
                .text_size(px(13.))
                .font_family(if app.ws.appearance.pixel_ui {
                    "iarsee Pixel"
                } else {
                    "Geist"
                })
                .child(
                    row()
                        .gap_2()
                        .p_3()
                        .bg(rgb(t.raised))
                        .child(app.icon(Glyph::Puzzle, 16., t.accent))
                        .child(tag(format!("/app {}", self.id), t.accent))
                        .child(div().flex_1().truncate().child(scope)),
                )
                .child(
                    col()
                        .id("pop-content")
                        .flex_1()
                        .overflow_y_scroll()
                        .p_3()
                        .child(app.app_surface(&self.id, &self.field, true, cx)),
                )
        }) else {
            window.remove_window();
            return div();
        };
        surface
    }
}
