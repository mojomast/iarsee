//! In-memory, single-owner simulation. Supply ordered local clock readings
//! and disconnect on room closure. No device, timer or transport is opened.

use super::{
    Phase, VoiceCall,
    devices::{Direction, Endpoint, EndpointId, Inventory},
    timing::{Metrics, PacketTiming, Sample},
};
use crate::{Error, InstanceId, MemberId};

/// Mono 16 kHz signed PCM, 20 ms per frame.
pub const SAMPLES: usize = 320;
pub const PERIOD_US: u64 = 20_000;
pub const DELAY_US: u64 = 2 * PERIOD_US;
pub const CAPACITY: usize = 8;
pub type Pcm = [i16; SAMPLES];

/// Each generation starts at sequence zero. Send time is implicit:
/// sequence * PERIOD_US. Preserve the original generation on delayed frames.
pub struct Frame<'a> {
    pub generation: u64,
    pub sequence: u64,
    pub pcm: &'a [i16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    Blocked,
    StaleGeneration,
    BadLength,
    ClockRegression,
    Duplicate,
    Late,
    OutsideWindow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub queued: usize,
    pub played: u64,
    pub concealed: u64,
    /// Deadlines missed by the local consumer, including buffered frames.
    pub missed_ticks: u64,
    pub reordered: u64,
    /// Forward arrivals only. `skipped` includes gaps repaired by reordering;
    /// `concealed` counts actual silence substitutions.
    pub timing: Metrics,
}

#[derive(Default)]
struct Buffer {
    slots: [Option<Pcm>; CAPACITY],
    first_due: Option<u64>,
    now: u64,
    next: u64,
    highest: Option<u64>,
    timing: PacketTiming,
    stats: Stats,
}

impl Buffer {
    fn take(&mut self, sequence: u64) -> Option<Pcm> {
        let frame = self.slots[sequence as usize % CAPACITY].take();
        if frame.is_some() {
            self.stats.queued -= 1;
        }
        frame
    }

    /// Move to the current deadline in bounded work, even after a long stall.
    fn advance(&mut self, now: u64) -> Result<Option<u64>, Reject> {
        if now < self.now {
            return Err(Reject::ClockRegression);
        }
        self.now = now;
        let Some(elapsed) = self.first_due.and_then(|due| now.checked_sub(due)) else {
            return Ok(None);
        };
        let due = elapsed / PERIOD_US;
        if due < self.next {
            return Ok(None);
        }
        let skipped = due - self.next;
        for offset in 0..skipped.min(CAPACITY as u64) {
            self.take(self.next + offset);
        }
        self.stats.missed_ticks += skipped;
        self.next = due;
        Ok(Some(due))
    }
}

pub struct SyntheticCall {
    call: VoiceCall,
    route: Option<(EndpointId, EndpointId)>,
    generation: u64,
    buffer: Buffer,
}

impl SyntheticCall {
    /// Consume a pending offer. Local permission must be granted here, even
    /// if controls were configured on the original offer.
    pub fn new(mut call: VoiceCall) -> Result<Self, Error> {
        if !matches!(call.phase, Phase::Incoming | Phase::Outgoing) {
            return Err(Error::Invalid);
        }
        call.controls(false, false, call.muted);
        Ok(Self {
            call,
            route: None,
            generation: 0,
            buffer: Buffer::default(),
        })
    }

