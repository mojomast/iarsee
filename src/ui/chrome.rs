use super::*;
use gpui_kit::base::InteractiveElementExt;
use std::sync::{Arc, LazyLock};

static WORDMARK: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
    let mut pixels = image::load_from_memory(include_bytes!("../../assets/wordmark.png"))
        .expect("embedded iarsee wordmark")
        .resize(304, 84, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
});

macro_rules! symbols {
    ($($key:ident: $file:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        #[cfg_attr(target_os = "macos", allow(dead_code))]
        pub(super) enum Glyph { $($key),+ }

        fn vector(glyph:Glyph,size:f32,color:u32)->Icon {
            let data:&'static [u8]=match glyph {
                $(Glyph::$key=>include_bytes!(concat!("../../assets/",$file,".svg"))),+
            };
            Icon::default().data(data).with_size(px(size)).text_color(rgb(color))
        }
    };
}

symbols! {
    Mark:"mark", Search:"magnify", LayoutGrid:"windows", Columns2:"split",
    Users:"crew", Radio:"antenna", Hash:"channel", Palette:"theme", Puzzle:"extensions",
    Settings2:"mixer", SquareTerminal:"terminal", ArrowUp:"send", PanelRight:"panel",
    MessagesSquare:"chat", Plus:"add", ChevronDown:"down", ChevronRight:"right",
    X:"close", Grip:"grip", Min:"minimize", Max:"maximize", Restore:"restore"
}

impl Iarsee {
    pub(super) fn icon(&self, g: Glyph, size: f32, color: u32) -> AnyElement {
        if self.ws.appearance.pixel_icons {
            pixel_icons::sprite(g, size, color).into_any_element()
        } else {
            vector(g, size, color).into_any_element()
        }
    }
    pub(super) fn display(&self, label: impl Into<SharedString>, color: u32, size: f32) -> Div {
        let text = label.into();
        if self.ws.appearance.pixel_ui && phosphor::supported(text.as_ref()) {
            return self
                .ink
                .stamp(text, color, size, self.scale, self.ws.appearance);
        }
        div()
            .font_family("iarsee Display")
            .text_size(px(size))
            .text_color(rgb(color))
            .child(text)
    }
}

pub(super) struct Hint(pub &'static str, pub (u32, u32, u32, u32));

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (bg, border, text, accent) = self.1;
        let (name, key) = self.0.split_once("   ").unwrap_or((self.0, ""));
        row()
            .font_family("Geist")
            .text_size(px(12.))
            .text_color(rgb(text))
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(border))
            .rounded(px(2.))
            .shadow_md()
            .gap_2()
            .px_2()
            .py_1()
            .child(name)
            .when(!key.is_empty(), |r| r.child(tag(key, accent)))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Menu {
    Iarsee,
    Chat,
    View,
}

impl Menu {
    pub(super) fn next(self, right: bool) -> Self {
        use Menu::*;
        match (self, right) {
            (Iarsee, true) | (View, false) => Chat,
            (Chat, true) | (Iarsee, false) => View,
            _ => Iarsee,
        }
    }

