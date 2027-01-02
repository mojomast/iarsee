//! One call per value. The host supplies a fresh session per offer, the
//! authenticated peer separately from signaling, and ordered local input.
//! Disconnect on room closure or loss of the peer binding.

pub mod devices;
pub mod levels;
pub mod synthetic;
pub mod timing;

use crate::{Error, InstanceId, MemberId, Room};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Incoming,
    Outgoing,
    Answered,
    Held,
    Ended,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Up,
    Talking,
    AwaitRelease,
}

pub struct VoiceCall {
    peer: MemberId,
    session: InstanceId,
    phase: Phase,
    permitted: bool,
    focused: bool,
    muted: bool,
    deafened: bool,
    button: Button,
}

impl VoiceCall {
    /// Local initiation is explicit caller consent.
    pub fn outgoing(room: &Room, session: InstanceId) -> Result<Self, Error> {
        let [_, peer] = room.members().ok_or(Error::Closed)?;
        Ok(Self {
            peer,
            session,
            phase: Phase::Outgoing,
            permitted: false,
            focused: false,
            muted: false,
            deafened: false,
            button: Button::Up,
        })
    }

    pub fn incoming(room: &Room, source: MemberId, session: InstanceId) -> Result<Self, Error> {
        let mut call = Self::outgoing(room, session)?;
        call.check(source, session)?;
        call.phase = Phase::Incoming;
        Ok(call)
    }

