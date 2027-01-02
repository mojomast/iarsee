use super::*;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Theme as KitTheme, ThemeMode};

use crate::portraits::avatar_with_custom;

impl Iarsee {
    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.ws.theme;
        let network = self.ws.active.0;
        let mut list = col()
            .id("networks")
            .flex_1()
            .px(px(self.metric(6., 11.)))
            .py(px(self.metric(6., 14.)))
            .overflow_y_scroll();
        for (n, link) in self.ws.links.iter().enumerate() {
            let s = &link.session;
            let state = if n == 0 {
                "Offline demo"
            } else if s.online {
                "Connected"
            } else if link.running() {
                "Connecting…"
            } else {
                "Disconnected"
            };
            let color = if n == 0 {
                t.secondary
            } else if s.online {
                t.accent
            } else {
                t.warning
            };
            list = list.child(
                self.tap(("network", n), Choice::Switch((n, 0)), cx)
                    .h(px(self.metric(41., 55.)))
                    .flex_none()
                    .gap(px(self.metric(8., 11.)))
                    .pl(px(self.metric(7., 10.)))
                    .pr_2()
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(if n == network { t.raised } else { t.surface }))
                    .child(
                        row()
                            .size(px(self.metric(22., 30.)))
                            .justify_center()
                            .rounded(px(t.radius.min(self.metric(4., 32.))))
                            .bg(dim(color, 27))
                            .child(self.icon(Glyph::Radio, self.metric(15., 19.), color)),
                    )
                    .child(
                        col()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(s.name.clone()),
                            )
                            .child(div().text_size(px(11.)).text_color(rgb(color)).child(state)),
                    )
                    .child(self.icon(
                        if n == network {
                            Glyph::ChevronDown
                        } else {
                            Glyph::ChevronRight
                        },
                        14.,
                        t.muted,
                    )),
            );
            if n != network {
                continue;
            }
            for direct in [false, true] {
                list = list.child(
                    row()
                        .mt(px(self.metric(8., 14.)))
                        .mb(px(self.metric(2., 4.)))
                        .px_2()
                        .h(px(self.metric(23., 28.)))
                        .flex_none()
                        .justify_between()
                        .child(self.display(
                            if direct {
                                "DIRECT MESSAGES"
                            } else {
                                "CHANNELS"
                            },
                            t.muted,
                            11.,
                        ))
                        .when(!direct, |r| {
                            r.child(self.button(
                                "join",
                                Glyph::Plus,
                                Choice::Open(Overlay::Join),
                                cx,
                            ))
                        }),
                );
                for (b, buf) in s.buffers.iter().enumerate().skip(1) {
                    let key = (n, b);
                    if self.ws.hidden.contains(&key)
                        || s.channel_target(&buf.name).is_some() == direct
                    {
                        continue;
                    }
                    let selected = key == self.ws.active;
                    let marked = buf.mentions > 0;
                    let color = if selected {
                        t.accent
                    } else if buf.unread > 0 {
                        t.text
                    } else {
                        t.muted
                    };
                    let label = buf.name.trim_start_matches('#').to_string();
                    list = list.child(
                        self.tap(("buffer", b), Choice::Switch(key), cx)
                            .h(px(if direct {
                                self.metric(26., 39.)
                            } else {
                                self.metric(24., 34.)
                            }))
                            .flex_none()
                            .px(px(self.metric(7., 11.)))
                            .gap(px(self.metric(7., 10.)))
                            .border_l_2()
                            .border_color(if selected {
                                rgb(t.accent)
                            } else {
                                dim(t.bg, 0)
                            })
                            .text_color(rgb(color))
                            .when(selected, |r| {
                                r.bg(dim(t.accent, 26)).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!direct, |r| {
                                r.child(self.icon(Glyph::Hash, self.metric(13., 15.), color))
                            })
                            .when(direct, |r| {
                                r.child(avatar_with_custom(
                                    &label,
                                    t,
                                    self.ws.compact,
                                    self.avatars.get(&label),
                                ))
                            })
                            .child(div().flex_1().truncate().child(label))
                            .when(buf.unread > 0, |r| {
                                r.child(
                                    tag(
                                        buf.unread.to_string(),
                                        if marked { t.bg } else { t.secondary },
                                    )
                                    .px(px(5.))
                                    .rounded(px(3.))
                                    .bg(if marked {
                                        rgb(t.accent)
                                    } else {
                                        dim(t.secondary, 24)
                                    }),
                                )
                            }),
                    );
                }
            }
            list = list.child(div().h_3().flex_none());
        }
        col()
            .w(px(self.sidebar_width()))
            .h_full()
            .flex_none()
            .bg(rgb(t.surface))
            .border_r_1()
            .border_color(rgb(t.border))
            .child(list)
            .child(
                self.tap("connect", Choice::Open(Overlay::Connect), cx)
                    .mx(px(self.metric(7., 12.)))
                    .mb(px(self.metric(7., 12.)))
                    .h(px(self.metric(28., 36.)))
                    .flex_none()
                    .border_1()
                    .border_color(rgb(t.border))
                    .justify_center()
                    .gap_2()
                    .text_size(px(self.metric(12., 13.)))
                    .text_color(rgb(t.accent))
                    .child(self.icon(Glyph::Plus, 15., t.accent))
                    .child("Connect to network"),
            )
            .child(
                row()
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .h(px(self.metric(38., 57.)))
                    .flex_none()
                    .px(px(self.metric(7., 12.)))
                    .gap(px(self.metric(2., 4.)))
                    .child(avatar_with_custom(
                        &self.ws.links[network].session.nick,
                        t,
                        self.ws.compact,
                        self.avatars.get(&self.ws.links[network].session.nick),
                    ))
                    .child(
                        div()
                            .ml_1()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.ws.links[network].session.nick.clone()),
                    )
                    .child(self.button("themes", Glyph::Palette, Choice::Open(Overlay::Themes), cx))
                    .child(self.button(
                        "plugins",
                        Glyph::Puzzle,
                        Choice::Open(Overlay::Plugins),
                        cx,
                    ))
                    .child(self.button(
                        "settings",
                        Glyph::Settings2,
                        Choice::Open(Overlay::Settings),
                        cx,
                    )),
            )
    }

    fn members(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.ws.theme;
        let names = &self.ws.buffer(self.ws.active).users;
        let owner = cx.weak_entity();
        let list = uniform_list("member-list", names.len(), move |range, _, cx| {
            owner
                .read_with(cx, |this, _| {
                    let t = &this.ws.theme;
                    let buf = this.ws.buffer(this.ws.active);
                    range
                        .filter_map(|i| {
                            let raw = buf.users.get(i)?;
                            let nick = raw.trim_start_matches(['@', '+', '~', '&', '%']);
                            let prefix = &raw[..raw.len() - nick.len()];
                            let name = nick.to_string();
                            let me = nick == this.ws.links[this.ws.active.0].session.nick;
                            let color = if prefix.contains('@') {
                                t.accent
                            } else {
                                t.secondary
                            };
                            let weak = owner.clone();
                            let menu_owner = owner.clone();
                            let target = this.nick_target(this.ws.active, nick);
                            let message = target.clone();
                            let bg = t.raised;
                            Some(
                                row()
                                    .id(("nick", i))
                                    .w_full()
                                    .cursor_pointer()
                                    .h(px(this.metric(24., 36.)))
                                    .gap(px(this.metric(7., 10.)))
                                    .rounded(px(t.radius.min(this.metric(3., 32.))))
                                    .px_2()
                                    .hover(move |s| s.bg(rgb(bg)))
                                    .child(avatar_with_custom(
                                        nick,
                                        t,
                                        this.ws.compact,
                                        this.avatars.get(nick),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(this.metric(12., 13.)))
                                            .text_color(rgb(if me { t.accent } else { t.text }))
                                            .flex_1()
                                            .truncate()
                                            .child(name.clone()),
                                    )
                                    .child(
                                        tag(prefix.to_string(), color)
                                            .text_right()
                                            .w(px(17.))
                                            .flex_none(),
                                    )
                                    .on_click(move |_, window, cx| {
                                        if let Some(target) = &message {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.message_nick(target, window, cx)
                                            });
                                        }
                                    })
                                    .context_menu(move |menu, _, _| {
                                        nick_menu::menu(menu, menu_owner.clone(), target.clone())
                                    }),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .w_full()
        .flex_1();
        col()
            .w(px(self.member_width()))
            .h_full()
            .px(px(self.metric(4., 8.)))
            .bg(rgb(t.surface))
            .border_l_1()
            .border_color(rgb(t.border))
            .child(
                row()
                    .h(px(self.metric(33., 48.)))
                    .flex_none()
                    .px_2()
                    .justify_between()
                    .child(self.display(format!("MEMBERS   {:02}", names.len()), t.muted, 11.))
                    .child(self.button(
                        "hide-members",
                        Glyph::PanelRight,
                        Choice::Run("/users".into()),
                        cx,
                    )),
            )
            .child(list)
    }

    fn composer(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.ws.theme;
        row()
            .flex_none()
            .m(px(self.metric(8., 14.)))
            .mt(px(self.metric(4., 10.)))
            .h(px(self.metric(36., 52.)))
            .px(px(self.metric(5., 9.)))
            .gap(px(self.metric(3., 8.)))
            .bg(rgb(t.surface))
            .border_1()
            .border_color(dim(t.accent, 90))
            .rounded(px(t.radius.min(self.metric(2., 6.))))
            .child(self.button(
                "command",
                Glyph::SquareTerminal,
                Choice::Open(Overlay::Palette),
                cx,
            ))
            .child(
                div()
                    .max_w(px(110.))
                    .truncate()
                    .pr_2()
                    .border_r_1()
                    .border_color(rgb(t.border))
                    .text_size(px(12.))
                    .text_color(rgb(t.accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.ws.buffer(self.ws.active).name.clone()),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.composer)
                        .appearance(false)
                        .when(self.ws.compact, |i| i.small()),
                ),
            )
            .child(
                row()
                    .id("send")
                    .cursor_pointer()
                    .rounded(px(t.radius.min(self.metric(3., 32.))))
                    .justify_center()
                    .gap_1()
                    .px_2()
                    .h(px(self.metric(24., 34.)))
                    .bg(rgb(t.accent))
                    .on_click(cx.listener(|this, _, w, cx| this.act(Choice::Send, w, cx)))
                    .hover({
                        let c = t.accent;
                        move |s| s.bg(dim(c, 192))
                    })
                    .child(self.display("SEND", t.bg, 11.))
                    .child(self.icon(Glyph::ArrowUp, self.metric(15., 19.), t.bg)),
            )
    }

    fn switchbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.ws.theme;
        let n = self.ws.active.0;
        let link = &self.ws.links[n];
        let mut tabs = row()
            .id("switchbar")
            .min_w_0()
            .flex_1()
            .h_full()
            .overflow_x_scroll();
        for (b, buf) in link.session.buffers.iter().enumerate() {
            if self.ws.hidden.contains(&(n, b)) {
                continue;
            }
            let current = b == self.ws.active.1;
            tabs = tabs.child(
                self.tap(("tab", b), Choice::Switch((n, b)), cx)
                    .text_size(px(12.))
                    .px(px(self.metric(10., 13.)))
                    .h_full()
                    .gap_1()
                    .flex_none()
                    .rounded_none()
                    .text_color(rgb(if current { t.accent } else { t.muted }))
                    .when(current, |s| {
                        s.bg(dim(t.accent, 18))
                            .border_t_2()
                            .border_color(rgb(t.accent))
                    })
                    .when(buf.unread > 0, |s| s.child(dot(t.secondary)))
                    .child(buf.name.clone())
                    .child(div().ml_1().w(px(1.)).h(px(11.)).bg(rgb(t.border))),
            );
        }
        row()
            .h(px(self.metric(26., 33.)))
            .w_full()
            .flex_none()
            .border_t_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.surface))
            .when_some(self.hidden_room_status(), |bar, status| {
                bar.child(
                    self.tap("return-to-room", Choice::Open(Overlay::Rooms), cx)
                        .flex_none()
                        .h_full()
                        .px_2()
                        .gap_2()
                        .bg(dim(t.accent, 24))
                        .border_r_1()
                        .border_color(rgb(t.border))
                        .child(self.icon(Glyph::MessagesSquare, 14., t.accent))
                        .child(tag("Private room", t.text))
                        .child(tag(status, t.secondary))
                        .child(tag("Return", t.accent))
                        .child(self.icon(Glyph::ChevronRight, 12., t.accent))
                        .tooltip({
                            let colors = (t.raised, t.border, t.text, t.accent);
                            move |_, cx| {
                                cx.new(|_| {
                                    chrome::Hint(
                                        "Return to manage or leave the room   /rooms",
                                        colors,
                                    )
                                })
                                .into()
                            }
                        }),
                )
            })
            .child(tabs)
            .child(
                self.tap("status", Choice::Switch((n, 0)), cx)
                    .px_3()
                    .h_full()
                    .gap_2()
                    .child(dot(if link.session.online {
                        t.accent
                    } else {
                        t.secondary
                    }))
                    .child(self.display(
                        if n == 0 {
                            "OFFLINE DEMO"
                        } else if !link.session.online {
                            "OFFLINE"
                        } else if link.tls {
                            "TLS"
                        } else {
                            "PLAIN TCP"
                        },
                        t.muted,
                        11.,
                    )),
            )
    }
}