    pub(super) fn items(self) -> Vec<(Glyph, &'static str, &'static str, Choice)> {
        use Choice::{Open, Run};
        use Glyph::*;
        let mac = crate::platform::IS_MACOS;
        match self {
            Menu::Iarsee => vec![
                (Mark, "Getting started", "/start", Open(Overlay::Welcome)),
                (
                    Radio,
                    "Connect to network",
                    if mac { "⌘N" } else { "Ctrl N" },
                    Open(Overlay::Connect),
                ),
                (
                    Radio,
                    "Saved profiles",
                    "/profiles",
                    Open(Overlay::Profiles),
                ),
                (
                    SquareTerminal,
                    "Command palette",
                    if mac { "⌘K" } else { "Ctrl K" },
                    Open(Overlay::Palette),
                ),
                (Puzzle, "Extensions", "/plugin", Open(Overlay::Plugins)),
                (
                    Puzzle,
                    "Plugin marketplace",
                    "/catalog",
                    Open(Overlay::Catalog),
                ),
                (
                    SquareTerminal,
                    "Script Studio",
                    "/studio",
                    Open(Overlay::Studio),
                ),
                (LayoutGrid, "App demos", "/demos", Open(Overlay::Demos)),
                (
                    LayoutGrid,
                    "Synthetic voice lab",
                    "",
                    Open(Overlay::VoiceLab),
                ),
                (
                    Settings2,
                    "Settings",
                    if mac { "⌘," } else { "Ctrl ," },
                    Open(Overlay::Settings),
                ),
                (MessagesSquare, "Command help", "/help", Run("/help".into())),
                (Mark, "About iarsee", "F1", Open(Overlay::About)),
            ],
            Menu::Chat => vec![
                (
                    MessagesSquare,
                    "Private LAN rooms",
                    "/rooms",
                    Choice::Room(rooms::Action::Home),
                ),
                (
                    Hash,
                    "Join channel",
                    if mac { "⌘T" } else { "Ctrl T" },
                    Open(Overlay::Join),
                ),
                (Hash, "Channel browser", "/list", Open(Overlay::Directory)),
                (Users, "Friends", "/friends", Open(Overlay::Friends)),
                (Users, "Trusted contacts", "/peers", Open(Overlay::Peers)),
                (
                    MessagesSquare,
                    "Unread inbox",
                    "/unread",
                    Open(Overlay::Unread),
                ),
                (Search, "Conversation links", "/links", Open(Overlay::Links)),
                (
                    MessagesSquare,
                    "Open in new window",
                    "/detach",
                    Choice::PopChat,
                ),
                (
                    Settings2,
                    "Channel manager",
                    "/channel",
                    Open(Overlay::Channel),
                ),
                (
                    Search,
                    "Search messages",
                    if mac { "⌘F" } else { "Ctrl F" },
                    Open(Overlay::Search),
                ),
                (
                    MessagesSquare,
                    "Recent history",
                    "/history",
                    Run("/history".into()),
                ),
                (
                    ChevronRight,
                    "Next conversation",
                    if mac { "⌃Tab" } else { "Ctrl Tab" },
                    Run("/next".into()),
                ),
                (X, "Close conversation", "/close", Run("/close".into())),
            ],
            Menu::View => vec![
                (
                    Columns2,
                    "Toggle split",
                    if mac { "⌘\\" } else { "Ctrl \\" },
                    Run("/split".into()),
                ),
                (LayoutGrid, "Float or dock", "/float", Choice::Float),
                (Users, "Toggle members", "/users", Run("/users".into())),
                (Palette, "Theme gallery", "/theme", Open(Overlay::Themes)),
                (
                    Palette,
                    "Desktop & colors",
                    "/desktop",
                    Open(Overlay::Desktop),
                ),
                (Users, "Pixel portraits", "/avatars", Open(Overlay::Avatars)),
                (
                    SquareTerminal,
                    "Keyboard shortcuts",
                    "/keys",
                    Open(Overlay::Shortcuts),
                ),
                (
                    Settings2,
                    "Type & effects",
                    "/effects",
                    Open(Overlay::Appearance),
                ),
                (Settings2, "Toggle compact layout", "", Choice::Density),
            ],
        }
    }
}

impl Iarsee {
    fn traffic_light_inset(fullscreen: bool) -> f32 {
        if crate::platform::IS_MACOS && !fullscreen {
            78.
        } else if crate::platform::IS_MACOS {
            8.
        } else {
            0.
        }
    }