    fn check(&self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        if self.phase == Phase::Ended {
            Err(Error::Closed)
        } else if peer != self.peer || session != self.session {
            Err(Error::Unauthorized)
        } else {
            Ok(())
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Only a local user action can accept an incoming offer.
    pub fn answer(&mut self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        self.check(peer, session)?;
        if self.phase != Phase::Incoming || !self.permitted || !self.focused {
            return Err(Error::Unauthorized);
        }
        self.phase = Phase::Answered;
        Ok(())
    }

    pub fn peer_answer(&mut self, source: MemberId, session: InstanceId) -> Result<(), Error> {
        self.check(source, session)?;
        if self.phase != Phase::Outgoing {
            return Err(Error::Unauthorized);
        }
        self.phase = Phase::Answered;
        Ok(())
    }

    pub fn peer_disconnect(&mut self, source: MemberId, session: InstanceId) -> Result<(), Error> {
        self.check(source, session)?;
        self.disconnect();
        Ok(())
    }

    /// Local decline, hangup or loss of connection is terminal.
    pub fn disconnect(&mut self) {
        self.phase = Phase::Ended;
        self.permitted = false;
        self.button = Button::Up;
    }

    /// Local hold suspends both directions without clearing mute or deafen.
    pub fn hold(&mut self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        self.check(peer, session)?;
        if self.phase != Phase::Answered {
            return Err(Error::Unauthorized);
        }
        self.phase = Phase::Held;
        self.interrupt_press();
        Ok(())
    }

    /// Only an explicit, focused local action can resume this session.
    pub fn resume(&mut self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        self.check(peer, session)?;
        if self.phase != Phase::Held || !self.permitted || !self.focused {
            return Err(Error::Unauthorized);
        }
        self.phase = Phase::Answered;
        Ok(())
    }

    /// The host reports a local input or output change before using the
    /// replacement. Reconfirm permission and explicitly resume an active call.
    pub fn device_changed(&mut self) {
        self.permitted = false;
        if self.phase == Phase::Answered {
            self.phase = Phase::Held;
        }
        self.interrupt_press();
    }

    pub fn set_deafened(&mut self, deafened: bool) {
        if self.phase == Phase::Ended {
            return;
        }
        self.deafened = deafened;
        if deafened {
            self.interrupt_press();
        }
    }

    /// Mute affects only local transmission. Deafen blocks both directions.
    pub fn may_play(&self, source: MemberId, session: InstanceId) -> bool {
        self.check(source, session).is_ok()
            && self.phase == Phase::Answered
            && self.permitted
            && !self.deafened
    }

    /// Recheck once per output frame. Never fall back to the system default.
    pub fn playback_target(
        &self,
        source: MemberId,
        session: InstanceId,
        inventory: &devices::Inventory<'_>,
    ) -> Option<devices::EndpointId> {
        inventory
            .selected_output()
            .filter(|_| self.may_play(source, session))
    }

    /// Update local permission, focus and input mute. A held button
    /// cannot start again via auto-repeat when a control is restored.
    pub fn controls(&mut self, permitted: bool, focused: bool, muted: bool) {
        if self.phase == Phase::Ended {
            return;
        }
        self.permitted = permitted;
        self.focused = focused;
        self.muted = muted;
        if !self.ready() {
            self.interrupt_press();
        }
    }

    fn interrupt_press(&mut self) {
        if self.button == Button::Talking {
            self.button = Button::AwaitRelease;
        }
    }

    fn ready(&self) -> bool {
        self.phase == Phase::Answered
            && self.permitted
            && self.focused
            && !self.muted
            && !self.deafened
    }

    pub fn push_to_talk(&mut self, down: bool) {
        if !down {
            self.button = Button::Up;
        } else if self.button == Button::Up && self.phase != Phase::Ended {
            self.button = if self.ready() {
                Button::Talking
            } else {
                Button::AwaitRelease
            };
        }
    }

    /// Check against the intended destination on every use.
    pub fn may_transmit(&self, peer: MemberId, session: InstanceId) -> bool {
        self.check(peer, session).is_ok() && self.ready() && self.button == Button::Talking
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, DeviceId, RoomId};

    const ROOM: RoomId = RoomId([1; 16]);
    const LOCAL: DeviceId = DeviceId([2; 32]);
    const PEER: MemberId = MemberId(ROOM, DeviceId([3; 32]));
    const CALL: InstanceId = InstanceId([4; 16]);
    const OTHER: InstanceId = InstanceId([5; 16]);

    fn room() -> Room {
        Room::open(ROOM, LOCAL, PEER.1, true).unwrap()
    }

    #[test]
    fn only_the_pinned_peer_in_an_open_room_can_offer() {
        let mut room = room();
        for source in [MemberId(ROOM, LOCAL), MemberId(RoomId([9; 16]), PEER.1)] {
            assert!(matches!(
                VoiceCall::incoming(&room, source, CALL),
                Err(Error::Unauthorized)
            ));
        }
        room.local(Action::Leave).unwrap();
        assert!(matches!(
            VoiceCall::outgoing(&room, CALL),
            Err(Error::Closed)
        ));
    }

    #[test]
    fn incoming_requires_local_answer_and_fresh_press() {
        let mut call = VoiceCall::incoming(&room(), PEER, CALL).unwrap();
        call.controls(false, true, false);
        assert!(call.answer(PEER, CALL).is_err());
        call.controls(true, true, false);
        assert!(call.peer_answer(PEER, CALL).is_err());
        assert!(call.answer(PEER, OTHER).is_err());
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.answer(PEER, CALL).unwrap();
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.push_to_talk(false);
        call.push_to_talk(true);
        assert!(call.may_transmit(PEER, CALL));
        call.push_to_talk(false);
        assert!(!call.may_transmit(PEER, CALL));
    }

    #[test]
    fn wrong_party_or_session_cannot_answer_use_or_end_call() {
        let mut call = VoiceCall::outgoing(&room(), CALL).unwrap();
        call.controls(true, true, false);
        assert!(call.answer(PEER, CALL).is_err());
        let wrong = [(MemberId(ROOM, LOCAL), CALL), (PEER, OTHER)];
        for (peer, session) in wrong {
            assert!(call.peer_answer(peer, session).is_err());
        }
        assert_eq!(call.phase(), Phase::Outgoing);
        call.peer_answer(PEER, CALL).unwrap();
        assert!(call.peer_answer(PEER, CALL).is_err());
        call.push_to_talk(true);
        for (peer, session) in wrong {
            assert!(!call.may_transmit(peer, session));
            assert!(call.peer_disconnect(peer, session).is_err());
        }
        assert!(call.may_transmit(PEER, CALL));
        call.peer_disconnect(PEER, CALL).unwrap();
        assert!(!call.may_transmit(PEER, CALL));
        assert_eq!(call.peer_answer(PEER, CALL), Err(Error::Closed));
    }

    #[test]
    fn hold_requires_an_answer_and_resume_is_local_and_session_bound() {
        let mut call = VoiceCall::outgoing(&room(), CALL).unwrap();
        call.controls(true, true, false);
        assert!(call.hold(PEER, CALL).is_err());
        assert!(call.resume(PEER, CALL).is_err());
        assert!(!call.may_play(PEER, CALL));
        call.peer_answer(PEER, CALL).unwrap();
        call.push_to_talk(true);
        assert!(call.may_transmit(PEER, CALL));
        call.hold(PEER, CALL).unwrap();
        assert!(!call.may_transmit(PEER, CALL));
        assert!(!call.may_play(PEER, CALL));
        assert!(call.peer_answer(PEER, CALL).is_err());
        assert!(call.resume(PEER, OTHER).is_err());
        assert!(call.resume(MemberId(ROOM, LOCAL), CALL).is_err());
        call.controls(true, false, false);
        assert!(call.resume(PEER, CALL).is_err());
        call.controls(true, true, false);
        assert_eq!(call.phase(), Phase::Held);
        call.resume(PEER, CALL).unwrap();
        assert!(call.may_play(PEER, CALL));
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.push_to_talk(false);
        call.push_to_talk(true);
        assert!(call.may_transmit(PEER, CALL));
    }

    #[test]
    fn playback_requires_both_current_consent_and_a_selected_output() {
        use devices::{Direction, Endpoint, EndpointId, Inventory};
        let sink = EndpointId(7);
        let outputs = [Endpoint {
            id: sink,
            direction: Direction::Output,
            label: "Test output",
            is_default: true,
        }];
        let mut inventory = Inventory::default();
        inventory.refresh(&outputs).unwrap();
        let mut call = VoiceCall::incoming(&room(), PEER, CALL).unwrap();
        call.controls(true, true, false);
        call.answer(PEER, CALL).unwrap();
        assert_eq!(call.playback_target(PEER, CALL, &inventory), None);
        inventory.select_output(sink).unwrap();
        assert_eq!(call.playback_target(PEER, CALL, &inventory), Some(sink));
        assert_eq!(call.playback_target(PEER, OTHER, &inventory), None);
        call.controls(false, true, false);
        assert_eq!(call.playback_target(PEER, CALL, &inventory), None);
        call.controls(true, true, true);
        assert_eq!(call.playback_target(PEER, CALL, &inventory), Some(sink));
        call.set_deafened(true);
        assert_eq!(call.playback_target(PEER, CALL, &inventory), None);
        inventory.refresh(&[]).unwrap();
        inventory.refresh(&outputs).unwrap();
        call.set_deafened(false);
        assert_eq!(call.playback_target(PEER, CALL, &inventory), None);
    }

    #[test]
    fn deafen_survives_hold_and_cannot_restore_a_press_or_clear_mute() {
        let mut call = VoiceCall::incoming(&room(), PEER, CALL).unwrap();
        call.controls(true, true, false);
        call.answer(PEER, CALL).unwrap();
        assert!(!call.may_play(PEER, OTHER));
        assert!(!call.may_play(MemberId(ROOM, LOCAL), CALL));
        call.push_to_talk(true);
        call.set_deafened(true);
        assert!(!call.may_play(PEER, CALL));
        assert!(!call.may_transmit(PEER, CALL));
        call.set_deafened(false);
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.set_deafened(true);
        call.controls(true, true, true);
        call.hold(PEER, CALL).unwrap();
        call.resume(PEER, CALL).unwrap();
        assert!(!call.may_play(PEER, CALL));
        call.set_deafened(false);
        assert!(call.may_play(PEER, CALL));
        call.push_to_talk(false);
        call.push_to_talk(true);
        call.controls(true, true, false);
        assert!(!call.may_transmit(PEER, CALL));
    }

    #[test]
    fn device_change_requires_permission_resume_and_a_new_press() {
        let mut call = VoiceCall::outgoing(&room(), CALL).unwrap();
        call.controls(true, true, false);
        call.peer_answer(PEER, CALL).unwrap();
        call.push_to_talk(true);
        call.device_changed();
        assert!(!call.may_transmit(PEER, CALL));
        assert!(call.resume(PEER, CALL).is_err());
        call.controls(true, true, false);
        assert!(!call.may_play(PEER, CALL));
        call.resume(PEER, CALL).unwrap();
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.push_to_talk(false);
        call.push_to_talk(true);
        assert!(call.may_transmit(PEER, CALL));
        call.device_changed();
        call.peer_disconnect(PEER, CALL).unwrap();
        call.device_changed();
        call.controls(true, true, false);
        assert_eq!(call.resume(PEER, CALL), Err(Error::Closed));
        assert!(!call.may_play(PEER, CALL));
        assert!(!call.may_transmit(PEER, CALL));
    }

    #[test]
    fn permission_focus_and_mute_each_cut_off_a_held_press() {
        let mut call = VoiceCall::outgoing(&room(), CALL).unwrap();
        call.peer_answer(PEER, CALL).unwrap();
        call.push_to_talk(true);
        assert!(!call.may_transmit(PEER, CALL));
        call.controls(true, true, false);
        for (permission, focus, mute) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            call.push_to_talk(false);
            call.push_to_talk(true);
            assert!(call.may_transmit(PEER, CALL));
            call.controls(permission, focus, mute);
            assert!(!call.may_transmit(PEER, CALL));
            call.controls(true, true, false);
            call.push_to_talk(true);
            assert!(!call.may_transmit(PEER, CALL));
        }
        call.disconnect();
        call.controls(true, true, false);
        call.push_to_talk(false);
        call.push_to_talk(true);
        assert_eq!(call.phase(), Phase::Ended);
        assert!(!call.may_transmit(PEER, CALL));
    }
}
