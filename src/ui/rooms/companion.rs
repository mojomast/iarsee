//! Local, read-only projections. The room owns the only strong reference to
//! each window's lifetime token, including while GPUI is opening the window.
use super::*;

struct Companion {
    host: WeakEntity<Iarsee>,
    lifetime: WeakEntity<()>,
    panel: Panel,
    instance: [u8; 16],
    focus: FocusHandle,
}

pub(super) fn open(
    panel: Panel,
    instance: [u8; 16],
    window: &Window,
    cx: &mut Context<Iarsee>,
) -> Entity<()> {
    let host = cx.weak_entity();
    let token = cx.new(|_| ());
    let lifetime = token.downgrade();
    let display = window.display(cx);
    let display_id = display.as_ref().map(|d| d.id());
    let mut bounds = Bounds::centered(display_id, size(px(360.), px(430.)), cx);
    if display.is_some_and(|d| d.bounds().size.width >= px(780.)) {
        bounds.origin.x += px(if panel == Panel::Board { -186. } else { 186. });
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(270.), px(280.))),
        display_id,
        ..Default::default()
    };
    open_window(options, cx, move |window, cx| {
        window.set_window_title("iarsee · Read-only view");
        cx.new(|cx: &mut Context<Companion>| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            if let Some(owner) = host.upgrade() {
                cx.observe(&owner, |_, _, cx| cx.notify()).detach();
            }
            // Release also closes minimized windows and retires an old view
            // when the same panel is opened again. Never acquire a new token.
            if let Some(token) = lifetime.upgrade() {
                cx.observe_release_in(&token, window, |_, _, window, _| window.remove_window())
                    .detach();
            }
            Companion {
                host,
                lifetime,
                panel,
                instance,
                focus,
            }
        })
    })
    .detach_and_log_err(cx);
    token
}

fn matches_view(
    visible: bool,
    stage: &Stage,
    original_lifetime: bool,
    instance: [u8; 16],
    active: Option<[u8; 16]>,
) -> bool {
    visible && matches!(stage, Stage::Chat(_)) && original_lifetime && active == Some(instance)
}

impl Companion {
    fn body(&self, host: &Iarsee, window: &Window) -> Option<Div> {
        let apps = &host.rooms.apps;
        if !matches_view(
            host.room_visible(),
            &host.rooms.stage,
            self.lifetime.upgrade().is_some(),
            self.instance,
            apps.active_instance(self.panel),
        ) {
            return None;
        }
        let t = &host.ws.theme;
        let (title, content) = match self.panel {
            Panel::Board => {
                let board = apps.contents.board.as_ref()?;
                let size = window.viewport_size();
                let side = ((f32::from(size.width) - 46.).min(f32::from(size.height) - 116.) / 16.)
                    .floor()
                    .max(1.);
                let grid = col()
                    .gap(px(1.))
                    .children(board.as_chunks::<16>().0.iter().map(|line| {
                        row().gap(px(1.)).children(line.iter().map(|&color| {
                            let color = apps::COLORS
                                .get(usize::from(color))
                                .copied()
                                .unwrap_or(apps::COLORS[0]);
                            div().size(px(side)).flex_none().bg(rgb(color))
                        }))
                    }));
                (
                    "Pixel board",
                    col().items_center().justify_center().flex_1().child(grid),
                )
            }
            Panel::List => {
                let list = apps.contents.list.as_ref()?;
                let items = col()
                    .id("companion-items")
                    .overflow_y_scroll()
                    .flex_1()
                    .gap_2()
                    .when(list.iter().all(Option::is_none), |items| {
                        items.child(host.panel_note("No items yet."))
                    })
                    .children(list.iter().flatten().map(|(text, done)| {
                        col()
                            .flex_none()
                            .gap_1()
                            .bg(rgb(t.surface))
                            .p_2()
                            .child(tag(if *done { "Done" } else { "Open" }, t.secondary))
                            .child(div().child(text.clone()))
                    }));
                ("Checklist", col().flex_1().child(items))
            }
        };
        Some(
            col()
                .size_full()
                .overflow_hidden()
                .bg(rgb(t.bg))
                .p_3()
                .gap_2()
                .text_color(rgb(t.text))
                .text_size(px(13.))
                .child(
                    row()
                        .justify_between()
                        .child(tag(title, t.accent))
                        .child(tag("READ ONLY", t.muted)),
                )
                .child(content)
                .child(
                    host.panel_note("Edit in Rooms · Esc closes this view. Sharing stays active."),
                ),
        )
    }
}

impl Render for Companion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(body) = self
            .host
            .upgrade()
            .and_then(|owner| self.body(owner.read(cx), window))
        else {
            window.remove_window();
            return div();
        };
        body.track_focus(&self.focus)
            .on_action(|_: &menu_actions::CloseWindow, window, _| window.remove_window())
            .on_action(|_: &menu_actions::Minimize, window, _| window.minimize_window())
            .on_action(|_: &menu_actions::ToggleFullscreen, window, _| window.toggle_fullscreen())
            .capture_key_down(|event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape"
                    || (key.key == "w" && crate::platform::primary_modifier(&key.modifiers))
                {
                    window.remove_window();
                }
                window.prevent_default();
                cx.stop_propagation();
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{EndReason, Stage, matches_view};

    #[test]
    fn a_companion_cannot_follow_a_replaced_or_revoked_instance() {
        let chat = Stage::Chat("peer".into());
        let original = [1; 16];
        let active = Some(original);
        assert!(matches_view(true, &chat, true, original, active));
        assert!(!matches_view(true, &chat, true, original, None));
        assert!(!matches_view(true, &chat, true, original, Some([2; 16])));
        // Hide and immediately return to the same live session before redraw.
        assert!(!matches_view(false, &chat, true, original, active));
        assert!(!matches_view(true, &chat, false, original, active));
    }

    #[test]
    fn a_stale_snapshot_cannot_display_after_disconnect_or_leave() {
        let ended = Stage::Disconnected {
            peer: "peer".into(),
            reason: EndReason::Interrupted,
            reviewing: false,
        };
        for stage in [ended, Stage::Home, Stage::Connecting] {
            assert!(!matches_view(true, &stage, true, [1; 16], Some([1; 16])));
        }
    }
}
