//! Local Studio preview. Only the selected project's declarative controls
//! can produce actions, and only inside this panel's synthetic session.
use super::*;
use iarsee_studio::{
    Control, Project,
    simulation::{Delivery, MAX_EVENTS, MAX_PENDING, Permissions, Simulation},
};
use std::{cell::RefCell, rc::Rc};

const ACTORS: [&str; 3] = ["Ada", "Ben", "Cy"];

#[derive(Default)]
pub(super) struct Lab(RefCell<Option<Panel>>);

struct Panel {
    project: Project,
    token: Rc<()>,
    simulation: Option<Simulation>,
    actor: usize,
    delayed: bool,
    duplicate: bool,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum Command {
    Start,
    Stop,
    Select(usize),
    Connection,
    Grant(Permissions),
    Revoke,
    Delay,
    Duplicate,
    Flush,
    Increment(usize),
    Vote(usize, usize),
}

impl Panel {
    fn new(project: &Project) -> Self {
        Self {
            project: project.clone(),
            token: Rc::new(()),
            simulation: None,
            actor: 0,
            delayed: false,
            duplicate: false,
            error: None,
        }
    }

    fn apply(&mut self, command: Command) -> Result<(), String> {
        let actor = self.actor;
        let delivery = match (self.delayed, self.duplicate) {
            (false, false) => Delivery::Immediate,
            (true, false) => Delivery::Delayed,
            (false, true) => Delivery::Duplicate,
            (true, true) => Delivery::DelayedDuplicate,
        };
        match (command, self.simulation.as_mut()) {
            (Command::Start, None) => {
                let mut simulation = Simulation::new(&self.project)?;
                for slot in 0..ACTORS.len() {
                    simulation.connect(slot)?;
                }
                self.simulation = Some(simulation);
            }
            (Command::Start, Some(_)) | (_, None) => return Ok(()),
            (Command::Stop, _) => *self = Self::new(&self.project),
            (Command::Select(slot), _) => self.actor = slot,
            (Command::Connection, Some(sim)) => {
                if sim.participants()[actor].connected {
                    sim.disconnect(actor)?;
                } else {
                    sim.connect(actor)?;
                }
            }
            (Command::Grant(permissions), Some(sim)) => sim.set_permissions(actor, permissions)?,
            (Command::Revoke, Some(sim)) => sim.revoke(actor)?,
            (Command::Delay, _) => self.delayed = !self.delayed,
            (Command::Duplicate, _) => self.duplicate = !self.duplicate,
            (Command::Flush, Some(sim)) => {
                sim.flush()?;
            }
            (Command::Increment(index), Some(sim)) => {
                sim.increment(actor, self.project.controls[index].id(), delivery)?;
            }
            (Command::Vote(index, option), Some(sim)) => {
                sim.vote(actor, self.project.controls[index].id(), option, delivery)?;
            }
        }
        Ok(())
    }
}

impl Iarsee {
    pub(super) fn simulation_panel(&self, project: &Project, cx: &Context<Self>) -> Div {
        // Rendering a different snapshot permanently retires the old queue,
        // even if undo later restores an identical project.
        let mut state = self.simulation_lab.0.borrow_mut();
        if self.overlay != Some(Overlay::AppStudio)
            || self.app_studio.current_project() != Some(project)
        {
            *state = None;
            return col();
        }
        if state
            .as_ref()
            .is_some_and(|panel| &panel.project != project)
        {
            *state = None;
        }
        let panel = state.get_or_insert_with(|| Panel::new(project));
        let t = &self.ws.theme;
        let button = |id: (&'static str, usize),
                      label: String,
                      command: Command,
                      selected: bool| {
            let token = panel.token.clone();
            let studio = self.app_studio.click_token.clone();
            let accent = t.accent;
            row()
                .id(id)
                .cursor_pointer()
                .max_w_full()
                .h(px(26.))
                .px_2()
                .rounded(px(t.radius.min(5.)))
                .border_1()
                .border_color(rgb(if selected { accent } else { t.border }))
                .bg(if selected {
                    dim(accent, 28)
                } else {
                    rgb(t.raised)
                })
                .text_color(rgb(if selected { accent } else { t.text }))
                .hover(move |s| s.bg(dim(accent, 44)))
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.studio_active() || !Rc::ptr_eq(&studio, &this.app_studio.click_token) {
                        return;
                    }
                    let state = this.simulation_lab.0.get_mut();
                    let Some(panel) = state.as_mut() else { return };
                    if !Rc::ptr_eq(&panel.token, &token) {
                        return;
                    }
                    if this.overlay != Some(Overlay::AppStudio)
                        || this.app_studio.current_project() != Some(&panel.project)
                    {
                        *state = None;
                        return;
                    }
                    // A click consumes its entire set of sibling listeners.
                    // Stale clicks cannot follow an actor, grant or run change.
                    panel.token = Rc::new(());
                    panel.error = panel.apply(command).err();
                    cx.notify();
                }))
        };
        let line = || row().flex_none().flex_wrap().gap_1();
        let body = col()
            .flex_none()
            .gap_2()
            .p_2()
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.bg))
            .text_size(px(12.))
            .text_color(rgb(t.text))
            .child(
                line()
                    .child(tag("OFFLINE SIMULATION", t.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(project.title.clone()),
                    )
                    .child(if panel.simulation.is_some() {
                        button(("lab-stop", 0), "Stop".into(), Command::Stop, false)
                    } else {
                        button(("lab-start", 0), "Start".into(), Command::Start, true)
                    }),
            )
            .when_some(panel.error.as_ref(), |body, error| {
                body.child(self.panel_note(error.clone()).text_color(rgb(t.warning)))
            });
        let Some(sim) = &panel.simulation else {
            return body.child(self.panel_note(
                "Start with three synthetic participants and no permissions. Stop clears the run.",
            ));
        };

        let actor = panel.actor;
        let participant = sim.participants()[actor];
        let grants = participant.permissions;
        let toggle = |name: &str, on: bool| format!("{name}: {}", if on { "on" } else { "off" });
        let actors = line()
            .child(tag("ACT AS", t.muted))
            .children(ACTORS.iter().enumerate().map(|(i, name)| {
                let label = if sim.participants()[i].connected {
                    name.to_string()
                } else {
                    format!("{name} · away")
                };
                button(("lab-actor", i), label, Command::Select(i), actor == i)
            }))
            .child(button(
                ("lab-connect", 0),
                if participant.connected {
                    "Disconnect"
                } else {
                    "Rejoin"
                }
                .into(),
                Command::Connection,
                false,
            ));
        let permissions = line()
            .child(tag(format!("{} · permissions", ACTORS[actor]), t.secondary))
            .when(participant.connected, |line| {
                line.child(button(
                    ("lab-vote-grant", 0),
                    toggle("Vote", grants.vote),
                    Command::Grant(Permissions {
                        vote: !grants.vote,
                        ..grants
                    }),
                    grants.vote,
                ))
                .child(button(
                    ("lab-count-grant", 0),
                    toggle("Increment", grants.increment),
                    Command::Grant(Permissions {
                        increment: !grants.increment,
                        ..grants
                    }),
                    grants.increment,
                ))
                .child(button(
                    ("lab-revoke", 0),
                    "Revoke all".into(),
                    Command::Revoke,
                    false,
                ))
            })
            .when(!participant.connected, |line| {
                line.child(self.panel_note("Disconnected. Rejoin to grant permissions."))
            });
        let stats = sim.diagnostics();
        let modes = line()
            .child(tag("DELIVERY", t.muted))
            .child(button(
                ("lab-delay", 0),
                toggle("Delay", panel.delayed),
                Command::Delay,
                panel.delayed,
            ))
            .child(button(
                ("lab-duplicate", 0),
                toggle("Duplicate", panel.duplicate),
                Command::Duplicate,
                panel.duplicate,
            ))
            .child(button(
                ("lab-flush", 0),
                format!("Flush ({})", stats.pending),
                Command::Flush,
                stats.pending > 0,
            ));
        let view = sim.view();
        let controls =
            project
                .controls
                .iter()
                .zip(view.controls)
                .enumerate()
                .map(|(i, (control, value))| {
                    let item = col()
                        .flex_none()
                        .gap_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(rgb(t.border))
                        .child(div().overflow_hidden().child(value.label));
                    match control {
                        Control::Text { .. } => item,
                        Control::Counter { step, .. } => {
                            item.child(line().child(tag(value.value, t.secondary)).child(button(
                                ("lab-count", i),
                                format!("+{step}"),
                                Command::Increment(i),
                                false,
                            )))
                        }
                        Control::Poll { options, .. } => item
                            .child(self.panel_note(value.value).overflow_hidden())
                            .child(line().children(options.iter().enumerate().map(
                                |(n, option)| {
                                    button(
                                        ("lab-vote", i * 8 + n),
                                        format!("Vote {}: {option}", n + 1),
                                        Command::Vote(i, n),
                                        false,
                                    )
                                },
                            ))),
                    }
                });
        body.child(actors)
            .child(permissions)
            .child(modes)
            .when(stats.pending > 0, |body| {
                body.child(self.panel_note("Flush delivers queued actions. Changing permissions or disconnecting clears that actor’s queue."))
            })
            .child(self.panel_note(format!(
                "Events {}/{MAX_EVENTS} · queued {}/{MAX_PENDING} · applied {} · rejected {} · duplicates {} · discarded {}",
                stats.submitted, stats.pending, stats.applied, stats.rejected, stats.duplicates, stats.discarded
            )))
            .children(controls)
    }
}
