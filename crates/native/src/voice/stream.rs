//! RFC 7587 Opus in RTP v2 over RFC 4571 on a dedicated direct TLS channel.
use super::{Error, Phase, Shared, lock};
use iarsee_direct::Channel;
use iarsee_room_core::voice::{levels, synthetic::SAMPLES};
use opus_rs::{Application, OpusDecoder, OpusEncoder};
use rtp::{header::Header, packet::Packet};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split},
    time::{Instant, sleep_until, timeout},
};
use webrtc_util::marshal::{Marshal, Unmarshal};

// Out-of-band mapping for this pair: a=rtpmap:111 opus/48000/2.
const OPUS_PT: u8 = 111;
const STEP: u32 = 48_000 / 50;
const RATE: i32 = 16_000;
const MAX_PACKET: usize = 256;
const MAX_RTP: usize = 12 + MAX_PACKET;
const PERIOD: Duration = Duration::from_millis(20);
const TICKS: u32 = 3_000;
const STALL: Duration = Duration::from_secs(2);

// RFC 6716 §3.1: mono, packing code 0, exactly one 20 ms frame.
// A TOC byte alone would request concealment from this decoder.
fn validate(packet: &[u8]) -> Result<(), Error> {
    if !(2..=MAX_PACKET).contains(&packet.len())
        || packet[0] & 7 != 0
        || !matches!(packet[0] >> 3, 1 | 5 | 9 | 13 | 15 | 19 | 23 | 27 | 31)
    {
        return Err(Error::Protocol);
    }
    Ok(())
}

struct Source {
    ssrc: u32,
    sequence: u16,
    origin: u32,
    last_tick: Option<u32>,
}

impl Source {
    fn new() -> Result<Self, Error> {
        let mut seed = [0; 10];
        getrandom::fill(&mut seed).map_err(|_| Error::Worker)?;
        Ok(Self {
            ssrc: u32::from_be_bytes(seed[..4].try_into().unwrap()),
            sequence: u16::from_be_bytes(seed[4..6].try_into().unwrap()),
            origin: u32::from_be_bytes(seed[6..].try_into().unwrap()),
            last_tick: None,
        })
    }

    fn packet(&mut self, tick: u32, payload: &[u8]) -> Result<Packet, Error> {
        validate(payload)?;
        let header = Header {
            version: 2,
            payload_type: OPUS_PT,
            marker: self.last_tick.is_none_or(|last| tick != last + 1),
            sequence_number: self.sequence,
            timestamp: self.origin.wrapping_add(tick * STEP),
            ssrc: self.ssrc,
            ..Header::default()
        };
        self.last_tick = Some(tick);
        self.sequence = self.sequence.wrapping_add(1);
        Ok(Packet {
            header,
            payload: payload.to_vec().into(),
        })
    }
}

fn check(packet: &Packet, previous: Option<&Header>) -> Result<(), Error> {
    let h = &packet.header;
    if h.version != 2 || h.payload_type != OPUS_PT || h.padding || h.extension || !h.csrc.is_empty()
    {
        return Err(Error::Protocol);
    }
    if let Some(last) = previous {
        let delta = h.timestamp.wrapping_sub(last.timestamp);
        if h.ssrc != last.ssrc
            || h.sequence_number != last.sequence_number.wrapping_add(1)
            || !(STEP..=STEP * TICKS).contains(&delta)
            || !delta.is_multiple_of(STEP)
            || (delta > STEP && !h.marker)
        {
            return Err(Error::Protocol);
        }
    }
    validate(&packet.payload)
}

async fn write_frame(io: &mut (impl AsyncWrite + Unpin), packet: &Packet) -> Result<(), Error> {
    let mut bytes = [0; 2 + MAX_RTP];
    let len = packet
        .marshal_to(&mut bytes[2..])
        .map_err(|_| Error::Protocol)?;
    bytes[..2].copy_from_slice(&(len as u16).to_be_bytes());
    io.write_all(&bytes[..2 + len])
        .await
        .map_err(|_| Error::Transport)?;
    io.flush().await.map_err(|_| Error::Transport)
}

