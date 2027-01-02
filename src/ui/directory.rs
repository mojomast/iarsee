use super::*;
use crate::channel::{DirectoryData, ReplyStatus, join_line, visible, whois_line};

const PAGE_SIZE: usize = 3;

#[derive(Clone)]
pub(super) enum Action {
    List,
    Whois,
    Submit,
    Refresh,
    Join(String),
    Page(usize),
}

pub(super) struct Directory {
    input: Entity<InputState>,
    scope: Option<(usize, u64)>,
    whois: bool,
    page: usize,
    notice: String,
}

impl Directory {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Iarsee>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if this.overlay == Some(Overlay::Directory) {
                match event {
                    InputEvent::PressEnter { .. } => {
                        this.directory_action(Action::Submit, window, cx);
                    }
                    InputEvent::Change => {
                        this.directory.page = 0;
                        cx.notify();
                    }
                    _ => {}
                }
            }
        })
        .detach();
        Self {
            input,
            scope: None,
            whois: false,
            page: 0,
            notice: String::new(),
        }
    }
}

impl Iarsee {
    fn directory_scope(&self) -> Option<(usize, u64)> {
        let network = self.ws.active.0;
        let link = self.ws.links.get(network)?;
        Some((network, link.connection_id()))
    }

    pub(super) fn open_directory(
        &mut self,
        nick: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.directory_scope();
        if self.directory.scope != scope || self.directory.whois != nick.is_some() {
            self.ws.channel.directory.clear();
        }
        self.directory.scope = scope;
        self.directory.whois = nick.is_some();
        self.directory.notice.clear();
        self.directory.page = 0;
        let value = nick.unwrap_or_default().to_owned();
        self.directory.input.update(cx, |input, cx| {
            *input = InputState::new(window, cx);
            input.set_value(value, window, cx);
            input.focus(window, cx);
        });
        if nick == Some("") {
            self.ws.channel.directory.clear();
        } else {
            self.directory_request(nick, window, cx);
        }
        cx.notify();
    }

