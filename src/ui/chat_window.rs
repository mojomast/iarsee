//! Native conversation windows. The host owns the transcript and network;
//! each window owns its input, scroll position, and send feedback.
use super::*;
use crate::{model::Buffer, workspace::Link};

#[derive(Clone)]
struct Conversation {
    key: Key,
    connection_id: u64,
    endpoint: String,
    name: String,
    channel: bool,
}

impl Conversation {
    fn capture(ws: &Workspace, key: Key) -> Option<Self> {
        if key.1 == 0 || ws.hidden.contains(&key) {
            return None;
        }
        let link = ws.links.get(key.0)?;
        let buffer = link.session.buffers.get(key.1)?;
        Some(Self {
            key,
            connection_id: link.connection_id(),
            endpoint: link.endpoint.clone(),
            name: buffer.name.clone(),
            channel: link.session.channel_target(&buffer.name).is_some(),
        })
    }

    fn resolve<'a>(&self, ws: &'a Workspace) -> Option<(&'a Link, &'a Buffer)> {
        let link = ws.links.get(self.key.0)?;
        let buffer = link.session.buffers.get(self.key.1)?;
        self.matches(
            link.connection_id(),
            &link.endpoint,
            &buffer.name,
            ws.hidden.contains(&self.key),
        )
        .then_some((link, buffer))
    }

    fn matches(&self, connection_id: u64, endpoint: &str, name: &str, hidden: bool) -> bool {
        !hidden
            && connection_id == self.connection_id
            && endpoint == self.endpoint
            && name == self.name
    }

    fn unavailable(&self, ws: &Workspace, link: &Link) -> Option<&'static str> {
        if self.key.0 == 0 {
            None
        } else if !link.running() || !link.session.online {
            Some("Disconnected · waiting for the connection")
        } else if self.channel && !ws.channel_joined(self.key) {
            Some("You are no longer in this channel")
        } else {
            None
        }
    }
}

const CLOSED: &str = "This conversation is closed. Detach it again from the main window.";

struct ChatWindow {
    host: WeakEntity<Iarsee>,
    conversation: Conversation,
    composer: Entity<InputState>,
    scroll: Entity<MessageScrollerState>,
    closed: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Iarsee {
    pub(super) fn pop_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conversation) = Conversation::capture(&self.ws, self.ws.active) else {
            self.ws.alert = "Select a channel or private conversation to detach.".into();
            cx.notify();
            return;
        };
        let host = cx.weak_entity();
        let display_id = window.display(cx).map(|display| display.id());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                display_id,
                size(px(580.), px(520.)),
                cx,
            ))),
            window_min_size: Some(size(px(340.), px(260.))),
            display_id,
            is_movable: true,
            is_resizable: true,
            ..Default::default()
        };
        open_window(options, cx, move |window, cx| {
            window.set_window_title(&format!(
                "{} · {} — iarsee",
                conversation.name, conversation.endpoint
            ));
            cx.new(|cx: &mut Context<ChatWindow>| {
                let composer =
                    cx.new(|cx| InputState::new(window, cx).placeholder("Write a message"));
                let scroll = cx.new(|cx| {
                    MessageScrollerState::new(0, cx).with_alignment(ListAlignment::Bottom)
                });
                let mut subscriptions = vec![
                    cx.subscribe_in(
                        &composer,
                        window,
                        |this, _, event, window, cx| match event {
                            InputEvent::PressEnter { .. } => this.send(window, cx),
                            InputEvent::Change if this.error.take().is_some() => cx.notify(),
                            _ => {}
                        },
                    ),
                    cx.observe(&scroll, |_, _, cx| cx.notify()),
                ];
                if let Some(owner) = host.upgrade() {
                    subscriptions.push(cx.observe(&owner, |this, owner, cx| {
                        // A tab can reopen on the same buffer slot after /close.
                        this.closed |= this.conversation.resolve(&owner.read(cx).ws).is_none();
                        cx.notify();
                    }));
                    subscriptions.push(cx.observe_release_in(&owner, window, |_, _, window, _| {
                        window.remove_window();
                    }));
                }
                composer.update(cx, |input, cx| input.focus(window, cx));
                ChatWindow {
                    host,
                    conversation,
                    composer,
                    scroll,
                    closed: false,
                    error: None,
                    _subscriptions: subscriptions,
                }
            })
        })
        .detach_and_log_err(cx);
    }
}

impl ChatWindow {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.composer.read(cx).value().to_string();
        let text = value.trim();
        if text.is_empty() || self.closed {
            return;
        }
        let Ok(result) = self.host.update(cx, |host, cx| {
            let Some((link, _)) = self.conversation.resolve(&host.ws) else {
                self.closed = true;
                return Ok(false);
            };
            if self.conversation.unavailable(&host.ws, link).is_some() {
                return Ok(false);
            }
            host.ws.send_chat_message(self.conversation.key, text)?;
            cx.notify();
            Ok::<_, String>(true)
        }) else {
            window.remove_window();
            return;
        };
        match result {
            Ok(true) => {
                self.error = None;
                self.composer.update(cx, |input, cx| {
                    input.set_value(String::new(), window, cx);
                    input.focus(window, cx);
                });
            }
            Ok(false) => {}
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}

impl Render for ChatWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.host.upgrade() else {
            window.remove_window();
            return div();
        };
        let host = owner.read(cx);
        let ws = &host.ws;
        let t = ws.theme.clone();
        let compact = ws.compact;
        let pixel_ui = ws.appearance.pixel_ui;
        let resolved = self.conversation.resolve(ws);
        self.closed |= resolved.is_none();
        let (count, topic, unavailable) =
            if let Some((link, buffer)) = resolved.filter(|_| !self.closed) {
                (
                    buffer.lines.len(),
                    buffer.topic.clone(),
                    self.conversation.unavailable(ws, link),
                )
            } else {
                (0, String::new(), Some(CLOSED))
            };
        let icon = host.icon(Glyph::MessagesSquare, 17., t.accent);
        let previous = self.scroll.read(cx).item_count();
        if previous != count {
            self.scroll.update(cx, |state, cx| {
                if count > previous {
                    let _ = state.append(count - previous, cx);
                } else {
                    state.reset(count, cx);
                }
            });
        }

