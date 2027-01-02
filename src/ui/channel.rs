use super::*;
use crate::channel::{Change, Editor, MemberAction, Review, Tab, Target, supports_flag};

const PAGE_SIZE: usize = 4;

#[derive(Clone)]
enum Control {
    Tab(Tab),
    Refresh,
    Review(Change),
    Confirm,
    Cancel,
    Page(usize),
}

impl Iarsee {
    fn channel_target(&self) -> Option<Target> {
        let scope = self.ws.app_scope()?;
        let link = &self.ws.links[scope.key.0];
        if scope.key.0 != 0 && !link.running() {
            return None;
        }
        let nick = link.session.nick.clone();
        if nick.is_empty() || nick.chars().any(crate::plugins::unsafe_display_char) {
            return None;
        }
        Some(Target {
            scope,
            nick,
            revision: self.ws.revision,
        })
    }

    fn channel_editor(&self) -> Option<&Editor> {
        let editor = self.ws.channel.editor.as_ref()?;
        (self.channel_target().as_ref() == Some(&editor.target)).then_some(editor)
    }

    pub(super) fn open_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.channel_target() else {
            self.ws.channel.editor = None;
            return;
        };
        let topic = &self.ws.links[target.scope.key.0].session.buffers[target.scope.key.1].topic;
        self.ws.channel.open(target, topic);
        self.channel_refresh();
        self.channel_prompt("", window, cx);
    }

    fn channel_prompt(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx);
            input.focus(window, cx);
        });
    }

    fn channel_refresh(&mut self) {
        let Some(editor) = self.channel_editor() else {
            return;
        };
        let target = editor.target.clone();
        if target.lab() {
            return;
        }
        let session = &self.ws.links[target.scope.key.0].session;
        let commands = self.ws.channel.queries(session);
        let mut errors = Vec::new();
        for (kind, command) in commands {
            match command.and_then(|line| self.ws.send(line)) {
                Ok(()) if kind == "bans" => self.ws.channel.ban_query_sent(),
                Ok(()) => {}
                Err(error) => errors.push(format!("{kind}: {error}")),
            }
        }
        if let Some(editor) = &mut self.ws.channel.editor {
            editor.notice = if errors.is_empty() {
                String::new()
            } else {
                errors.join(" · ")
            };
        }
    }

    pub(super) fn channel_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.channel_editor() else {
            return;
        };
        if editor.review.is_some() {
            return;
        }
        let value = self.prompt.read(cx).value().to_string();
        let change = match editor.tab {
            Tab::Bans => Ok(Change::Ban {
                add: true,
                mask: value.trim_matches(' ').into(),
            }),
            Tab::Topic => Ok(Change::Topic(value)),
            Tab::Modes => Change::mode(&value),
            Tab::Members => Change::member(&value),
        };
        match change {
            Ok(change) => self.channel_control(Control::Review(change), window, cx),
            Err(error) => {
                self.ws.channel.editor.as_mut().unwrap().notice = error;
                cx.notify();
            }
        }
    }

    fn channel_control(&mut self, action: Control, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Channel) {
            return;
        }
        let Some(editor) = self.channel_editor() else {
            cx.notify();
            return;
        };
        let target = editor.target.clone();
        let view = self.ws.channel.editor.as_mut().unwrap();
        match action {
            Control::Tab(tab) => {
                view.tab = tab;
                view.review = None;
                let value = if tab == Tab::Topic {
                    view.topic.clone()
                } else {
                    String::new()
                };
                self.channel_prompt(&value, window, cx);
            }
            Control::Refresh => self.channel_refresh(),
            Control::Review(change) => {
                if view.review.is_some() {
                    return;
                }
                let session = &self.ws.links[target.scope.key.0].session;
                match change.line(&target, session) {
                    Ok(line) => {
                        view.review = Some(Review { change, line });
                        view.notice.clear();
                        window.focus(&self.panel_focus, cx);
                    }
                    Err(error) => view.notice = error,
                }
            }
            Control::Confirm => {
                let Some(review) = view.review.take() else {
                    return;
                };
                let session = &self.ws.links[target.scope.key.0].session;
                match review.change.line(&target, session) {
                    Ok(line) if line == review.line => {
                        if target.lab() {
                            if matches!(&review.change, Change::Member { .. })
                                && let Some(mut wire) = crate::network::parse(&line)
                            {
                                wire.prefix = target.nick.clone();
                                let (network, buffer) = target.scope.key;
                                self.ws.links[network].session.receive_highlights(
                                    crate::model::NetEvent::Message(wire),
                                    Some(buffer),
                                    &[],
                                );
                            }
                            view.apply_lab(review.change);
                        } else {
                            let result = self.ws.send(line);
                            let view = self.ws.channel.editor.as_mut().unwrap();
                            if let Err(error) = result {
                                view.notice = error;
                                view.review = Some(review);
                                cx.notify();
                                return;
                            }
                            view.notice =
                                "Command queued. This panel updates from server replies.".into();
                        }
                        let view = self.ws.channel.editor.as_ref().unwrap();
                        if view.tab == Tab::Topic {
                            self.prompt.update(cx, |input, cx| input.focus(window, cx));
                        } else {
                            self.channel_prompt("", window, cx);
                        }
                    }
                    Ok(_) => view.notice = "The reviewed command changed. Review it again.".into(),
                    Err(error) => view.notice = error,
                }
            }
            Control::Cancel => {
                view.review = None;
                self.prompt.update(cx, |input, cx| input.focus(window, cx));
            }
            Control::Page(page) => view.page = page,
        }
        cx.notify();
    }

    fn channel_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        action: Control,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let hover = if primary { t.secondary } else { t.surface };
        row()
            .id(id)
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, w, cx| this.channel_control(action.clone(), w, cx)),
            )
            .min_h(px(23.))
            .px_2()
            .py_1()
            .rounded(px(2.))
            .border_1()
            .border_color(rgb(if primary { t.accent } else { t.border }))
            .bg(rgb(if primary { t.accent } else { t.raised }))
            .hover(move |style| style.bg(rgb(hover)))
            .text_size(px(11.))
            .text_color(rgb(if primary { t.bg } else { t.text }))
            .child(label.into())
    }

    fn channel_input(&self, title: &'static str, hint: &'static str, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let focused = self.focused_field == Some(self.prompt.entity_id());
        col()
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .gap_2()
                    .child(tag(title, t.text))
                    .child(tag(hint, t.muted)),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .px_2()
                            .rounded(px(2.))
                            .border_1()
                            .border_color(rgb(if focused { t.accent } else { t.border }))
                            .bg(rgb(t.bg))
                            .child(Input::new(&self.prompt).appearance(false).small()),
                    )
                    .child(
                        row()
                            .id("channel-review-input")
                            .cursor_pointer()
                            .h(px(28.))
                            .px_2()
                            .rounded(px(2.))
                            .bg(rgb(t.accent))
                            .text_color(rgb(t.bg))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Review")
                            .on_click(cx.listener(|this, _, w, cx| this.channel_submit(w, cx))),
                    ),
            )
    }

    pub(super) fn channel_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let Some(editor) = self.channel_editor() else {
            return col().gap_2().child(tag("No active channel", t.text)).child(
                div().text_size(px(12.)).text_color(rgb(t.muted)).child(
                    "Select a joined channel or open the Lab with /demo, then run /channel again.",
                ),
            );
        };
        let lab = editor.target.lab();
        let scope = &editor.target.scope;
        let header = row()
            .gap_2()
            .px_3()
            .py_2()
            .border_1()
            .rounded(px(2.))
            .border_color(rgb(t.border))
            .bg(rgb(t.raised))
            .child(dot(if lab { t.secondary } else { t.accent }))
            .child(
                col()
                    .flex_1()
                    .child(self.display(scope.channel.clone(), t.text, 15.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(rgb(t.muted))
                            .child(format!("{} · {}", scope.network, editor.target.nick)),
                    ),
            )
            .child(tag(
                if lab {
                    "LAB // LOCAL ONLY"
                } else {
                    "LIVE CHANNEL"
                },
                if lab { t.secondary } else { t.accent },
            ));
        let tabs = row()
            .gap_1()
            .children(
                [
                    ("channel-tab-bans", "Bans", Tab::Bans),
                    ("channel-tab-topic", "Topic", Tab::Topic),
                    ("channel-tab-modes", "Modes", Tab::Modes),
                    ("channel-tab-members", "Members", Tab::Members),
                ]
                .into_iter()
                .map(|(id, title, tab)| {
                    self.channel_button(id, title, editor.tab == tab, Control::Tab(tab), cx)
                }),
            )
            .child(div().flex_1())
            .when(!lab && editor.review.is_none(), |r| {
                r.child(self.channel_button(
                    "channel-refresh",
                    "Refresh",
                    false,
                    Control::Refresh,
                    cx,
                ))
            });
        let notice = (!editor.notice.is_empty()).then(|| {
            div()
                .text_size(px(11.))
                .text_color(rgb(t.secondary))
                .child(editor.notice.clone())
        });
        let body = if let Some(review) = &editor.review {
            let caption = match &review.change {
                Change::Ban { add: true, .. } => "Add this ban mask?",
                Change::Ban { add: false, .. } => "Remove this ban mask?",
                Change::Topic(topic) if topic.is_empty() => "Clear the channel topic?",
                Change::Topic(_) => "Replace the channel topic?",
                Change::Mode { .. } => "Change this channel mode?",
                Change::Member {
                    action: MemberAction::Kick(_),
                    ..
                } => "Kick this member?",
                Change::Member { .. } => "Change this member’s privileges?",
            };
            col()
                .gap_2()
                .p_3()
                .border_1()
                .rounded(px(2.))
                .border_color(rgb(t.accent))
                .bg(rgb(t.raised))
                .child(tag("REVIEW CHANGE", t.accent))
                .child(tag(caption, t.text))
                .child(
                    div()
                        .id("channel-review-command")
                        .overflow_x_scroll()
                        .px_2()
                        .py_1()
                        .bg(rgb(t.bg))
                        .text_size(px(12.))
                        .text_color(rgb(t.text))
                        .child(div().whitespace_nowrap().child(review.line.clone())),
                )
                .child(tag(
                    if lab {
                        "Applies only to this Lab preview."
                    } else {
                        "Confirm to send this command to the server."
                    },
                    t.muted,
                ))
                .child(
                    row()
                        .gap_2()
                        .child(self.channel_button(
                            "channel-confirm",
                            if lab { "Apply in Lab" } else { "Send command" },
                            true,
                            Control::Confirm,
                            cx,
                        ))
                        .child(self.channel_button(
                            "channel-cancel",
                            "Back",
                            false,
                            Control::Cancel,
                            cx,
                        )),
                )
        } else {
            match editor.tab {
                Tab::Bans => self.channel_bans(editor, cx),
                Tab::Topic => self.channel_topic(editor, cx),
                Tab::Modes => self.channel_modes(editor, cx),
                Tab::Members => self.channel_members(editor, cx),
            }
        };
        col()
            .gap_2()
            .child(header)
            .child(tabs)
            .children(notice)
            .child(body)
    }

    fn channel_bans(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let panel = col().gap_2();
        let list = if let Some(list) = &editor.bans {
            let pages = list.rows.len().div_ceil(PAGE_SIZE).max(1);
            let page = editor.page.min(pages - 1);
            let count = if list.truncated {
                format!("{} shown · list capped", list.rows.len())
            } else if list.rows.len() == 1 {
                "1 mask".into()
            } else {
                format!("{} masks", list.rows.len())
            };
            let rows = list
                .rows
                .iter()
                .enumerate()
                .skip(page * PAGE_SIZE)
                .take(PAGE_SIZE)
                .map(|(index, ban)| {
                    let detail = channel_metadata(&ban.setter, ban.timestamp);
                    row()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(rgb(t.border))
                        .child(
                            col()
                                .flex_1()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(rgb(t.text))
                                        .child(ban.mask.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.))
                                        .text_color(rgb(t.muted))
                                        .child(detail),
                                ),
                        )
                        .child(self.channel_button(
                            ("channel-remove", index),
                            "Remove",
                            false,
                            Control::Review(Change::Ban {
                                add: false,
                                mask: ban.mask.clone(),
                            }),
                            cx,
                        ))
                });
            col()
                .rounded(px(2.))
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.bg))
                .child(
                    row()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .justify_between()
                        .child(tag("BAN MASK", t.muted))
                        .child(tag(count, t.secondary)),
                )
                .children(rows)
                .when(list.rows.is_empty(), |d| {
                    d.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(12.))
                            .text_color(rgb(t.muted))
                            .child("No active bans."),
                    )
                })
                .when(pages > 1, |d| {
                    d.child(
                        row()
                            .px_2()
                            .py_1()
                            .gap_2()
                            .child(tag(format!("Page {} / {pages}", page + 1), t.muted))
                            .when(page > 0, |r| {
                                r.child(self.channel_button(
                                    "channel-prev-bans",
                                    "Previous",
                                    false,
                                    Control::Page(page - 1),
                                    cx,
                                ))
                            })
                            .when(page + 1 < pages, |r| {
                                r.child(self.channel_button(
                                    "channel-next-bans",
                                    "Next",
                                    false,
                                    Control::Page(page + 1),
                                    cx,
                                ))
                            }),
                    )
                })
        } else {
            div()
                .px_2()
                .py_1()
                .text_size(px(12.))
                .text_color(rgb(t.muted))
                .child(if self.ws.channel.ban_status().is_some() {
                    ""
                } else {
                    "No ban list received."
                })
        };
        panel
            .children(
                self.ws
                    .channel
                    .ban_status()
                    .map(|status| tag(status, t.muted)),
            )
            .child(list)
            .child(self.channel_input("Add a ban mask", "e.g. *!*@host.example", cx))
    }

    fn channel_topic(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let topic = if editor.topic.is_empty() {
            "No topic set.".into()
        } else {
            editor.topic.clone()
        };
        col()
            .gap_2()
            .child(
                col()
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.bg))
                    .child(tag("CURRENT TOPIC", t.muted))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(t.text))
                            .child(topic),
                    )
                    .when(
                        !editor.topic_setter.is_empty() || editor.topic_timestamp.is_some(),
                        |d| {
                            d.child(tag(
                                channel_metadata(&editor.topic_setter, editor.topic_timestamp),
                                t.secondary,
                            ))
                        },
                    ),
            )
            .child(self.channel_input("New topic", "Empty clears the topic", cx))
    }

    fn channel_modes(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let session = &self.ws.links[editor.target.scope.key.0].session;
        let summary = editor.modes.as_ref().map_or_else(
            || "Waiting for a mode snapshot.".into(),
            |m| {
                let flags: String = m.active.iter().copied().collect();
                let text = if flags.is_empty() {
                    "No active modes".into()
                } else {
                    format!("+{flags}")
                };
                m.limit
                    .map_or_else(|| text.clone(), |limit| format!("{text} · limit {limit}"))
            },
        );
        let controls = [
            ('i', "Invite only"),
            ('m', "Moderated"),
            ('n', "No outside messages"),
            ('t', "Topic lock"),
            ('s', "Secret"),
        ]
        .into_iter()
        .filter(|(mode, _)| supports_flag(session, *mode))
        .filter_map(|(mode, label)| {
            let active = editor.modes.as_ref()?.active.contains(&mode);
            Some(
                row()
                    .flex_1()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .bg(rgb(t.bg))
                    .border_1()
                    .border_color(rgb(t.border))
                    .child(tag(
                        format!("+{mode}"),
                        if active { t.accent } else { t.muted },
                    ))
                    .child(div().flex_1().text_size(px(11.)).child(label))
                    .child(self.channel_button(
                        ("channel-flag", mode as usize),
                        if active { "On" } else { "Off" },
                        active,
                        Control::Review(Change::Mode {
                            add: !active,
                            mode,
                            value: None,
                        }),
                        cx,
                    )),
            )
        });
        col()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(tag("ACTIVE MODES", t.muted))
                    .child(tag(summary, t.secondary)),
            )
            .child(col().gap_1().children(controls))
            .child(self.channel_input("Set one mode", "e.g. +m or +l 40", cx))
    }

    fn channel_members(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let (network, buffer) = editor.target.scope.key;
        let users = &self.ws.links[network].session.buffers[buffer].users;
        col()
            .gap_2()
            .child(tag(format!("{} members", users.len()), t.muted))
            .child(self.channel_input("Kick, op, deop, voice or devoice", "e.g. voice fern", cx))
    }
}

fn channel_metadata(setter: &str, timestamp: Option<i64>) -> String {
    let date = timestamp
        .and_then(|time| chrono::DateTime::from_timestamp(time, 0))
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        });
    match (setter.is_empty(), date) {
        (false, Some(date)) => format!("{setter} · {date}"),
        (true, Some(date)) => date,
        (false, None) => setter.to_owned(),
        (true, None) => "Setter unavailable".into(),
    }
}
