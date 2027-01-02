//! Two independent synthetic tests. Only the explicit loopback start action
//! creates temporary identities or a listener. Neither test uses audio devices.
mod loopback;
use super::*;
use iarsee_room_core::{
    DeviceId, InstanceId, MemberId, Room, RoomId,
    voice::{
        Phase, VoiceCall,
        devices::{Direction, Endpoint, EndpointId},
        synthetic::{DELAY_US, Frame, PERIOD_US, SAMPLES, SyntheticCall},
    },
};

const ROOM: RoomId = RoomId([1; 16]);
const PEER: MemberId = MemberId(ROOM, DeviceId([2; 32]));
const SESSION: InstanceId = InstanceId([3; 16]);
const DEVICES: [Endpoint<'static>; 2] = [
    Endpoint {
        id: EndpointId(1),
        direction: Direction::Input,
        label: "Synthetic input",
        is_default: false,
    },
    Endpoint {
        id: EndpointId(2),
        direction: Direction::Output,
        label: "Synthetic output",
        is_default: false,
    },
];

pub(crate) struct VoicePanel {
    loopback: loopback::Lab,
    call: SyntheticCall,
    granted: bool,
    deafened: bool,
    sequence: u64,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum Command {
    Grant,
    Revoke,
    Answer,
    Hold,
    Resume,
    Deafen,
    Step,
    End,
}

impl VoicePanel {
    pub(crate) fn synthetic_only() -> Self {
        let room = Room::open(ROOM, DeviceId([4; 32]), PEER.1, true).expect("fixture room");
        let offer = VoiceCall::incoming(&room, PEER, SESSION).expect("fixture offer");
        let mut call = SyntheticCall::new(offer).expect("pending offer");
        call.controls(true, false, false);
        Self {
            loopback: loopback::Lab::default(),
            call,
            granted: false,
            deafened: false,
            sequence: 0,
            error: None,
        }
    }

    /// Optional immediate close hook; releasing the panel also stops the pair.
    pub(crate) fn cancel(&mut self) {
        self.loopback.stop();
        self.call.disconnect();
    }

    // Four deadlines per click: repair a reordered pair and lose the last frame.
    fn step(&mut self) -> Result<(), String> {
        let base = self.sequence * PERIOD_US;
        let first = if base == 0 { 0 } else { 21_000 };
        for (offset, arrival) in [(0, first), (2, 30_000), (1, 39_000)] {
            let frame = Frame {
                generation: self.call.generation(),
                sequence: self.sequence + offset,
                pcm: &[512; SAMPLES],
            };
            self.call
                .receive(PEER, SESSION, base + arrival, frame)
                .map_err(|e| format!("Frame rejected: {e:?}"))?;
        }
        for tick in 0..4 {
            self.call
                .render(base + DELAY_US + tick * PERIOD_US, &mut [0; SAMPLES])
                .map_err(|e| format!("Playback stopped: {e:?}"))?;
        }
        self.sequence += 4;
        Ok(())
    }

    fn apply(&mut self, command: Command) -> Result<(), String> {
        let generation = self.call.generation();
        match command {
            Command::Grant => {
                self.call
                    .grant(&DEVICES, DEVICES[0].id, DEVICES[1].id)
                    .map_err(|e| format!("Selection failed: {e:?}"))?;
                self.granted = true;
            }
            Command::Revoke => {
                self.call.revoke();
                self.granted = false;
            }
            Command::Answer => self
                .call
                .answer()
                .map_err(|e| format!("Answer failed: {e:?}"))?,
            Command::Hold => self
                .call
                .hold()
                .map_err(|e| format!("Hold failed: {e:?}"))?,
            Command::Resume => self
                .call
                .resume()
                .map_err(|e| format!("Resume failed: {e:?}"))?,
            Command::Deafen => {
                self.deafened = !self.deafened;
                self.call.controls(true, false, self.deafened);
            }
            Command::Step => return self.step(),
            Command::End => self.call.disconnect(),
        }
        if generation != self.call.generation() {
            self.sequence = 0;
        }
        Ok(())
    }
}

impl Drop for VoicePanel {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Render for VoicePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use self::Command::*;
        let phase = self.call.phase();
        let stats = self.call.stats();
        let mut actions = Vec::new();
        if phase != Phase::Ended {
            if self.granted {
                actions.push(("Revoke devices", Revoke));
                match phase {
                    Phase::Incoming => actions.push(("Answer", Answer)),
                    Phase::Held => actions.push(("Resume", Resume)),
                    Phase::Answered => {
                        actions.push(("Hold", Hold));
                        actions.push((if self.deafened { "Undeafen" } else { "Deafen" }, Deafen));
                        if !self.deafened {
                            actions.push(("Simulate 80 ms", Step));
                        }
                    }
                    _ => {}
                }
            } else {
                actions.push(("Allow synthetic devices", Grant));
            }
            actions.push((
                if phase == Phase::Incoming {
                    "Decline"
                } else {
                    "End call"
                },
                End,
            ));
        }
        div()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .child(self.loopback_view(cx))
            .child(
                div()
                    .border_t_1()
                    .border_color(rgb(0x78869a))
                    .pt_3()
                    .child(format!("Manual jitter demo · {phase:?}")),
            )
            .child("Step through simulated packet loss and reordering without a connection.")
            .child(format!(
                "Played {} · Lost {} · Reordered {} · Peak jitter {} µs",
                stats.played, stats.concealed, stats.reordered, stats.timing.peak_jitter_us
            ))
            .child(row().flex_wrap().gap_2().children(actions.into_iter().map(
                |(label, command)| {
                    div()
                        .id(label)
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .border_1()
                        .border_color(rgb(0x78869a))
                        .rounded(px(4.))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.error = this.apply(command).err();
                            cx.notify();
                        }))
                },
            )))
            .children(self.error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, VoicePanel};

    #[test]
    fn repeated_demo_steps_and_resume() {
        let mut panel = VoicePanel::synthetic_only();
        for command in [
            Command::Grant,
            Command::Answer,
            Command::Step,
            Command::Step,
        ] {
            panel.apply(command).unwrap();
        }
        assert_eq!(panel.call.stats().played, 6);
        assert_eq!(panel.call.stats().concealed, 2);
        for command in [
            Command::Revoke,
            Command::Grant,
            Command::Resume,
            Command::Step,
        ] {
            panel.apply(command).unwrap();
        }
        assert_eq!(panel.call.stats().played, 3);
    }
}
