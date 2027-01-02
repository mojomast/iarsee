//! Local pair only. Keep the typed invitation in memory and never display,
//! serialize or copy a card, invitation or sample into the desktop model.
use super::super::*;
use super::VoicePanel;
use iarsee_native::voice::{Endpoint, Error, Phase, Snapshot};

#[derive(Default)]
pub(super) struct Lab {
    pair: Option<[Endpoint; 2]>,
    generation: u64,
    activation: Option<Subscription>,
    message: Option<String>,
}

#[derive(Clone, Copy)]
enum Action {
    Start,
    Accept,
    Mute(usize, bool),
    Deafen(usize, bool),
    Hold(usize),
    Resume(usize),
    End,
}

impl Lab {
    fn start(&mut self) -> Result<(), Error> {
        if self.pair.is_some() {
            return Err(Error::State);
        }
        let mut host = Endpoint::new()?;
        let guest = Endpoint::new()?;
        host.host(&guest.card())?;
        self.pair = Some([host, guest]);
        self.generation = self.generation.wrapping_add(1);
        self.message = None;
        Ok(())
    }

    fn apply(&mut self, action: Action) -> Result<(), Error> {
        if matches!(action, Action::Start) {
            return self.start();
        }
        let pair = self.pair.as_mut().ok_or(Error::State)?;
        match action {
            Action::Start => unreachable!(),
            Action::Accept => {
                let [host, guest] = pair;
                let offer = host.snapshot().invitation.ok_or(Error::Invitation)?;
                guest.answer(&offer, &host.card())?;
            }
            Action::Mute(i, muted) => pair[i].set_muted(muted),
            Action::Deafen(i, deafened) => pair[i].set_deafened(deafened),
            Action::Hold(i) => pair[i].hold()?,
            Action::Resume(i) => pair[i].resume()?,
            Action::End => self.stop(),
        }
        Ok(())
    }

    fn focus(&self, active: bool) {
        if let Some(pair) = &self.pair {
            for endpoint in pair {
                endpoint.set_focused(active);
                if !active {
                    endpoint.push_to_talk(false);
                }
            }
        }
    }

    fn talk(&self, generation: u64, i: usize, down: bool) {
        if self.generation == generation
            && let Some(pair) = &self.pair
        {
            pair[i].push_to_talk(down);
        }
    }