// Called after the first length octet. EOF within a frame is an error.
// RFC 4571 permits null packets; they carry no application meaning.
async fn read_frame(io: &mut (impl AsyncRead + Unpin), high: u8) -> Result<Option<Packet>, Error> {
    let low = io.read_u8().await.map_err(|_| Error::Transport)?;
    let len = u16::from_be_bytes([high, low]) as usize;
    if len == 0 {
        return Ok(None);
    }
    if !(14..=MAX_RTP).contains(&len) {
        return Err(Error::Protocol);
    }
    let mut bytes = [0; MAX_RTP];
    let frame = &mut bytes[..len];
    io.read_exact(frame).await.map_err(|_| Error::Transport)?;
    // Only fixed RTP v2 headers: reject extensions, padding and CSRC lists
    // before invoking a general-purpose packet parser.
    if frame[0] != 0x80 {
        return Err(Error::Protocol);
    }
    Packet::unmarshal(&mut &frame[..])
        .map(Some)
        .map_err(|_| Error::Protocol)
}

fn measure(decoder: &mut OpusDecoder, packet: &[u8]) -> Result<u16, Error> {
    let mut samples = [0.0; SAMPLES];
    let count = decoder
        .decode(packet, SAMPLES, &mut samples)
        .map_err(|_| Error::Codec)?;
    if count != SAMPLES || samples.iter().any(|v| !v.is_finite()) {
        return Err(Error::Codec);
    }
    let pcm = samples.map(|v| (v * 32768.0) as i16);
    Ok(levels::measure(&pcm).map_err(|_| Error::Codec)?.peak)
}

pub(super) async fn exchange(shared: &Shared, io: &mut Channel) -> Result<(), Error> {
    let (mut reader, mut writer) = split(io);
    // No packets are needed from a muted peer. Keep the two directions
    // independent; completing either one ends the whole test.
    tokio::select! {
        biased;
        result = receive(shared, &mut reader) => result,
        result = send(shared, &mut writer) => result,
    }
}

async fn send(shared: &Shared, io: &mut (impl AsyncWrite + Unpin)) -> Result<(), Error> {
    // Fixed periodic test signal. No external PCM entry point.
    let tone: [i16; SAMPLES] =
        std::array::from_fn(|i| (8000.0 * (std::f32::consts::TAU * i as f32 / 40.0).sin()) as i16);
    let mut encoder = OpusEncoder::new(RATE, 1, Application::Voip).map_err(|_| Error::Codec)?;
    encoder.bitrate_bps = 16_000;
    let mut source = Source::new()?;
    let mut outgoing = [0; MAX_PACKET];
    let started = Instant::now();
    let mut tick = 0;
    while tick < TICKS {
        let (allowed, press) = {
            let s = lock(shared);
            if s.view.phase == Phase::Ended {
                return Ok(());
            }
            (s.view.transmitting, s.press)
        };
        if allowed {
            let len = encoder
                .encode_i16(&tone, SAMPLES, &mut outgoing)
                .map_err(|_| Error::Codec)?;
            let still_allowed = {
                let s = lock(shared);
                s.view.transmitting && s.press == press
            };
            if still_allowed {
                let packet = source.packet(tick, outgoing.get(..len).ok_or(Error::Codec)?)?;
                timeout(STALL, write_frame(io, &packet))
                    .await
                    .map_err(|_| Error::Timeout)??;
                let mut s = lock(shared);
                if s.view.phase != Phase::Ended {
                    s.view.sent += 1;
                }
            }
        }
        // Advance the sampling clock even when muted. Skip missed periods
        // instead of sending bursts. Sequence counts only transmitted RTP.
        tick += 1;
        sleep_until(started + PERIOD * tick).await;
        tick = tick.max((started.elapsed().as_millis() / PERIOD.as_millis()) as u32);
    }
    Ok(())
}

