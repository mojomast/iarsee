use super::*;
use gpui_kit::component::menu::ContextMenuExt;

pub(super) fn body(line: &Line, t: &Theme, color: u32, line_height: f32) -> AnyElement {
    if !line.text.chars().any(char::is_control) {
        return Label::new(line.text.clone())
            .selectable(true)
            .line_height(px(line_height))
            .text_color(rgb(color))
            .into_any_element();
    }
    let mut text = String::new();
    let mut styles = Vec::new();
    for span in formatting::parse(&line.text) {
        let start = text.len();
        text.push_str(&span.text);
        let (fg, bg) = if span.reverse {
            (
                Some(span.bg.unwrap_or(t.bg)),
                Some(span.fg.unwrap_or(color)),
            )
        } else {
            (span.fg, span.bg)
        };
        styles.push((
            start..text.len(),
            HighlightStyle {
                color: fg.map(|c| rgb(c).into()),
                background_color: bg.map(|c| rgb(c).into()),
                font_weight: span.bold.then_some(FontWeight::BOLD),
                font_style: span.italic.then_some(FontStyle::Italic),
                underline: span.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                strikethrough: span.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ));
    }
    StyledText::new(text)
        .with_highlights(styles)
        .into_any_element()
}

fn message(
    line: &Line,
    index: usize,
    ui: &Iarsee,
    narrow: bool,
    pane_width: f32,
    key: Key,
    owner: WeakEntity<Iarsee>,
) -> AnyElement {
    let t = &ui.ws.theme;
    let compact = ui.ws.compact;
    let font_size = if compact {
        (t.font_size - 1.).max(9.)
    } else {
        t.font_size
    };
    let line_height = (font_size * if compact { 1.38 } else { 1.5 }).round();
    let me = line.nick == ui.ws.links[key.0].session.nick;
    let mut name = if me {
        t.accent
    } else {
        name_color(&line.nick, t)
    };
    let mut text = t.text;
    let label = match line.kind {
        Kind::Event => {
            name = t.muted;
            text = t.muted;
            "—"
        }
        Kind::Error => {
            name = t.danger;
            text = t.danger;
            "!"
        }
        Kind::Notice => {
            name = t.secondary;
            text = t.secondary;
            &line.nick
        }
        Kind::Action => {
            text = name;
            &line.nick
        }
        Kind::Chat => &line.nick,
    };
    let bg = t.raised;
    let room = pane_width
        - if narrow {
            120.
        } else if compact {
            190.
        } else {
            235.
        };
    let content = if line.kind != Kind::Action {
        ui.ink_line(&line.text, text, font_size, line_height, room)
    } else {
        None
    };
    let nick_width = if narrow {
        66.
    } else if compact {
        80.
    } else {
        92.
    };
    let nick = ui.ink_line(
        label,
        name,
        font_size,
        line_height,
        nick_width - if compact { 11. } else { 0. },
    );
    let target = if matches!(line.kind, Kind::Chat | Kind::Action | Kind::Notice) {
        ui.nick_target(key, &line.nick)
    } else {
        None
    };
    let links = links::message_urls(line);
    let link_owner = owner.clone();
    row()
        .id(("message", index))
        .w_full()
        .items_start()
        .gap(px(if narrow {
            6.
        } else if compact {
            10.
        } else {
            14.
        }))
        .py(px(if compact { 2. } else { 5. }))
        .px(px(if narrow {
            8.
        } else if compact {
            12.
        } else {
            20.
        }))
        .border_l_2()
        .border_color(if line.highlight {
            rgb(t.accent)
        } else {
            dim(t.bg, 0)
        })
        .when(line.highlight, |s| s.bg(dim(t.accent, 20)))
        .hover(move |s| s.bg(dim(bg, 145)))
        .line_height(px(line_height))
        .font_family(if ui.ws.appearance.pixel_chat {
            "iarsee Pixel"
        } else {
            "Geist"
        })
        .text_size(px(font_size))
        .when(!narrow, |s| {
            s.child(
                row()
                    .flex_none()
                    .h(px(line_height))
                    .w(px(if compact { 36. } else { 43. }))
                    .child(ui.display(line.time.clone(), t.muted, if compact { 11. } else { 12. })),
            )
        })
        .child(
            div()
                .id(("message-nick", index))
                .w(px(nick_width))
                .when(nick.is_some(), |s| s.flex().justify_end())
                .when(compact, |s| {
                    s.border_r_1().border_color(rgb(t.border)).pr(px(10.))
                })
                .flex_none()
                .truncate()
                .text_right()
                .text_color(rgb(name))
                .font_weight(FontWeight::SEMIBOLD)
                .child(nick.map(IntoElement::into_any_element).unwrap_or_else(|| {
                    Label::new(label.to_string())
                        .selectable(true)
                        .line_height(px(line_height))
                        .text_color(rgb(name))
                        .into_any_element()
                }))
                .context_menu(move |menu, _, _| {
                    nick_menu::menu(menu, owner.clone(), target.clone())
                }),
        )
        .child(
            col()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .when(line.kind == Kind::Action, |s| s.italic())
                .child(
                    content
                        .map(IntoElement::into_any_element)
                        .unwrap_or_else(|| body(line, t, text, line_height)),
                )
                .children(links.into_iter().enumerate().map(|(slot, url)| {
                    let label = format!("Review link · {}", url.host_str().unwrap_or_default());
                    let target = links::Target::new(&ui.ws, key, url);
                    let preview = ui.links.preview(&target).cloned();
                    let owner = link_owner.clone();
                    col()
                        .items_start()
                        .gap_1()
                        .pt_1()
                        .child(
                            row()
                                .id(("review-message-link", slot))
                                .max_w_full()
                                .px_2()
                                .border_1()
                                .border_color(rgb(t.border))
                                .text_color(rgb(t.accent))
                                .text_size(px(11.))
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.act(
                                            Choice::Link(links::Action::Review(target.clone())),
                                            window,
                                            cx,
                                        );
                                    });
                                })
                                .child(div().truncate().child(label)),
                        )
                        .when_some(preview, |row, preview| {
                            let width = room.max(1.).min(preview.width as f32);
                            let height = width * preview.height as f32 / preview.width as f32;
                            row.child(img(preview.image).w(px(width)).h(px(height)))
                        })
                })),
        )
        .into_any_element()
}