        let host = self.host.clone();
        let conversation = self.conversation.clone();
        let scroller = MessageScroller::new(
            "detached-transcript",
            self.scroll.clone(),
            move |i, _, cx| {
                host.read_with(cx, |host, _| {
                    let Some((link, buffer)) = conversation.resolve(&host.ws) else {
                        return div().into_any_element();
                    };
                    buffer.lines.get(i).map_or_else(
                        || div().into_any_element(),
                        |line| message(line, &link.session.nick, &host.ws),
                    )
                })
                .unwrap_or_else(|_| div().into_any_element())
            },
        )
        .with_row_style(StyleRefinement::default().p_0())
        .size_full();

        let accent = t.accent;
        col()
            .size_full()
            .overflow_hidden()
            .bg(rgb(t.bg))
            .text_color(rgb(t.text))
            .text_size(px(13.))
            .font_family(if pixel_ui { "iarsee Pixel" } else { "Geist" })
            .child(
                row()
                    .flex_none()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .bg(rgb(t.surface))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(icon)
                    .child(
                        col()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(17.))
                                    .child(self.conversation.name.clone()),
                            )
                            .child(tag(self.conversation.endpoint.clone(), t.secondary).truncate())
                            .when(!topic.is_empty(), |header| {
                                header.child(div().truncate().text_color(rgb(t.muted)).child(topic))
                            }),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .overflow_hidden()
                    .when(count != 0, |pane| pane.child(scroller))
                    .when(count == 0 && !self.closed, |pane| {
                        pane.items_center()
                            .justify_center()
                            .text_color(rgb(t.muted))
                            .child("Start the conversation")
                    }),
            )
            .child(
                col()
                    .flex_none()
                    .bg(rgb(t.surface))
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .px_3()
                    .py_2()
                    .gap_1()
                    .children(
                        unavailable
                            .or(self.error.as_deref())
                            .map(|notice| div().text_color(rgb(t.danger)).child(notice.to_owned())),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(
                                Input::new(&self.composer).when(compact, |input| input.small()),
                            ))
                            .child(
                                row()
                                    .id("detached-send")
                                    .flex_none()
                                    .px_3()
                                    .h(px(30.))
                                    .rounded(px(t.radius.min(4.)))
                                    .when(unavailable.is_none(), |button| {
                                        button
                                            .bg(rgb(accent))
                                            .text_color(rgb(t.bg))
                                            .cursor_pointer()
                                            .hover(move |style| style.bg(dim(accent, 192)))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.send(window, cx);
                                            }))
                                    })
                                    .when_some(unavailable, |button, _| {
                                        button.bg(rgb(t.raised)).text_color(rgb(t.muted))
                                    })
                                    .child("Send"),
                            ),
                    ),
            )
    }
}

fn message(line: &Line, nick: &str, ws: &Workspace) -> AnyElement {
    let t = &ws.theme;
    let name = match line.kind {
        Kind::Event => t.muted,
        Kind::Error => t.danger,
        Kind::Notice => t.secondary,
        _ if line.nick == nick => t.accent,
        _ => name_color(&line.nick, t),
    };
    let color = match line.kind {
        Kind::Chat => t.text,
        _ => name,
    };
    let font_size = if ws.compact {
        (t.font_size - 1.).max(9.)
    } else {
        t.font_size
    };
    let line_height = (font_size * 1.5).round();
    let label = match line.kind {
        Kind::Event => "—",
        Kind::Error => "!",
        _ => &line.nick,
    };
    row()
        .items_start()
        .gap_2()
        .px_3()
        .py(px(if ws.compact { 2. } else { 4. }))
        .font_family(if ws.appearance.pixel_chat {
            "iarsee Pixel"
        } else {
            "Geist"
        })
        .text_size(px(font_size))
        .line_height(px(line_height))
        .when(line.highlight, |line| line.bg(dim(t.accent, 20)))
        .child(
            div()
                .flex_none()
                .w(px(38.))
                .text_color(rgb(t.muted))
                .child(line.time.clone()),
        )
        .child(
            div()
                .flex_none()
                .w(px(76.))
                .truncate()
                .text_color(rgb(name))
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .when(line.kind == Kind::Action, |s| s.italic())
                .child(timeline::body(line, t, color, line_height)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::Conversation;

    #[test]
    fn a_reused_slot_or_hidden_conversation_is_stale() {
        let conversation = Conversation {
            key: (1, 2),
            connection_id: 4,
            endpoint: "irc.example:6697".into(),
            name: "#chat".into(),
            channel: true,
        };
        assert!(conversation.matches(4, "irc.example:6697", "#chat", false));
        assert!(!conversation.matches(5, "irc.example:6697", "#chat", false));
        assert!(!conversation.matches(4, "other.example:6697", "#chat", false));
        assert!(!conversation.matches(4, "irc.example:6697", "#other", false));
        assert!(!conversation.matches(4, "irc.example:6697", "#chat", true));
    }
}
