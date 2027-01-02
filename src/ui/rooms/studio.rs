//! Inline review and controls for one authenticated room's Studio instance.
use super::*;
use iarsee_native::studio::{Phase, Snapshot as StudioSnapshot};
use iarsee_studio::{Control, Project, View, live::Edit};
use sha2::{Digest, Sha256};

mod history;
pub(super) use history::HistoryState;

fn project_digest(project: &Project) -> Option<[u8; 32]> {
    Some(Sha256::digest(iarsee_studio::export(project).ok()?).into())
}

fn instance_label(instance: [u8; 16]) -> String {
    format!("{:032X}", u128::from_be_bytes(instance))
}

fn valid_snapshot(snapshot: &StudioSnapshot) -> bool {
    snapshot.instance != [0; 16]
        && project_digest(&snapshot.project) == Some(snapshot.digest)
        && snapshot.progress.iter().all(|count| *count <= 50)
}

pub(in crate::ui) enum StudioAction {
    Share(Project),
    Approve,
    Sync,
    Stop,
    Edit(Edit),
    Inspect,
    Remix,
}

fn live_view(snapshot: &StudioSnapshot) -> Option<&View> {
    let project = &snapshot.project;
    snapshot.view.as_ref().filter(|view| {
        matches!(snapshot.phase, Phase::Active)
            && view.title == project.title
            && view.accent == project.accent
            && view.controls.len() == project.controls.len()
            && view
                .controls
                .iter()
                .zip(&project.controls)
                .all(|(v, c)| v.id == c.id() && v.label == c.label())
    })
}