    pub fn phase(&self) -> Phase {
        self.call.phase()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn stats(&self) -> Stats {
        self.buffer.stats
    }

    fn flush(&mut self) {
        self.buffer = Buffer::default();
        if let Some(next) = self.generation.checked_add(1) {
            self.generation = next;
        } else {
            self.disconnect();
        }
    }

    /// Explicit local selection and permission. Changes hold an active call.
    pub fn grant(
        &mut self,
        endpoints: &[Endpoint<'_>],
        input: EndpointId,
        output: EndpointId,
    ) -> Result<(), Error> {
        if self.phase() == Phase::Ended {
            return Err(Error::Closed);
        }
        if self.route != Some((input, output)) {
            self.revoke();
        }
        self.validate(endpoints, input, output)?;
        if self.phase() == Phase::Ended {
            return Err(Error::Closed);
        }
        self.route = Some((input, output));
        self.call.controls(true, self.call.focused, self.call.muted);
        Ok(())
    }

    /// Report every synthetic snapshot change before processing further events.
    pub fn refresh(&mut self, endpoints: &[Endpoint<'_>]) -> Result<(), Error> {
        let (input, output) = self.route.ok_or(Error::Unauthorized)?;
        self.validate(endpoints, input, output)
    }

    fn validate(
        &mut self,
        endpoints: &[Endpoint<'_>],
        input: EndpointId,
        output: EndpointId,
    ) -> Result<(), Error> {
        let mut inventory = Inventory::default();
        inventory
            .refresh(endpoints)
            .and_then(|_| inventory.select_output(output))
            .and_then(|_| {
                endpoints
                    .iter()
                    .any(|e| e.id == input && e.direction == Direction::Input)
                    .then_some(())
                    .ok_or(Error::Invalid)
            })
            .inspect_err(|_| self.revoke())
    }

    pub fn revoke(&mut self) {
        if self.route.take().is_some() {
            self.call.device_changed();
            self.flush();
        }
    }

    /// Focus gates answering, resuming and talking. Mute affects talk only.
    pub fn controls(&mut self, focused: bool, muted: bool, deafened: bool) {
        if deafened && !self.call.deafened && self.phase() != Phase::Ended {
            self.flush();
        }
        self.call.set_deafened(deafened);
        self.call.controls(self.route.is_some(), focused, muted);
    }

    pub fn push_to_talk(&mut self, down: bool) {
        self.call.push_to_talk(down);
    }

    pub fn may_transmit(&self, peer: MemberId, session: InstanceId) -> bool {
        self.route.is_some() && self.call.may_transmit(peer, session)
    }

    pub fn answer(&mut self) -> Result<(), Error> {
        self.call.answer(self.call.peer, self.call.session)
    }

    pub fn peer_answer(&mut self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        self.call.peer_answer(peer, session)?;
        if self.route.is_none() {
            self.call.device_changed();
        }
        Ok(())
    }

    pub fn hold(&mut self) -> Result<(), Error> {
        self.call.hold(self.call.peer, self.call.session)?;
        self.flush();
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), Error> {
        self.call.resume(self.call.peer, self.call.session)
    }

    pub fn peer_disconnect(&mut self, peer: MemberId, session: InstanceId) -> Result<(), Error> {
        self.call.check(peer, session)?;
        self.disconnect();
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.call.disconnect();
        self.route = None;
        self.buffer = Buffer::default();
    }

    pub fn receive(
        &mut self,
        peer: MemberId,
        session: InstanceId,
        now_us: u64,
        frame: Frame<'_>,
    ) -> Result<(), Reject> {
        if self.route.is_none() || !self.call.may_play(peer, session) {
            return Err(Reject::Blocked);
        }
        if frame.generation != self.generation {
            return Err(Reject::StaleGeneration);
        }
        let pcm: &Pcm = frame.pcm.try_into().map_err(|_| Reject::BadLength)?;
        let b = &mut self.buffer;
        b.advance(now_us)?;
        let seq = frame.sequence;
        let ahead = seq.checked_sub(b.next).ok_or(Reject::Late)?;
        if ahead >= CAPACITY as u64 {
            return Err(Reject::OutsideWindow);
        }
        let slot = &mut b.slots[seq as usize % CAPACITY];
        if slot.is_some() {
            return Err(Reject::Duplicate);
        }
        let sent_us = seq.checked_mul(PERIOD_US).ok_or(Reject::OutsideWindow)?;
        let first = match b.first_due {
            Some(first) => first,
            None => now_us.checked_add(DELAY_US).ok_or(Reject::OutsideWindow)?,
        };
        let deadline = first.checked_add(sent_us).ok_or(Reject::OutsideWindow)?;
        if now_us > deadline {
            return Err(Reject::Late);
        }
        b.first_due = Some(first);
        if b.highest.is_some_and(|high| seq < high) {
            b.stats.reordered += 1;
        } else {
            b.highest = Some(seq);
            b.timing.observe(Sample {
                sequence: seq,
                sent_us,
                arrived_us: now_us,
            });
            b.stats.timing = b.timing.metrics();
        }
        *slot = Some(*pcm);
        b.stats.queued += 1;
        Ok(())
    }

    /// At most one frame per deadline. Always clear the caller's scratch
    /// buffer, including on error or during prefill. Some(sequence) denotes
    /// a due frame (silence if lost); None means no tick due.
    pub fn render(&mut self, now_us: u64, output: &mut Pcm) -> Result<Option<u64>, Reject> {
        output.fill(0);
        if self.route.is_none() || !self.call.may_play(self.call.peer, self.call.session) {
            return Err(Reject::Blocked);
        }
        let b = &mut self.buffer;
        let Some(seq) = b.advance(now_us)? else {
            return Ok(None);
        };
        if let Some(pcm) = b.take(seq) {
            *output = pcm;
            b.stats.played += 1;
        } else {
            b.stats.concealed += 1;
        }
        b.next += 1;
        Ok(Some(seq))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceId, Room, RoomId};

    const ID: RoomId = RoomId([1; 16]);
    const PEER: MemberId = MemberId(ID, DeviceId([2; 32]));
    const SESSION: InstanceId = InstanceId([3; 16]);
    const OTHER: InstanceId = InstanceId([4; 16]);
    const INPUT: EndpointId = EndpointId(1);
    const OUTPUT: EndpointId = EndpointId(2);
    const DEVICES: [Endpoint<'static>; 2] = [
        Endpoint {
            id: INPUT,
            label: "Mic",
            direction: Direction::Input,
            is_default: false,
        },
        Endpoint {
            id: OUTPUT,
            label: "Sink",
            direction: Direction::Output,
            is_default: true,
        },
    ];

    fn room() -> Room {
        Room::open(ID, DeviceId([5; 32]), PEER.1, true).unwrap()
    }

    fn active() -> SyntheticCall {
        let offer = VoiceCall::incoming(&room(), PEER, SESSION).unwrap();
        let mut call = SyntheticCall::new(offer).unwrap();
        assert_eq!(call.answer(), Err(Error::Unauthorized));
        call.grant(&DEVICES, INPUT, OUTPUT).unwrap();
        assert!(call.answer().is_err());
        call.controls(true, false, false);
        call.answer().unwrap();
        call
    }

    fn frame(sequence: u64) -> Frame<'static> {
        Frame {
            generation: 0,
            sequence,
            pcm: &[7; SAMPLES],
        }
    }

    #[test]
    fn outgoing_without_permission_stays_held_after_peer_answers() {
        let mut c = SyntheticCall::new(VoiceCall::outgoing(&room(), SESSION).unwrap()).unwrap();
        c.controls(true, false, false);
        assert!(c.peer_answer(PEER, OTHER).is_err());
        c.peer_answer(PEER, SESSION).unwrap();
        assert_eq!(c.phase(), Phase::Held);
        assert!(c.resume().is_err());
        c.grant(&DEVICES, INPUT, OUTPUT).unwrap();
        assert_eq!(c.receive(PEER, SESSION, 0, frame(0)), Err(Reject::Blocked));
        c.resume().unwrap();
        assert!(c.peer_disconnect(PEER, OTHER).is_err());
        c.receive(PEER, SESSION, 0, frame(0)).unwrap();
        c.peer_disconnect(PEER, SESSION).unwrap();
        assert_eq!(c.stats(), Stats::default());
        assert_eq!(c.grant(&DEVICES, INPUT, OUTPUT), Err(Error::Closed));
        assert_eq!(c.resume(), Err(Error::Closed));
    }

    #[test]
    fn reorder_before_deadline_and_conceal_missing_ticks_once() {
        let mut c = active();
        let mut out = [1; SAMPLES];
        c.receive(PEER, SESSION, 0, frame(1)).unwrap();
        c.receive(
            PEER,
            SESSION,
            100,
            Frame {
                pcm: &[9; SAMPLES],
                ..frame(0)
            },
        )
        .unwrap();
        c.receive(PEER, SESSION, 39_000, frame(3)).unwrap();
        assert_eq!(c.stats().timing.peak_jitter_us, 1000);
        assert_eq!(c.stats().reordered, 1);
        assert_eq!(c.render(39_999, &mut out), Ok(None));
        assert_eq!(out, [0; SAMPLES]);
        for (seq, value) in [9, 7, 0, 7].into_iter().enumerate() {
            let now = DELAY_US + seq as u64 * PERIOD_US;
            assert_eq!(c.render(now, &mut out), Ok(Some(seq as u64)));
            assert_eq!(out, [value; SAMPLES]);
            assert_eq!(c.render(now, &mut out), Ok(None));
        }
        assert_eq!(c.stats().played, 3);
        assert_eq!(c.stats().concealed, 1);
        assert_eq!(
            c.receive(PEER, SESSION, 100_000, frame(2)),
            Err(Reject::Late)
        );
    }

    #[test]
    fn validates_binding_size_window_and_clock_with_bounded_stall_recovery() {
        let mut c = active();
        assert_eq!(c.receive(PEER, OTHER, 100, frame(0)), Err(Reject::Blocked));
        assert_eq!(
            c.receive(MemberId(RoomId([0; 16]), PEER.1), SESSION, 100, frame(0)),
            Err(Reject::Blocked)
        );
        assert_eq!(
            c.receive(
                PEER,
                SESSION,
                100,
                Frame {
                    pcm: &[],
                    ..frame(0)
                }
            ),
            Err(Reject::BadLength)
        );
        assert_eq!(
            c.receive(PEER, SESSION, 1, frame(u64::MAX)),
            Err(Reject::OutsideWindow)
        );
        for i in 0..CAPACITY as u64 {
            c.receive(PEER, SESSION, 2, frame(i)).unwrap();
        }
        assert_eq!(
            c.receive(PEER, SESSION, 1, frame(0)),
            Err(Reject::ClockRegression)
        );
        assert_eq!(
            c.receive(PEER, SESSION, 2, frame(0)),
            Err(Reject::Duplicate)
        );
        assert_eq!(
            c.receive(PEER, SESSION, 2, frame(CAPACITY as u64)),
            Err(Reject::OutsideWindow)
        );
        assert_eq!(c.stats().queued, CAPACITY);
        let mut out = [1; SAMPLES];
        let seq = (u64::MAX - DELAY_US - 2) / PERIOD_US;
        assert_eq!(c.render(u64::MAX, &mut out), Ok(Some(seq)));
        assert_eq!(c.stats().queued, 0);
        assert_eq!(c.stats().missed_ticks, seq);
        assert_eq!(out, [0; SAMPLES]);
    }

    #[test]
    fn ring_reuse_ignores_late_data_without_overwriting_future_frames() {
        let mut c = active();
        let mut out = [0; SAMPLES];
        c.receive(PEER, SESSION, 0, frame(0)).unwrap();
        for seq in 0..32 {
            let now = DELAY_US + seq * PERIOD_US;
            assert_eq!(c.render(now, &mut out), Ok(Some(seq)));
            assert_eq!(out, [7; SAMPLES]);
            c.receive(PEER, SESSION, now, frame(seq + 1)).unwrap();
            assert_eq!(c.receive(PEER, SESSION, now, frame(seq)), Err(Reject::Late));
        }
        let now = DELAY_US + 33 * PERIOD_US + 1;
        assert_eq!(c.receive(PEER, SESSION, now, frame(33)), Err(Reject::Late));
        assert_eq!(c.render(now, &mut out), Ok(Some(33)));
        assert_eq!(out, [0; SAMPLES]);
        assert_eq!(c.stats().missed_ticks, 1);
        assert_eq!(c.stats().concealed, 1);
    }

    #[test]
    fn interruptions_discard_frames_and_require_fresh_press() {
        for interruption in 0..5 {
            let mut c = active();
            c.push_to_talk(true);
            assert!(c.may_transmit(PEER, SESSION));
            c.receive(PEER, SESSION, 0, frame(0)).unwrap();
            match interruption {
                0 => c.hold().unwrap(),
                1 => c.controls(true, false, true),
                2 => c.revoke(),
                3 => assert!(c.refresh(&DEVICES[1..]).is_err()),
                _ => assert!(c.refresh(&[DEVICES[0]; 2]).is_err()),
            }
            let mut out = [1; SAMPLES];
            assert_eq!(c.render(DELAY_US, &mut out), Err(Reject::Blocked));
            assert_eq!(out, [0; SAMPLES]);
            assert_eq!(c.stats(), Stats::default());
            if interruption >= 2 {
                assert!(c.resume().is_err());
                c.grant(&DEVICES, INPUT, OUTPUT).unwrap();
            }
            c.controls(true, false, false);
            if interruption != 1 {
                c.resume().unwrap();
            }
            c.push_to_talk(true);
            assert!(!c.may_transmit(PEER, SESSION));
            c.push_to_talk(false);
            c.push_to_talk(true);
            assert!(c.may_transmit(PEER, SESSION));
            assert_eq!(
                c.receive(PEER, SESSION, 0, frame(0)),
                Err(Reject::StaleGeneration)
            );
            c.receive(
                PEER,
                SESSION,
                0,
                Frame {
                    generation: c.generation(),
                    ..frame(0)
                },
            )
            .unwrap();
        }
    }
}
