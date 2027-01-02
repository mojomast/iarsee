//! Local, read-only projections. The room owns the only strong reference to
//! each window's lifetime token, including while GPUI is opening the window.
use super::*;
use std::cell::Cell;

// A bounds event needs no host redraw. Keep only logical rectangles here.
#[derive(Default)]
pub(super) struct Placements([Cell<Option<Bounds<Pixels>>>; 2]);

impl Placements {
    fn remember(&self, panel: Panel, current: bool, bounds: WindowBounds) {
        if current
            && let WindowBounds::Windowed(rect) = bounds
            && valid(&rect)
        {
            self.0[panel as usize].set(Some(rect));
        }
    }

    fn get(&self, panel: Panel) -> Option<Bounds<Pixels>> {
        self.0[panel as usize].get()
    }
}

fn valid(rect: &Bounds<Pixels>) -> bool {
    let Bounds { origin, size } = rect;
    [origin.x, origin.y, size.width, size.height]
        .into_iter()
        .all(|v| f32::from(v).is_finite())
        && size.width > px(0.)
        && size.height > px(0.)
}

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> f32 {
    let right = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let bottom = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    let width = (right - a.origin.x.max(b.origin.x)).max(px(0.));
    let height = (bottom - a.origin.y.max(b.origin.y)).max(px(0.));
    f32::from(width) * f32::from(height)
}

fn placement<D: Eq>(
    panel: Panel,
    saved: Option<Bounds<Pixels>>,
    preferred: Option<D>,
    displays: impl IntoIterator<Item = (D, Bounds<Pixels>)>,
) -> Option<(D, Bounds<Pixels>)> {
    // Prefer the host display on ties, including when a monitor disappeared.
    let (id, area, coverage, _) = displays
        .into_iter()
        .filter(|(_, area)| valid(area))
        .map(|(id, area)| {
            let host = preferred.as_ref() == Some(&id);
            let coverage = saved.map_or(0., |rect| overlap(rect, area));
            (id, area, coverage, host)
        })
        .max_by(|a, b| a.2.total_cmp(&b.2).then(a.3.cmp(&b.3)))?;
    let wanted = saved.map_or(size(px(360.), px(430.)), |rect| rect.size);
    let width = wanted.width.max(px(270.)).min(area.size.width);
    let height = wanted.height.max(px(280.)).min(area.size.height);
    let dx = area.size.width - width;
    let dy = area.size.height - height;
    let origin = if let Some(rect) = saved.filter(|_| coverage > 0.) {
        point(
            rect.origin.x.clamp(area.origin.x, area.origin.x + dx),
            rect.origin.y.clamp(area.origin.y, area.origin.y + dy),
        )
    } else {
        let mut x = area.origin.x + px(f32::from(dx) / 2.);
        if saved.is_none() && area.size.width >= px(780.) {
            x += px(if panel == Panel::Board { -186. } else { 186. });
        }
        point(x, area.origin.y + px(f32::from(dy) / 2.))
    };
    let size = size(width, height);
    Some((id, Bounds { origin, size }))
}

struct Companion {
    host: WeakEntity<Iarsee>,
    lifetime: WeakEntity<()>,
    panel: Panel,
    instance: [u8; 16],
    focus: FocusHandle,
    focus_on_open: bool,
    list_scroll: ScrollHandle,
}