impl Iarsee {
    pub(super) fn timeline(
        &mut self,
        key: Key,
        narrow: bool,
        pane_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let length = self.ws.buffer(key).lines.len();
        let state = self
            .scrolls
            .entry(key)
            .or_insert_with(|| {
                let scroll = cx.new(|cx| MessageScrollerState::new(length, cx));
                cx.observe(&scroll, |_, _, cx| cx.notify()).detach();
                scroll
            })
            .clone();
        let previous = state.read(cx).item_count();
        if previous != length {
            state.update(cx, |state, cx| {
                if length > previous {
                    let _ = state.append(length - previous, cx);
                } else {
                    state.reset(length, cx);
                }
            });
        }
        let t = &self.ws.theme;
        let buf = self.ws.buffer(key);
        let active = key == self.ws.active;
        let mut panel = col().size_full().overflow_hidden().bg(rgb(t.bg));
        let title = buf.name.clone();
        let topic = if buf.topic.is_empty() {
            if key.1 == 0 {
                self.ws.links[key.0].endpoint.clone()
            } else {
                self.ws.links[key.0].session.name.clone()
            }
        } else {
            buf.topic.clone()
        };
        let heading = row()
            .h(px(self.metric(53., 79.)))
            .w_full()
            .overflow_hidden()
            .flex_none()
            .bg(rgb(t.surface))
            .border_b_1()
            .border_color(rgb(t.border))
            .child(
                col()
                    .pl(px(self.metric(14., 22.)))
                    .gap(px(self.metric(0., 3.)))
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        row()
                            .gap(px(self.metric(4., 7.)))
                            .text_size(px(self.metric(16., 23.)))
                            .font_weight(FontWeight::BOLD)
                            .when(title.starts_with('#'), |s| {
                                s.child(self.icon(
                                    Glyph::Hash,
                                    self.metric(16., 22.),
                                    if active { t.accent } else { t.muted },
                                ))
                            })
                            .child(
                                div()
                                    .truncate()
                                    .child(title.trim_start_matches('#').to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(self.metric(12., 13.)))
                            .text_color(rgb(t.muted))
                            .child(topic),
                    ),
            )
            .when(!narrow && self.ws.appearance.artwork, |s| {
                let a = self.ws.appearance;
                s.child(landscape::channel_art(
                    t,
                    self.ws.compact,
                    &title,
                    a.pixel_icons,
                    (a.motion && !cx.reduce_motion()).then_some(self.art_frame),
                ))
            })
            .when(!active, |s| s.child(tag("FOCUS", t.secondary).mr_4()));
        panel = panel.child(
            self.tap(("header", key.1), Choice::Switch(key), cx)
                .w_full()
                .flex_none()
                .child(heading),
        );
        if length == 0 {
            return panel
                .child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(self.icon(Glyph::MessagesSquare, 28., t.muted))
                        .child(div().text_color(rgb(t.muted)).child(if key.1 == 0 {
                            "Waiting for the server…"
                        } else {
                            "Start the conversation"
                        })),
                )
                .into_any_element();
        }
        let owner = cx.weak_entity();
        let scroller = MessageScroller::new(("conversation", key.1), state, move |index, _, cx| {
            owner
                .read_with(cx, |this, _| {
                    let session = &this.ws.links[key.0].session;
                    match session.buffers[key.1].lines.get(index) {
                        Some(line) => {
                            message(line, index, this, narrow, pane_width, key, owner.clone())
                        }
                        None => div().into_any_element(),
                    }
                })
                .unwrap_or_else(|_| div().into_any_element())
        })
        .with_row_style(StyleRefinement::default().p_0())
        .size_full();
        panel
            .child(col().flex_1().pt(px(9.)).overflow_hidden().child(scroller))
            .into_any_element()
    }
}