    fn poll(&mut self) {
        let Some([a, b]) = &self.pair else { return };
        let (a, b) = (a.snapshot(), b.snapshot());
        if a.phase == Phase::Ended || b.phase == Phase::Ended {
            self.stop();
            if let Some(error) = a.error.or(b.error) {
                self.message = Some(format!(
                    "Loopback stopped: {error:?}. Start a new pair to retry."
                ));
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.activation = None;
        self.generation = self.generation.wrapping_add(1);
        if let Some(mut pair) = self.pair.take() {
            for endpoint in &mut pair {
                endpoint.hang_up();
            }
            let [a, b] = pair.map(|endpoint| endpoint.snapshot());
            self.message = Some(format!(
                "Loopback ended · A decoded {} frames · B decoded {} frames",
                a.played, b.played,
            ));
        }
    }
}

impl VoicePanel {
    fn watch_loopback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.loopback.generation;
        self.loopback.activation =
            Some(cx.observe_window_activation(window, |this, window, cx| {
                this.loopback.focus(window.is_window_active());
                cx.notify();
            }));
        // Only retain a weak reference between samples. An older timer cannot
        // update a new pair after an end/restart or keep the panel alive.
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let running = weak.update_in(cx, |this, window, cx| {
                    let lab = &mut this.loopback;
                    if lab.generation != generation || lab.pair.is_none() {
                        return false;
                    }
                    lab.focus(window.is_window_active());
                    if !window.is_window_hovered() {
                        lab.talk(generation, 0, false);
                        lab.talk(generation, 1, false);
                    }
                    lab.poll();
                    cx.notify();
                    lab.pair.is_some()
                });
                match running {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => {
                        // If the window vanished before the entity was released,
                        // stop the associated pair rather than leaving it running.
                        let _ = weak.update(cx, |this, _| {
                            if this.loopback.generation == generation {
                                this.loopback.stop();
                            }
                        });
                        break;
                    }
                }
            }
        })
        .detach();
    }

    fn loopback_button(
        &self,
        index: usize,
        label: &'static str,
        action: Action,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let generation = self.loopback.generation;
        button()
            .id((label, index))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.loopback.generation != generation
                    || (!window.is_window_active() && !matches!(action, Action::End))
                {
                    return;
                }
                this.loopback.message = None;
                match this.loopback.apply(action) {
                    Ok(()) if matches!(action, Action::Start) => this.watch_loopback(window, cx),
                    Ok(()) => {}
                    Err(error) => {
                        this.loopback.stop();
                        this.loopback.message =
                            Some(format!("Loopback failed: {error:?}. Try a new pair."));
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn talk_button(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let generation = self.loopback.generation;
        button()
            .id(("loopback-ptt", index))
            .child("Hold to send tone")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if window.is_window_active() {
                        this.loopback.talk(generation, index, true);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.loopback.talk(generation, index, false);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.loopback.talk(generation, index, false);
                }),
            )
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                if !*hovered {
                    this.loopback.talk(generation, index, false);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn endpoint_row(&self, i: usize, s: &Snapshot, cx: &mut Context<Self>) -> Div {
        let name = ["A · Host", "B · Guest"][i];
        let status = if s.phase == Phase::Held {
            "On hold"
        } else if !s.focused {
            "Window inactive"
        } else if s.deafened {
            "Deafened"
        } else if s.muted {
            "Muted"
        } else if s.transmitting {
            "Sending tone"
        } else {
            "Ready"
        };
        let mut actions = row().flex_wrap().gap_2();
        if s.phase == Phase::Held {
            actions = actions.child(self.loopback_button(i, "Resume", Action::Resume(i), cx));
        } else {
            actions = actions
                .child(self.loopback_button(
                    i,
                    if s.muted { "Unmute" } else { "Mute" },
                    Action::Mute(i, !s.muted),
                    cx,
                ))
                .child(self.loopback_button(
                    i,
                    if s.deafened { "Undeafen" } else { "Deafen" },
                    Action::Deafen(i, !s.deafened),
                    cx,
                ))
                .child(self.loopback_button(i, "Hold", Action::Hold(i), cx));
            if !s.muted && !s.deafened && s.focused {
                actions = actions.child(self.talk_button(i, cx));
            }
        }
        col()
            .gap_1()
            .child(format!("{name} · {status}"))
            .child(actions)
            .child(format!(
                "Sent {} · Decoded {} · Peak {}",
                s.sent, s.played, s.peak
            ))
    }

    pub(super) fn loopback_view(&self, cx: &mut Context<Self>) -> Div {
        let mut view = col()
            .gap_2()
            .child("Opus loopback · Two synthetic endpoints")
            .child("Uses TLS on this computer only. No microphone or speakers.")
            .children(self.loopback.message.clone());
        let Some([a, b]) = &self.loopback.pair else {
            return view.child(row().child(self.loopback_button(
                0,
                "Start loopback",
                Action::Start,
                cx,
            )));
        };
        let (host, guest) = (a.snapshot(), b.snapshot());
        let mut controls = row().flex_wrap().gap_2();
        let can_accept = guest.phase == Phase::Idle && host.invitation.is_some();
        if can_accept {
            view = view.child("A invited B. Both start muted. The test lasts up to one minute.");
            controls = controls.child(self.loopback_button(0, "Accept as B", Action::Accept, cx));
        } else if [host.phase, guest.phase]
            .iter()
            .all(|phase| matches!(phase, Phase::Active | Phase::Held))
        {
            view = view
                .child("Unmute one side, then hold its tone button to test the other side.")
                .child(self.endpoint_row(0, &host, cx))
                .child(self.endpoint_row(1, &guest, cx));
        } else {
            view = view.child(if guest.phase == Phase::Idle {
                "Preparing local invitation…"
            } else {
                "Connecting local endpoints…"
            });
        }
        view.child(controls.child(self.loopback_button(
            0,
            if can_accept {
                "Decline"
            } else {
                "End loopback"
            },
            Action::End,
            cx,
        )))
    }
}

fn button() -> Div {
    div()
        .cursor_pointer()
        .px_2()
        .py_1()
        .border_1()
        .border_color(rgb(0x78869a))
        .rounded(px(4.))
        .hover(|style| style.bg(dim(0x78869a, 36)))
}

#[cfg(test)]
mod tests {
    use super::{Action, Lab, Phase, Snapshot, VoicePanel};
    use std::time::{Duration, Instant};

    fn wait(lab: &Lab, i: usize, ready: impl Fn(&Snapshot) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let s = lab.pair.as_ref().unwrap()[i].snapshot();
            if ready(&s) {
                return;
            }
            assert!(
                s.phase != Phase::Ended && Instant::now() < deadline,
                "loopback failed: {:?} {:?}",
                s.phase,
                s.error
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn acceptance_ptt_focus_and_panel_exit() {
        let mut panel = VoicePanel::synthetic_only();
        let lab = &mut panel.loopback;
        assert!(lab.pair.is_none());
        lab.apply(Action::Start).unwrap();
        let generation = lab.generation;
        wait(lab, 0, |s| s.invitation.is_some());
        lab.poll();
        assert_eq!(lab.pair.as_ref().unwrap()[1].snapshot().phase, Phase::Idle);
        lab.apply(Action::Accept).unwrap();
        for i in 0..2 {
            wait(lab, i, |s| s.phase == Phase::Active && s.muted);
        }
        lab.apply(Action::Mute(0, false)).unwrap();
        lab.talk(generation, 0, true);
        wait(lab, 1, |s| s.played > 0);
        lab.focus(false);
        lab.focus(true);
        assert!(!lab.pair.as_ref().unwrap()[0].snapshot().transmitting);
        lab.apply(Action::Hold(0)).unwrap();
        lab.apply(Action::Resume(0)).unwrap();
        lab.apply(Action::Deafen(1, true)).unwrap();
        assert!(lab.pair.as_ref().unwrap()[1].snapshot().deafened);
        lab.apply(Action::End).unwrap();
        assert!(lab.pair.is_none());
        lab.apply(Action::Start).unwrap();
        assert_ne!(lab.generation, generation);
        panel.cancel();
        assert!(panel.loopback.pair.is_none());
        assert_eq!(panel.call.phase(), iarsee_room_core::voice::Phase::Ended);
    }
}