pub(super) fn open(
    panel: Panel,
    instance: [u8; 16],
    placements: &Placements,
    window: &Window,
    cx: &mut Context<Iarsee>,
) -> Entity<()> {
    let host = cx.weak_entity();
    let token = cx.new(|_| ());
    let lifetime = token.downgrade();
    let preferred = window
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|d| d.id());
    let placed = placement(
        panel,
        placements.get(panel),
        preferred,
        cx.displays().into_iter().map(|d| (d.id(), d.bounds())),
    );
    let options = WindowOptions {
        window_bounds: placed.map(|(_, bounds)| WindowBounds::Windowed(bounds)),
        window_min_size: placed.map(|(_, bounds)| {
            size(
                bounds.size.width.min(px(270.)),
                bounds.size.height.min(px(280.)),
            )
        }),
        // Wait for the first validated frame before activating the window.
        focus: false,
        display_id: placed.map(|(id, _)| id),
        ..Default::default()
    };
    open_window(options, cx, move |window, cx| {
        window.set_window_title("iarsee · Read-only view");
        cx.new(|cx: &mut Context<Companion>| {
            if let (Some(owner), Some(token)) = (host.upgrade(), lifetime.upgrade()) {
                cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                cx.observe_window_bounds(window, |this, window, cx| {
                    if let Some(owner) = this.host.upgrade() {
                        let host = owner.read(cx);
                        host.rooms.apps.placements.remember(
                            this.panel,
                            this.current(host),
                            window.window_bounds(),
                        );
                    }
                })
                .detach();
                // Release also closes minimized windows and retires a replaced view.
                cx.observe_release_in(&token, window, |_, _, window, _| window.remove_window())
                    .detach();
            } else {
                // The room may have closed or revoked access while opening.
                window.remove_window();
            }
            Companion {
                host,
                lifetime,
                panel,
                instance,
                focus: cx.focus_handle(),
                focus_on_open: true,
                list_scroll: ScrollHandle::default(),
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

fn scroll_target(
    panel: Panel,
    key: &str,
    modifiers: &Modifiers,
    current: Pixels,
    end: Pixels,
    height: Pixels,
) -> Option<Pixels> {
    if panel != Panel::List
        || modifiers.platform
        || modifiers.control
        || modifiers.alt
        || modifiers.shift
        || end <= px(0.)
    {
        return None;
    }
    let line = px(32.);
    let page = (height - line).max(line);
    let next = match key {
        "up" => current + line,
        "down" => current - line,
        "pageup" => current + page,
        "pagedown" => current - page,
        "home" => px(0.),
        "end" => -end,
        _ => return None,
    }
    .clamp(-end, px(0.));
    (next != current).then_some(next)
}

impl Companion {
    fn current(&self, host: &Iarsee) -> bool {
        let apps = &host.rooms.apps;
        matches_view(
            host.room_visible(),
            &host.rooms.stage,
            self.lifetime
                .upgrade()
                .is_some_and(|token| apps.owns_companion(self.panel, &token)),
            self.instance,
            apps.active_instance(self.panel),
        )
    }

    fn body(&self, host: &Iarsee, window: &Window) -> Option<Div> {
        if !self.current(host) {
            return None;
        }
        let apps = &host.rooms.apps;
        // An untouched window may close without ever sending a bounds change.
        if self.focus_on_open {
            apps.placements
                .remember(self.panel, true, window.window_bounds());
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
                    .track_scroll(&self.list_scroll)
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
        if self.focus_on_open {
            self.focus_on_open = false;
            window.focus(&self.focus, cx);
            window.activate_window();
        }
        body.track_focus(&self.focus)
            .on_action(|_: &menu_actions::CloseWindow, window, _| window.remove_window())
            .on_action(|_: &menu_actions::Minimize, window, _| window.minimize_window())
            .on_action(|_: &menu_actions::ToggleFullscreen, window, _| window.toggle_fullscreen())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape"
                    || (key.key == "w" && crate::platform::primary_modifier(&key.modifiers))
                {
                    window.remove_window();
                } else {
                    let scroll = &this.list_scroll;
                    let Some(y) = scroll_target(
                        this.panel,
                        &key.key,
                        &key.modifiers,
                        scroll.offset().y,
                        scroll.max_offset().y,
                        scroll.bounds().size.height,
                    ) else {
                        return;
                    };
                    scroll.set_offset(point(px(0.), y));
                    cx.notify();
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, EndReason, Modifiers, Panel, Pixels, Placements, Stage, WindowBounds, matches_view,
        placement, point, px, scroll_target, size,
    };

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn only_current_normal_windows_change_their_own_host_placement() {
        let saved = Placements::default();
        let board = rect(-850., 10., 400., 500.);
        let list = rect(80., 40., 360., 430.);
        saved.remember(Panel::Board, true, WindowBounds::Windowed(board));
        saved.remember(Panel::List, true, WindowBounds::Windowed(list));
        let chat = Stage::Chat("peer".into());
        for (owned, active) in [(false, [1; 16]), (true, [2; 16])] {
            let current = matches_view(true, &chat, owned, [1; 16], Some(active));
            saved.remember(Panel::Board, current, WindowBounds::Windowed(list));
        }
        for bounds in [
            WindowBounds::Maximized(board),
            WindowBounds::Fullscreen(board),
            WindowBounds::Windowed(rect(0., 0., 0., 100.)),
            WindowBounds::Windowed(rect(f32::NAN, 0., 400., 400.)),
        ] {
            saved.remember(Panel::List, true, bounds);
        }
        assert_eq!(saved.get(Panel::Board), Some(board));
        assert_eq!(saved.get(Panel::List), Some(list));
        assert_eq!(Placements::default().get(Panel::Board), None);
    }

    #[test]
    fn reopen_uses_the_largest_overlap_and_fits_negative_displays() {
        let displays = [
            (1, rect(0., 0., 900., 700.)),
            (2, rect(-800., -50., 800., 600.)),
        ];
        let saved = rect(-320., 200., 400., 500.);
        assert_eq!(
            placement(Panel::Board, Some(saved), Some(1), displays),
            Some((2, rect(-400., 50., 400., 500.)))
        );
        let inside = rect(-740.5, -10., 360., 430.);
        assert_eq!(
            placement(Panel::Board, Some(inside), Some(1), displays),
            Some((2, inside))
        );
    }

    #[test]
    fn missing_monitor_recenters_on_host_and_small_displays_bound_the_size() {
        let saved = Some(rect(-1600., 0., 400., 500.));
        let displays = [
            (1, rect(0., 0., 800., 600.)),
            (2, rect(800., 0., 900., 700.)),
        ];
        assert_eq!(
            placement(Panel::List, saved, Some(1), displays),
            Some((1, rect(200., 50., 400., 500.)))
        );
        let tiny = (3, rect(10., -20., 250., 240.));
        assert_eq!(placement(Panel::List, saved, None, [tiny]), Some(tiny));
        assert_eq!(placement(Panel::List, saved, Some(1), []), None);
    }

    #[test]
    fn checklist_scroll_keys_clamp_and_leave_unhandled_keys_alone() {
        let plain = Modifiers::default();
        let target = |key, modifiers| {
            scroll_target(Panel::List, key, modifiers, px(-100.), px(300.), px(160.))
        };
        for (key, expected) in [
            ("up", -68.),
            ("down", -132.),
            ("pageup", 0.),
            ("pagedown", -228.),
            ("home", 0.),
            ("end", -300.),
        ] {
            assert_eq!(target(key, &plain), Some(px(expected)));
        }
        assert_eq!(target("tab", &plain), None);
        let modified = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(target("down", &modified), None);
        for (panel, key, end) in [
            (Panel::Board, "down", 300.),
            (Panel::List, "up", 300.),
            (Panel::List, "end", 0.),
        ] {
            assert_eq!(
                scroll_target(panel, key, &plain, px(0.), px(end), px(160.)),
                None
            );
        }
    }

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