impl Iarsee {
    pub(in crate::ui) fn studio_room_link(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let binding = self.rooms.service.session_binding()?;
        let token = self.app_studio.click_token.clone();
        Some(
            row()
                .id("studio-room")
                .cursor_pointer()
                .px_2()
                .py_1()
                .bg(rgb(self.ws.theme.raised))
                .child("Review in live room…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.rooms.service.session_binding() == Some(binding)
                        && this.ws.results.is_none()
                        && this.take_studio_click(&token)
                    {
                        this.open(Overlay::Rooms, window, cx);
                        this.rooms.studio_open = true;
                        this.rooms.workspace_open = false;
                        cx.notify();
                    }
                })),
        )
    }

    pub(super) fn room_studio_action(
        &mut self,
        expected: Option<[u8; 16]>,
        action: StudioAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use iarsee_native::studio::Request;
        if !self.rooms.studio_open
            || !self.rooms.room_controls_visible()
            || expected != self.rooms.studio.as_ref().map(|s| s.instance)
            || !matches!(self.rooms.stage, Stage::Chat(_))
            || !self.rooms.studio_pair_current()
        {
            return;
        }
        if !matches!(action, StudioAction::Stop)
            && self
                .rooms
                .studio
                .as_ref()
                .is_some_and(|s| !valid_snapshot(s))
        {
            self.rooms.status = Some(
                "Studio package or instance changed. Stop sharing and review a fresh offer.".into(),
            );
            cx.notify();
            return;
        }
        let request = match action {
            StudioAction::Inspect | StudioAction::Remix => {
                let Some(state) = &self.rooms.studio else {
                    return;
                };
                match self
                    .app_studio
                    .review_room(state.project.clone(), matches!(action, StudioAction::Remix))
                {
                    Ok(()) => self.open(Overlay::AppStudio, window, cx),
                    Err(error) => self.rooms.status = Some(error),
                }
                cx.notify();
                return;
            }
            StudioAction::Share(project) => Request::Share(project),
            StudioAction::Approve => Request::Approve,
            StudioAction::Sync => Request::Sync,
            StudioAction::Edit(edit) => Request::Edit(edit),
            StudioAction::Stop => Request::Stop,
        };
        let stop = matches!(request, Request::Stop);
        let decision = matches!(
            request,
            Request::Share(_) | Request::Approve | Request::Sync
        );
        if self.rooms.studio_pending && !stop {
            return;
        }
        self.rooms.status = self.rooms.service.studio(expected, request).err();
        if decision || stop || self.rooms.status.is_some() {
            self.rooms.keyboard = Some(keys::Target::Button(Action::LiveStudio));
            window.focus(&self.panel_focus, cx);
            self.dialog_scroll.set_offset(point(px(0.), px(0.)));
        }
        if self.rooms.status.is_none() && (decision || stop) {
            self.rooms.studio_pending = true;
        }
        if stop && self.rooms.status.is_none() {
            self.rooms.studio = None;
            self.rooms.custom.history = Default::default();
        }
        cx.notify();
    }

    pub(in crate::ui) fn room_studio_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let panel = col().flex_none().gap_2();
        if !matches!(self.rooms.stage, Stage::Chat(_)) || !self.rooms.studio_pair_current() {
            return panel;
        }
        let Some(binding) = self.rooms.service.session_binding() else {
            return panel;
        };
        let panel = panel.child(self.panel_note(format!(
            "Peer fingerprint · {}",
            iarsee_native::display_pin(binding.peer_pin)
        )));
        if self.rooms.studio_pending {
            return panel
                .child(self.panel_note("Waiting for this device to finish the Studio request…"))
                .when(self.rooms.studio.is_some(), |p| {
                    p.child(self.studio_button(
                        ("Stop sharing", 0),
                        false,
                        || StudioAction::Stop,
                        cx,
                    ))
                });
        }
        let Some(snapshot) = &self.rooms.studio else {
            let panel = panel.child(tag("LIVE STUDIO · OFF", t.accent));
            let Some(project) = self.app_studio.current_project() else {
                return panel.child(
                    self.panel_note("Open a project on the App Studio canvas to offer it here."),
                );
            };
            let share = project.clone();
            let Some(digest) = project_digest(project) else {
                return panel
                    .child(self.panel_note("Review a valid Studio definition before sharing."));
            };
            return panel
                .child(self.panel_note(format!("Definition SHA-256 · {}", iarsee_native::display_pin(digest))))
                .child(self.panel_note(
                    "Sharing sends the current definition and all attribution to the other device. They can keep a copy. Preview votes and counts stay local.",
                ))
                .child(self.studio_definition(project, None, cx))
                .child(self.panel_note(
                    "If they approve, both devices can view and edit only this instance’s shared control state.",
                ))
                .child(row().child(self.studio_button(
                    ("I’m authorized to share · Send offer", 0),
                    true,
                    move || StudioAction::Share(share.clone()),
                    cx,
                )));
        };

        if !valid_snapshot(snapshot) {
            return panel
                .child(self.panel_note("Studio package or instance could not be verified."))
                .child(self.studio_button(("Stop sharing", 0), false, || StudioAction::Stop, cx));
        }
        let (title, stop, access) = match snapshot.phase {
            Phase::Recovery => (
                "STUDIO · REVIEW RECOVERY",
                "Discard recovery",
                "Review this interrupted project. Renewing allows both devices to view and edit this new instance. Each device must then explicitly sync its earlier edits.",
            ),
            Phase::Waiting => (
                "STUDIO · WAITING FOR APPROVAL",
                "Cancel recovery",
                "No edits sent yet. If your peer has no recovery copy, cancel and share a fresh project.",
            ),
            Phase::Sync => (
                "STUDIO · READY TO SYNC",
                "Cancel recovery",
                "Both approved. Sync sends your full earlier edit history, including changed votes and unconfirmed edits, to this peer. Both devices must sync to continue.",
            ),
            Phase::Receiving => (
                "STUDIO · WAITING FOR SYNC",
                "Cancel recovery",
                "Your history was sent. Waiting for the other device to sync.",
            ),
            Phase::Offered => (
                "LIVE STUDIO · OFFER SENT",
                "Withdraw offer",
                "Waiting for the other device to approve. Shared controls are off.",
            ),
            Phase::Review => (
                "LIVE STUDIO · REVIEW OFFER",
                "Decline",
                "Requested access: both devices can view and edit only this instance’s shared control state. Controls stay off until you approve.",
            ),
            Phase::Active => (
                "LIVE STUDIO · ACTIVE",
                "Stop sharing",
                "Both devices can view and edit only this instance’s shared control state.",
            ),
        };
        let view = live_view(snapshot);
        let panel = panel
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap_1()
                    .child(tag(title, t.accent))
                    .child(self.studio_button((stop, 0), false, || StudioAction::Stop, cx)),
            )
            .child(self.panel_note(access))
            .child(self.panel_note("To share your own version back, review a remix, then stop this instance and send a new offer. Stopping revokes live access. Saved copies remain; sent edits cannot be recalled."))
            .child(self.panel_note(format!("Instance · {}", instance_label(snapshot.instance))))
            .child(self.panel_note(format!(
                "Definition SHA-256 · {}",
                iarsee_native::display_pin(snapshot.digest)
            )))
            .when(matches!(snapshot.phase, Phase::Active), |panel| {
                let [a, b] = snapshot.progress;
                panel
                    .child(self.panel_note(format!("Edits per device · {a}/50 and {b}/50")))
                    .when(view.is_none(), |panel| {
                        panel.child(
                            self.panel_note("Live values unavailable. Editing is disabled.")
                                .text_color(rgb(t.warning)),
                        )
                    })
            })
            .child(self.studio_definition(&snapshot.project, view, cx));
        if matches!(
            snapshot.phase,
            Phase::Offered | Phase::Waiting | Phase::Receiving
        ) {
            return panel;
        }
        panel.child(
            row()
                .flex_wrap()
                .gap_1()
                .when(snapshot.phase == Phase::Recovery, |r| {
                    r.child(self.studio_button(
                        ("Renew sharing", 0),
                        true,
                        || StudioAction::Approve,
                        cx,
                    ))
                })
                .when(snapshot.phase == Phase::Sync, |r| {
                    r.child(self.studio_button(
                        ("Sync my earlier edits", 0),
                        true,
                        || StudioAction::Sync,
                        cx,
                    ))
                })
                .when(matches!(snapshot.phase, Phase::Review), |actions| {
                    actions.child(self.studio_button(
                        ("Approve sharing", 0),
                        true,
                        || StudioAction::Approve,
                        cx,
                    ))
                })
                .child(self.studio_button(
                    ("Review local copy", 0),
                    false,
                    || StudioAction::Inspect,
                    cx,
                ))
                .when(
                    iarsee_studio::Editor::check_remix(&snapshot.project).is_ok(),
                    |actions| {
                        actions.child(self.studio_button(
                            ("Review remix", 0),
                            false,
                            || StudioAction::Remix,
                            cx,
                        ))
                    },
                ),
        )
    }

    fn studio_definition(
        &self,
        project: &Project,
        view: Option<&View>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let accent =
            u32::from_str_radix(project.accent.trim_start_matches('#'), 16).unwrap_or(t.accent);
        let scroll = match self.rooms.studio.as_ref().map(|s| &s.phase) {
            None => "room-studio-preview",
            Some(Phase::Offered) => "room-studio-offer",
            Some(Phase::Review) => "room-studio-review",
            Some(Phase::Active) => "room-studio-live",
            Some(_) => "room-studio-recovery",
        };
        let definition = col()
            .id(scroll)
            .flex_none()
            .max_h(px(240.))
            .overflow_y_scroll()
            .overflow_x_scroll()
            .gap_2()
            .p_2()
            .bg(rgb(t.bg))
            .border_l_2()
            .border_color(rgb(accent))
            .child(
                col()
                    .flex_none()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{:?}", project.title)),
                    )
                    .child(self.panel_note(format!(
                        "{} · rev {} · Studio v{} · {}",
                        project.id, project.revision, project.version, project.accent
                    )))
                    .when_some(project.parent.as_ref(), |header, parent| {
                        header.child(self.panel_note(format!(
                            "Based on {} · rev {} · Studio v{}",
                            parent.id, parent.revision, parent.schema_version
                        )))
                    }),
            );
        definition
            .when_some(
                iarsee_studio::Editor::check_remix(project).err(),
                |card, reason| card.child(self.panel_note(format!("Remix unavailable: {reason}."))),
            )
            .children(project.controls.iter().enumerate().map(|(control, item)| {
                let value = view.map(|v| v.controls[control].value.as_str());
                let kind = match item {
                    Control::Text { .. } => "Text",
                    Control::Counter { .. } => "Counter",
                    Control::Poll { .. } => "Poll",
                };
                let card = col()
                    .id(("room-studio-control", control))
                    .flex_none()
                    .gap_1()
                    .pt_1()
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .child(tag(format!("{kind} · {}", item.id()), t.secondary))
                    .child(div().child(format!("{:?}", item.label())));
                match item {
                    Control::Text { .. } => card,
                    Control::Counter { step, .. } => match value {
                        None => card.child(self.panel_note(format!("Step +{step}"))),
                        Some(count) => card.child(
                            row()
                                .gap_2()
                                .child(tag(format!("{count} · step +{step}"), t.text))
                                .child(self.studio_button(
                                    ("Increment", control),
                                    false,
                                    move || StudioAction::Edit(Edit::Increment { control }),
                                    cx,
                                )),
                        ),
                    },
                    Control::Poll { options, .. } => card
                        .children(options.iter().enumerate().map(|(option, name)| {
                            row()
                                .gap_2()
                                .child(dot(t.muted))
                                .child(div().flex_1().min_w_0().child(format!("{name:?}")))
                                .when(value.is_some(), |line| {
                                    line.child(self.studio_button(
                                        ("Vote", control * 8 + option),
                                        false,
                                        move || StudioAction::Edit(Edit::Vote { control, option }),
                                        cx,
                                    ))
                                })
                        }))
                        .when_some(value, |card, totals| {
                            card.child(
                                self.panel_note(format!("Votes · {totals:?}"))
                                    .text_color(rgb(t.secondary)),
                            )
                        }),
                }
            }))
            .child(tag("ATTRIBUTION · UNVERIFIED CLAIMS", t.warning).flex_none())
            .children(project.lineage.iter().map(|claim| {
                col()
                    .flex_none()
                    .text_size(px(12.))
                    .child(tag(
                        format!("{} · rev {}", claim.project, claim.revision),
                        t.secondary,
                    ))
                    .child(format!("Author: {:?}", claim.author))
                    .child(format!("Source: {:?}", claim.source))
                    .child(format!("License: {:?}", claim.license))
            }))
    }

    fn studio_button(
        &self,
        id: (&'static str, usize),
        primary: bool,
        action: impl Fn() -> StudioAction + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.ws.theme;
        let hover = if primary { t.secondary } else { t.border };
        let binding = self.rooms.service.session_binding();
        // An approval must not survive a phase change, even on the same instance.
        let key = |s: &StudioSnapshot| (s.instance, s.digest, s.phase);
        let rendered = self.rooms.studio.as_ref().map(key);
        let canvas = self.app_studio.click_token.clone();
        let button = row()
            .id(id)
            .flex_none()
            .cursor_pointer()
            .min_h(px(28.))
            .px_2()
            .rounded(px(t.radius.min(2.)))
            .bg(rgb(if primary { t.accent } else { t.raised }))
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if primary { t.bg } else { t.text }))
            .child(id.0);
        self.inline_button(
            button,
            id,
            rendered.map(|key| key.0),
            cx,
            move |this, window, cx| {
                if !this.room_visible()
                    || !matches!(this.rooms.stage, Stage::Chat(_))
                    || binding.is_none()
                    || this.rooms.service.session_binding() != binding
                    || this.rooms.studio.as_ref().map(key) != rendered
                {
                    return;
                }
                let action = action();
                match &action {
                    StudioAction::Share(p)
                        if this.app_studio.current_project() != Some(p)
                            || !std::rc::Rc::ptr_eq(&canvas, &this.app_studio.click_token) =>
                    {
                        return;
                    }
                    StudioAction::Edit(_)
                        if this.rooms.studio.as_ref().and_then(live_view).is_none() =>
                    {
                        return;
                    }
                    _ => {}
                }
                this.room_studio_action(rendered.map(|key| key.0), action, window, cx);
            },
        )
    }
}

impl Rooms {
    fn studio_pair_current(&self) -> bool {
        self.service.session_binding().is_some_and(|binding| {
            binding.local_pin != binding.peer_pin
                && self.service.device_pin() == Some(binding.local_pin)
                && self.binding == Some(copies::binding(binding))
        })
    }
}