async fn receive(shared: &Shared, io: &mut (impl AsyncRead + Unpin)) -> Result<(), Error> {
    let mut decoder = OpusDecoder::new(RATE, 1).map_err(|_| Error::Codec)?;
    let mut previous = None;
    let mut frames = 0;
    let mut next = Instant::now();
    loop {
        let mut first = [0];
        let count = match timeout(PERIOD * 5, io.read(&mut first)).await {
            Ok(result) => result.map_err(|_| Error::Transport)?,
            Err(_) => {
                lock(shared).view.peak = 0;
                continue;
            }
        };
        if count == 0 {
            return Ok(());
        }
        frames += 1;
        if frames > TICKS {
            return Err(Error::Protocol);
        }
        let generation = lock(shared).generation;
        // Keep timer rounding from accumulating delay. After a stall allow
        // at most one extra frame before returning to the 50 Hz budget.
        next = (next + PERIOD).max(Instant::now());
        let packet = timeout(STALL, read_frame(io, first[0]))
            .await
            .map_err(|_| Error::Timeout)??;
        if let Some(packet) = packet {
            check(&packet, previous.as_ref())?;
            previous = Some(packet.header);
            let peak = measure(&mut decoder, &packet.payload)?;
            let mut s = lock(shared);
            if s.generation == generation
                && s.gate
                    .as_ref()
                    .is_some_and(|g| g.call.may_play(g.peer, g.session))
            {
                s.view.peak = peak;
                s.view.played += 1;
            }
        }
        // Bound work even for null packets and a continuously readable peer.
        sleep_until(next).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SILENCE: &[u8] = &[0xf8, 0xff, 0xfe];

    #[tokio::test]
    async fn rfc4571_length_and_rtp_header_match_an_independent_byte_vector() {
        let mut source = Source {
            ssrc: 0x11223344,
            sequence: 0x1234,
            origin: 0x01020304,
            last_tick: None,
        };
        let packet = source.packet(0, SILENCE).unwrap();
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &packet).await.unwrap();
        // 15-byte RTP packet, V=2, M=1, PT=111, big-endian SSRC and clocks.
        assert_eq!(
            bytes,
            [
                0, 15, 0x80, 0xef, 0x12, 0x34, 1, 2, 3, 4, 0x11, 0x22, 0x33, 0x44, 0xf8, 0xff,
                0xfe,
            ]
        );
        let parsed = read_frame(&mut &bytes[1..], bytes[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(parsed, packet);
        check(&parsed, None).unwrap();
    }

    #[test]
    fn timestamp_uses_48khz_through_wrap_and_new_talkspurts() {
        let mut source = Source {
            ssrc: 42,
            sequence: u16::MAX,
            origin: u32::MAX - 959,
            last_tick: None,
        };
        let first = source.packet(0, SILENCE).unwrap();
        let second = source.packet(1, SILENCE).unwrap();
        assert_eq!(second.header.sequence_number, 0);
        assert_eq!(second.header.timestamp, 0);
        assert!(!second.header.marker);
        check(&second, Some(&first.header)).unwrap();
        let next = source.packet(6, SILENCE).unwrap();
        assert!(next.header.marker);
        assert_eq!(next.header.sequence_number, 1);
        assert_eq!(next.header.timestamp, 4800);
        check(&next, Some(&second.header)).unwrap();
        assert_eq!(check(&next, Some(&next.header)), Err(Error::Protocol));
        for field in 0..5 {
            let mut bad = next.clone();
            match field {
                0 => bad.header.ssrc += 1,
                1 => bad.header.timestamp = 320,
                2 => bad.header.marker = false,
                3 => bad.header.payload_type = 0,
                _ => bad.header.sequence_number += 1,
            }
            assert_eq!(check(&bad, Some(&second.header)), Err(Error::Protocol));
        }
    }

    #[tokio::test]
    async fn null_is_ignored_and_invalid_lengths_or_layouts_are_rejected() {
        assert!(read_frame(&mut &[0][..], 0).await.unwrap().is_none());
        for len in [1u16, 13, 269, u16::MAX] {
            let [high, low] = len.to_be_bytes();
            assert_eq!(
                read_frame(&mut &[low][..], high).await,
                Err(Error::Protocol)
            );
        }
        assert_eq!(
            read_frame(&mut &[15, 0x80][..], 0).await,
            Err(Error::Transport)
        );
        assert_eq!(read_frame(&mut &[][..], 0).await, Err(Error::Transport));
        for packet in [&[72u8][..], &[72 | 4, 1], &[72 | 1, 2], &[64, 1]] {
            assert_eq!(validate(packet), Err(Error::Protocol));
        }
    }
}