    fn directory_request(
        &mut self,
        nick: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.directory.notice.clear();
        if let Err(error) = self.send_directory_request(nick) {
            self.directory.notice = error;
        } else if let Some(deadline) = self
            .ws
            .channel
            .directory
            .view
            .as_ref()
            .and_then(|view| view.status.deadline())
        {
            cx.spawn_in(window, async move |weak, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(std::time::Instant::now()))
                    .await;
                Self::update_host(&weak, cx, |this, _, cx| {
                    if this.overlay == Some(Overlay::Directory) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn send_directory_request(&mut self, nick: Option<&str>) -> Result<(), String> {
        let scope = self.directory_scope().ok_or("No network selected.")?;
        if self.directory.scope != Some(scope) {
            return Err("The selected network changed. Open the directory again.".into());
        }
        let network = scope.0;
        let session = &self.ws.links[network].session;
        let line = match nick {
            Some(nick) => whois_line(session, nick)?,
            None => "LIST".into(),
        };
        if network == 0 {
            self.ws.channel.directory.open(network, nick);
            self.ws.channel.directory.lab(session);
        } else {
            if !session.online {
                return Err("Connect to IRC or select the offline Lab.".into());
            }
            self.ws
                .channel
                .directory
                .can_request(network, session, nick)?;
            let recipient = session.nick.clone();
            self.ws.send(line)?;
            self.ws.channel.directory.open(network, nick);
            self.ws.channel.directory.sent(&recipient);
        }
        self.directory.page = 0;
        Ok(())
    }

    pub(super) fn directory_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Directory) {
            return;
        }
        match action {
            Action::List => self.open_directory(None, window, cx),
            Action::Whois => self.open_directory(Some(""), window, cx),
            Action::Submit if self.directory.whois => {
                let nick = self.directory.input.read(cx).value().trim().to_owned();
                self.directory_request(Some(&nick), window, cx);
            }
            Action::Submit => {}
            Action::Refresh if !self.directory.whois => self.directory_request(None, window, cx),
            Action::Refresh => {}
            Action::Page(page) => self.directory.page = page,
            Action::Join(name) => match self.join_directory_channel(&name) {
                Ok(()) => self.close(window, cx),
                Err(error) => self.directory.notice = error,
            },
        }
        cx.notify();
    }

    fn join_directory_channel(&mut self, name: &str) -> Result<(), String> {
        let scope = self.directory_scope().ok_or("No network selected.")?;
        if self.directory.scope != Some(scope) {
            return Err("The selected network changed. Open the directory again.".into());
        }
        let session = &self.ws.links[scope.0].session;
        let Some(DirectoryData::List(list)) = self
            .ws
            .channel
            .directory
            .view(scope.0)
            .map(|view| &view.data)
        else {
            return Err("That channel is no longer in the directory.".into());
        };
        if !list.contains(session, name) {
            return Err("That channel is no longer in the directory.".into());
        }
        let line = join_line(session, name)?;
        self.ws.send(line)
    }

    fn directory_button(
        &self,
        id: impl Into<ElementId>,
        text: &'static str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let border = t.border;
        row()
            .id(id)
            .cursor_pointer()
            .px_2()
            .py_1()
            .rounded(px(2.))
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.raised))
            .hover(move |style| style.bg(rgb(border)))
            .text_color(rgb(t.text))
            .text_size(px(11.))
            .child(text)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Choice::Directory(action.clone()), window, cx);
            }))
    }

    pub(super) fn directory_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let mut panel = col().gap_2().child(
            row()
                .gap_1()
                .child(self.directory_button("directory-list", "Channels", Action::List, cx))
                .child(self.directory_button("directory-whois", "WHOIS", Action::Whois, cx)),
        );
        let Some((network, _)) = self
            .directory_scope()
            .filter(|scope| self.directory.scope == Some(*scope))
        else {
            return panel.child(tag(
                "Network changed. Select Channels or WHOIS to reopen.",
                t.muted,
            ));
        };
        panel = panel
            .child(tag(
                if network == 0 {
                    "LAB // LOCAL ONLY".to_owned()
                } else {
                    visible(&self.ws.links[network].endpoint)
                },
                t.accent,
            ))
            .child(tag(
                if self.directory.whois {
                    "Nickname"
                } else {
                    "Filter by channel name or topic"
                },
                t.muted,
            ))
            .child(
                row()
                    .gap_2()
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .px_2()
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(t.bg))
                            .child(Input::new(&self.directory.input).appearance(false).small()),
                    )
                    .child(if self.directory.whois {
                        self.directory_button("directory-lookup", "Look up", Action::Submit, cx)
                    } else {
                        self.directory_button("directory-refresh", "Refresh", Action::Refresh, cx)
                    }),
            )
            .when(!self.directory.notice.is_empty(), |d| {
                d.child(tag(self.directory.notice.clone(), t.secondary))
            });

        let Some(view) = self.ws.channel.directory.view(network) else {
            return panel;
        };
        if !view.status.notice().is_empty() {
            panel = panel.child(tag(view.status.notice().to_owned(), t.secondary));
        }
        match &view.data {
            DirectoryData::List(list) if !self.directory.whois => {
                let query: String = self
                    .directory
                    .input
                    .read(cx)
                    .value()
                    .trim()
                    .chars()
                    .take(128)
                    .collect();
                let rows = list.search(&self.ws.links[network].session, &query);
                let pages = rows.len().div_ceil(PAGE_SIZE).max(1);
                let page = self.directory.page.min(pages - 1);
                panel
                    .child(tag(
                        format!(
                            "{} matching · page {} / {pages}{}",
                            rows.len(),
                            page + 1,
                            if list.truncated {
                                " · results capped"
                            } else {
                                ""
                            },
                        ),
                        t.muted,
                    ))
                    .children(
                        rows.into_iter()
                            .enumerate()
                            .skip(page * PAGE_SIZE)
                            .take(PAGE_SIZE)
                            .map(|(index, channel)| {
                                row()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .border_t_1()
                                    .border_color(rgb(t.border))
                                    .child(
                                        col()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.display(
                                                format!(
                                                    "{} · {} users",
                                                    channel.name, channel.users
                                                ),
                                                t.text,
                                                12.,
                                            ))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(11.))
                                                    .text_color(rgb(t.muted))
                                                    .child(channel.topic.clone()),
                                            ),
                                    )
                                    .child(self.directory_button(
                                        ("directory-join", index),
                                        "Join",
                                        Action::Join(channel.name.clone()),
                                        cx,
                                    ))
                            }),
                    )
                    .when(pages > 1, |d| {
                        d.child(
                            row()
                                .gap_2()
                                .when(page > 0, |r| {
                                    r.child(self.directory_button(
                                        "directory-prev",
                                        "Previous",
                                        Action::Page(page - 1),
                                        cx,
                                    ))
                                })
                                .when(page + 1 < pages, |r| {
                                    r.child(self.directory_button(
                                        "directory-next",
                                        "Next",
                                        Action::Page(page + 1),
                                        cx,
                                    ))
                                }),
                        )
                    })
            }
            DirectoryData::Whois(card) if self.directory.whois => panel
                .child(self.display(visible(&card.nick), t.text, 16.))
                .children(card.fields.iter().map(|(label, value)| {
                    row()
                        .gap_2()
                        .border_t_1()
                        .border_color(rgb(t.border))
                        .py_1()
                        .child(tag(*label, t.muted).w(px(92.)).flex_shrink_0())
                        .child(div().min_w_0().text_size(px(12.)).child(value.clone()))
                }))
                .when(
                    matches!(view.status, ReplyStatus::Complete) && card.fields.is_empty(),
                    |d| d.child(tag("The server returned no details.", t.muted)),
                ),
            _ => panel,
        }
    }
}