impl Render for Iarsee {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.ws.theme.clone();
        let light = (t.bg >> 16) > 150;
        if self.light != Some(light) {
            self.light = Some(light);
            KitTheme::change(
                if light {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                },
                Some(window),
                cx,
            );
        }
        self.scale = window.scale_factor();
        let duration = if self.ws.appearance.motion && !cx.reduce_motion() {
            Duration::from_millis(t.motion_ms)
        } else {
            Duration::ZERO
        };
        let width = f32::from(window.viewport_size().width);
        let dock = if self.docked.is_some() {
            (width * 0.30).clamp(270., 380.)
        } else {
            0.
        };
        let show = self.ws.members
            && dock == 0.
            && !self.ws.buffer(self.ws.active).users.is_empty()
            && (self.ws.other.is_none() || width > 1170.);
        let members = transition(
            "member-width",
            if show { self.member_width() } else { 0. },
            Transition::new(duration).easing(Easing::EaseOut),
            window,
            cx,
        );
        let sidebar_width = self.sidebar_width();
        let main_width = width - sidebar_width - members - dock;
        self.art_visible =
            main_width >= 625. && (self.ws.other.is_none() || self.floating.is_some());
        let mut chats = row().relative().flex_1().min_h_0().overflow_hidden();
        let active = self.ws.active;
        if let Some(other) = self.ws.other {
            let (left, right) = if self.swapped {
                (other, active)
            } else {
                (active, other)
            };
            if let Some(floating) = self.floating.as_ref() {
                let height = (f32::from(window.viewport_size().height) - 148.).max(210.);
                let w = floating.width.min(main_width - 12.);
                let h = floating.height.min(height - 12.);
                let x = floating.x.clamp(0., (main_width - w - 4.).max(0.));
                let y = floating.y.clamp(0., (height - h - 4.).max(0.));
                let strip = row()
                    .id("float-drag")
                    .w_full()
                    .h(px(30.))
                    .flex_none()
                    .justify_between()
                    .px_2()
                    .cursor(CursorStyle::OpenHand)
                    .bg(rgb(t.raised))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, _| {
                            if let Some(f) = &mut this.floating {
                                f.drag = Some((
                                    false,
                                    f32::from(e.position.x) - x,
                                    f32::from(e.position.y) - y,
                                ));
                            }
                        }),
                    )
                    .child(tag("FLOATING", t.muted))
                    .child(
                        self.tap("dock", Choice::Float, cx)
                            .px_2()
                            .child(tag("Dock", t.accent)),
                    );
                let grip = row()
                    .id("float-size")
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(19.))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .bg(rgb(t.raised))
                    .justify_center()
                    .child(self.icon(Glyph::Grip, 12., t.muted))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, _| {
                            if let Some(f) = &mut this.floating {
                                f.drag = Some((
                                    true,
                                    f32::from(e.position.x) - w,
                                    f32::from(e.position.y) - h,
                                ));
                            }
                        }),
                    );
                let back = self.timeline(left, main_width < 625., main_width, cx);
                let front = self.timeline(right, true, w - 2., cx);
                chats = chats
                    .child(col().id("background").size_full().child(back))
                    .child(
                        col()
                            .id("floating")
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(w))
                            .h(px(h))
                            .border_1()
                            .border_color(rgb(if active == right {
                                t.accent
                            } else {
                                t.secondary
                            }))
                            .rounded(px(t.radius.min(self.metric(3., 8.))))
                            .shadow_xl()
                            .bg(rgb(t.surface))
                            .overflow_hidden()
                            .occlude()
                            .child(strip)
                            .child(col().flex_1().child(front))
                            .child(grip),
                    );
            } else {
                let ratio = self.split_ratio;
                chats = chats
                    .child(
                        col()
                            .id("left")
                            .w(relative(ratio))
                            .h_full()
                            .child(self.timeline(left, true, main_width * ratio, cx)),
                    )
                    .child(
                        div()
                            .id("resize")
                            .w(px(5.))
                            .h_full()
                            .flex_none()
                            .bg(rgb(t.border))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .hover(move |s| s.bg(rgb(t.accent)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| this.resizing = true),
                            ),
                    )
                    .child(col().id("right").flex_1().h_full().child(self.timeline(
                        right,
                        true,
                        main_width * (1. - ratio) - 5.,
                        cx,
                    )));
            }
        } else {
            chats = chats.child(self.timeline(active, main_width < 625., main_width, cx));
        }
        let center = col()
            .flex_1()
            .h_full()
            .child(chats)
            .child(self.composer(cx));
        let mut app = col()
            .relative()
            .size_full()
            .bg(rgb(t.bg))
            .overflow_hidden()
            .font_family(if self.ws.appearance.pixel_ui {
                "iarsee Pixel"
            } else {
                "Geist"
            })
            .text_size(px(self.metric(12., 14.)))
            .text_color(rgb(t.text))
            .capture_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &menu_actions::Directory, w, cx| {
                this.act(Choice::Open(Overlay::Directory), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Friends, w, cx| {
                this.act(Choice::Open(Overlay::Friends), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Contacts, w, cx| {
                this.act(Choice::Open(Overlay::Peers), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Links, w, cx| {
                this.act(Choice::Open(Overlay::Links), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Desktop, w, cx| {
                this.act(Choice::Open(Overlay::Desktop), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Avatars, w, cx| {
                this.act(Choice::Open(Overlay::Avatars), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Shortcuts, w, cx| {
                this.act(Choice::Open(Overlay::Shortcuts), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::NextUnread, w, cx| {
                this.act(Choice::NextUnread, w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Marketplace, w, cx| {
                this.act(Choice::Open(Overlay::Catalog), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::ScriptStudio, w, cx| {
                this.act(Choice::Open(Overlay::Studio), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::AppStudio, w, cx| {
                this.act(Choice::Open(Overlay::AppStudio), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Workspaces, w, cx| {
                this.act(Choice::Open(Overlay::Workspaces), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Pixels, w, cx| {
                this.act(Choice::Open(Overlay::Pixels), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::About, w, cx| {
                this.act(Choice::Open(Overlay::About), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Settings, w, cx| {
                this.act(Choice::Open(Overlay::Settings), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Connect, w, cx| {
                this.act(Choice::Open(Overlay::Connect), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Join, w, cx| {
                this.act(Choice::Open(Overlay::Join), w, cx);
            }))
            .on_action(
                cx.listener(|this, _: &menu_actions::CloseConversation, w, cx| {
                    this.act(Choice::Run("/close".into()), w, cx);
                }),
            )
            .on_action(cx.listener(|_, _: &menu_actions::CloseWindow, w, _| {
                w.remove_window();
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Search, w, cx| {
                this.act(Choice::Open(Overlay::Search), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Palette, w, cx| {
                this.act(Choice::Open(Overlay::Palette), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::ToggleSplit, w, cx| {
                this.act(Choice::Run("/split".into()), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::FloatOrDock, w, cx| {
                this.act(Choice::Float, w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::ToggleMembers, w, cx| {
                this.act(Choice::Run("/users".into()), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Themes, w, cx| {
                this.act(Choice::Open(Overlay::Themes), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Appearance, w, cx| {
                this.act(Choice::Open(Overlay::Appearance), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::ToggleCompact, w, cx| {
                this.act(Choice::Density, w, cx);
            }))
            .on_action(cx.listener(|_, _: &menu_actions::ToggleFullscreen, w, _| {
                w.toggle_fullscreen();
            }))
            .on_action(cx.listener(|_, _: &menu_actions::Minimize, w, _| {
                w.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &menu_actions::Zoom, w, _| {
                w.zoom_window();
            }))
            .on_action(
                cx.listener(|this, _: &menu_actions::NextConversation, w, cx| {
                    this.act(Choice::Run("/next".into()), w, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &menu_actions::PrevConversation, w, cx| {
                    this.act(Choice::Run("/prev".into()), w, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &menu_actions::CommandHelp, w, cx| {
                this.act(Choice::Run("/help".into()), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Demos, w, cx| {
                this.act(Choice::Open(Overlay::Demos), w, cx);
            }))
            .on_action(cx.listener(|this, _: &menu_actions::Plugins, w, cx| {
                this.act(Choice::Open(Overlay::Plugins), w, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.desktop_mouse_up(cx);
                    this.resizing = false;
                    this.titlebar_drag = false;
                    if let Some(f) = &mut this.floating {
                        f.drag = None;
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
                this.desktop_mouse_move(e, window, cx);
                if let Some(f) = &mut this.floating
                    && let Some((resize, dx, dy)) = f.drag
                {
                    if e.pressed_button != Some(MouseButton::Left) {
                        f.drag = None;
                        return;
                    }
                    let x = f32::from(e.position.x) - dx;
                    let y = f32::from(e.position.y) - dy;
                    let max_h = f32::from(window.viewport_size().height) - 160.;
                    if resize {
                        f.width = x.clamp(270., (main_width - 12.).max(270.));
                        f.height = y.clamp(200., max_h.max(200.));
                    } else {
                        f.x = x.clamp(0., (main_width - f.width).max(0.));
                        f.y = y.clamp(0., (max_h - f.height).max(0.));
                    }
                    cx.notify();
                }
                if this.resizing {
                    if e.pressed_button != Some(MouseButton::Left) {
                        this.resizing = false;
                        return;
                    }
                    this.split_ratio =
                        ((f32::from(e.position.x) - sidebar_width) / main_width).clamp(0.28, 0.72);
                    cx.notify();
                }
            }))
            .child(self.title(window, cx))
            .child(
                row()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .child(self.sidebar(cx))
                    .child(center)
                    .when(dock > 0., |r| r.child(self.app_dock(dock, cx)))
                    .when(members > 0.5, |r| {
                        r.child(
                            div()
                                .w(px(members))
                                .flex_none()
                                .h_full()
                                .overflow_hidden()
                                .child(self.members(cx)),
                        )
                    }),
            )
            .child(self.switchbar(cx))
            .child(self.desktop_widgets(window, cx));
        if let Some(menu) = self.menu {
            app = app.child(self.dropdown(menu, window.is_fullscreen(), cx));
        }
        if self.overlay.is_some() || self.ws.results.is_some() {
            let layer = self
                .room_traversal(row(), cx)
                .track_focus(&self.panel_focus)
                .absolute()
                .inset_0()
                // Match chrome::title on every platform, including during reveal.
                .top(px(self.metric(34., 39.)))
                .overflow_hidden()
                .justify_center()
                .child(
                    div()
                        .id("scrim")
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x020510a6))
                        .occlude()
                        .on_click(cx.listener(|this, _, w, cx| this.act(Choice::Close, w, cx))),
                )
                .child(
                    div()
                        .occlude()
                        .child(if self.overlay == Some(Overlay::About) {
                            self.about(cx).into_any_element()
                        } else {
                            self.dialog(window, cx)
                        }),
                );
            app = if cx.reduce_motion() || duration.is_zero() {
                app.child(layer)
            } else {
                app.child(
                    layer.with_animation("reveal", Animation::new(duration), |s, f| {
                        s.opacity(f).pt(px((1. - f).powi(3) * 22.))
                    }),
                )
            };
        }
        if !self.ws.alert.is_empty() {
            app = app.child(
                self.tap("dismiss", Choice::Dismiss, cx)
                    .absolute()
                    .bottom(px(52.))
                    .right(px(22.))
                    .bg(rgb(t.raised))
                    .border_1()
                    .border_color(rgb(t.secondary))
                    .shadow_lg()
                    .p_3()
                    .gap_3()
                    .max_w(px(485.))
                    .child(self.ws.alert.clone())
                    .child(self.icon(Glyph::X, 14., t.muted)),
            );
        }
        app
    }
}