    pub(super) fn title(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.ws.theme;
        let left_inset = Self::traffic_light_inset(window.is_fullscreen());
        #[cfg(not(target_os = "macos"))]
        let control = |id: &'static str, g: Glyph, area: WindowControlArea| {
            let bg = if id == "exit" { t.danger } else { t.secondary };
            row()
                .id(id)
                .h_full()
                .w(px(34.))
                .justify_center()
                .window_control_area(area)
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .hover(move |s| s.bg(dim(bg, 65)))
                .child(self.icon(g, 14., if id == "exit" { t.text } else { t.muted }))
        };
        let menu = |id: &'static str, m: Menu, width: f32| {
            self.tap(id, Choice::Menu(m), cx)
                .rounded_none()
                .h_full()
                .w(px(width))
                .justify_center()
                .gap(px(5.))
                .when(self.menu == Some(m), |s| {
                    s.bg(rgb(t.raised)).border_b_1().border_color(rgb(t.accent))
                })
        };
        #[cfg_attr(target_os = "macos", allow(unused_mut))]
        let mut bar = row()
            .w_full()
            .h(px(self.metric(34., 39.)))
            .flex_none()
            .bg(rgb(t.bg))
            .when(left_inset > 0., |r| r.pl(px(left_inset)))
            .child(
                menu("iarsee-menu", Menu::Iarsee, 100.)
                    .child(img(WORDMARK.clone()).w(px(76.)).h(px(21.)))
                    .child(self.icon(Glyph::ChevronDown, 10., t.accent)),
            )
            .child(menu("chat-menu", Menu::Chat, 45.).child("Chat"))
            .child(menu("view-menu", Menu::View, 45.).child("View"))
            .child(
                self.tap("palette", Choice::Open(Overlay::Palette), cx)
                    .ml_2()
                    .gap_2()
                    .h(px(self.metric(23., 28.)))
                    .w(px(212.))
                    .px_2()
                    .bg(rgb(t.surface))
                    .border_1()
                    .border_color(rgb(t.border))
                    .text_color(rgb(t.muted))
                    .text_size(px(12.))
                    .child(self.icon(Glyph::SquareTerminal, 14., t.secondary))
                    .child(div().flex_1().child("Jump or run…"))
                    .child(self.display(
                        if crate::platform::IS_MACOS {
                            "⌘K"
                        } else {
                            "CTRL K"
                        },
                        t.muted,
                        10.,
                    )),
            )
            .child(
                row()
                    .id("titlebar-drag")
                    .h_full()
                    .flex_1()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .when(crate::platform::IS_MACOS, |r| {
                        r.on_double_click(|_, w, _| w.titlebar_double_click())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, _| {
                                    if !w.default_prevented() {
                                        this.titlebar_drag = true;
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, w, cx| {
                                if e.pressed_button != Some(MouseButton::Left) {
                                    this.titlebar_drag = false;
                                    return;
                                }
                                if this.titlebar_drag {
                                    this.titlebar_drag = false;
                                    cx.stop_active_drag(w);
                                    w.start_window_move();
                                }
                            }))
                    })
                    .gap(px(3.))
                    .children(
                        [5., 8., 11., 8., 5.].map(|v| div().w(px(1.)).h(px(v)).bg(rgb(t.border))),
                    ),
            )
            .when_some(self.friends.indicator(), |s, label| {
                s.child(
                    self.tap("group-status", Choice::Open(Overlay::Friends), cx)
                        .px_2()
                        .gap_1()
                        .child(dot(t.secondary))
                        .child(tag(label, t.secondary)),
                )
            })
            .when_some(self.contacts.indicator(), |s, label| {
                s.child(
                    self.tap("peer-status", Choice::Open(Overlay::Peers), cx)
                        .px_2()
                        .gap_1()
                        .child(dot(t.accent))
                        .child(tag(label, t.accent)),
                )
            })
            .child(
                row()
                    .gap(px(2.))
                    .px_1()
                    .when(crate::platform::IS_MACOS, |r| r.mr_2())
                    .bg(rgb(t.surface))
                    .child(self.button("detach", Glyph::Restore, Choice::PopChat, cx))
                    .child(self.button("float", Glyph::LayoutGrid, Choice::Float, cx))
                    .child(self.button("split", Glyph::Columns2, Choice::Run("/split".into()), cx))
                    .child(div().w(px(1.)).h(px(13.)).bg(rgb(t.border)))
                    .child(self.button("find", Glyph::Search, Choice::Open(Overlay::Search), cx))
                    .child(self.button("users", Glyph::Users, Choice::Run("/users".into()), cx)),
            );
        #[cfg(not(target_os = "macos"))]
        {
            bar = bar
                .when(
                    !cfg!(target_os = "linux")
                        || matches!(window.window_decorations(), Decorations::Client { .. }),
                    |bar| {
                        bar.child(div().mx_2().h(px(16.)).w(px(1.)).bg(rgb(t.border)))
                            .child(control("min", Glyph::Min, WindowControlArea::Min))
                            .child(control(
                                "max",
                                if window.is_maximized() {
                                    Glyph::Restore
                                } else {
                                    Glyph::Max
                                },
                                WindowControlArea::Max,
                            ))
                            .child(control("exit", Glyph::X, WindowControlArea::Close))
                    },
                )
                .when(
                    cfg!(target_os = "linux")
                        && matches!(window.window_decorations(), Decorations::Server),
                    |bar| bar.pr_2(),
                );
        }
        bar
    }

    pub(super) fn dropdown(
        &self,
        m: Menu,
        fullscreen: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = &self.ws.theme;
        let offset = Self::traffic_light_inset(fullscreen)
            + match m {
                Menu::Iarsee => 4.,
                Menu::Chat => 100.,
                Menu::View => 145.,
            };
        div()
            .absolute()
            .inset_0()
            .top(px(self.metric(34., 39.)))
            .child(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(|this, _, w, cx| this.act(Choice::Close, w, cx))),
            )
            .child(
                col()
                    .absolute()
                    .left(px(offset))
                    .top_0()
                    .occlude()
                    .w(px(246.))
                    .shadow_lg()
                    .bg(rgb(t.surface))
                    .p_1()
                    .border_1()
                    .border_color(rgb(t.border))
                    .children(m.items().into_iter().enumerate().map(
                        |(i, (g, name, shortcut, choice))| {
                            let selected = self.choice == i;
                            self.tap(("menu-row", i), choice, cx)
                                .on_hover(cx.listener(move |this, hovered, _, cx| {
                                    if *hovered {
                                        this.choice = i;
                                        cx.notify()
                                    }
                                }))
                                .gap_2()
                                .px_2()
                                .h(px(29.))
                                .border_l_2()
                                .border_color(if selected {
                                    rgb(t.accent)
                                } else {
                                    dim(t.bg, 0)
                                })
                                .when(selected, |s| s.bg(dim(t.accent, 24)))
                                .child(self.icon(
                                    g,
                                    15.,
                                    if selected { t.accent } else { t.secondary },
                                ))
                                .child(div().flex_1().child(name))
                                .child(tag(shortcut, t.muted))
                        },
                    )),
            )
    }
}
