//! Synthetic mono signed 16-bit PCM. Activity measures amplitude only;
//! it neither identifies speech nor grants permission to transmit.

use crate::Error;

/// Frame bounds span 10 ms at 8 kHz through 60 ms at 48 kHz.
pub const MIN_SAMPLES: usize = 80;
pub const MAX_SAMPLES: usize = 2_880;
pub const FULL_SCALE: u16 = i16::MIN.unsigned_abs();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Levels {
    /// Root mean square in PCM magnitude units, rounded down.
    pub rms: u16,
    pub peak: u16,
    /// Number of samples at either signed endpoint.
    pub clipped: usize,
}

pub fn measure(frame: &[i16]) -> Result<Levels, Error> {
    if !(MIN_SAMPLES..=MAX_SAMPLES).contains(&frame.len()) {
        return Err(Error::Invalid);
    }

    let mut peak = 0;
    let mut clipped = 0;
    // At most MAX_SAMPLES * 2^30, well within u64.
    let mut energy = 0_u64;
    for &sample in frame {
        let magnitude = sample.unsigned_abs();
        peak = peak.max(magnitude);
        energy += u64::from(magnitude).pow(2);
        if matches!(sample, i16::MIN | i16::MAX) {
            clipped += 1;
        }
    }
    Ok(Levels {
        rms: (energy / frame.len() as u64).isqrt() as u16,
        peak,
        clipped,
    })
}

/// Starts closed. RMS at or above `open_at` opens the gate; RMS at or
/// below `close_at` closes it. Intermediate frames preserve the state.
pub struct LevelGate {
    open_at: u16,
    close_at: u16,
    active: bool,
}

impl LevelGate {
    pub fn new(open_at: u16, close_at: u16) -> Result<Self, Error> {
        if open_at > FULL_SCALE || close_at >= open_at {
            return Err(Error::Invalid);
        }
        Ok(Self {
            open_at,
            close_at,
            active: false,
        })
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// Invalid frames clear activity so a previous high level cannot linger.
    pub fn update(&mut self, frame: &[i16]) -> Result<Levels, Error> {
        let levels = measure(frame).inspect_err(|_| self.active = false)?;
        self.active = if self.active {
            levels.rms > self.close_at
        } else {
            levels.rms >= self.open_at
        };
        Ok(levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_closes_even_at_zero_release_threshold() {
        let mut gate = LevelGate::new(1, 0).unwrap();
        gate.update(&[1; MIN_SAMPLES]).unwrap();
        assert!(gate.active());
        assert_eq!(
            gate.update(&[0; MIN_SAMPLES]),
            Ok(Levels {
                rms: 0,
                peak: 0,
                clipped: 0,
            })
        );
        assert!(!gate.active());
    }

    #[test]
    fn both_rails_count_and_negative_full_scale_does_not_overflow() {
        assert_eq!(
            measure(&[i16::MIN; MAX_SAMPLES]),
            Ok(Levels {
                rms: FULL_SCALE,
                peak: FULL_SCALE,
                clipped: MAX_SAMPLES,
            })
        );
        let mut frame = [0; MIN_SAMPLES];
        frame[..4].copy_from_slice(&[i16::MAX, i16::MIN, i16::MAX - 1, i16::MIN + 1]);
        assert_eq!(measure(&frame).unwrap().clipped, 2);
    }

    #[test]
    fn isolated_peak_does_not_override_rms_hysteresis() {
        let mut gate = LevelGate::new(100, 50).unwrap();
        let mut frame = [0; 100];
        frame[0] = -750;
        let levels = gate.update(&frame).unwrap();
        assert_eq!((levels.rms, levels.peak), (75, 750));
        assert!(!gate.active());
        for (sample, active) in [(100, true), (-75, true), (50, false), (99, false)] {
            gate.update(&[sample; MIN_SAMPLES]).unwrap();
            assert_eq!(gate.active(), active);
        }
    }

    #[test]
    fn empty_short_and_oversized_frames_clear_activity() {
        let mut gate = LevelGate::new(10, 5).unwrap();
        let frame = [12; MAX_SAMPLES + 1];
        for len in [0, MIN_SAMPLES - 1, MAX_SAMPLES + 1] {
            gate.update(&frame[..MIN_SAMPLES]).unwrap();
            assert!(gate.active());
            assert_eq!(gate.update(&frame[..len]), Err(Error::Invalid));
            assert!(!gate.active());
        }
    }

    #[test]
    fn thresholds_must_be_ordered_and_reachable() {
        for (open, close) in [(0, 0), (10, 10), (9, 10), (FULL_SCALE + 1, 0)] {
            assert!(matches!(LevelGate::new(open, close), Err(Error::Invalid)));
        }
        let mut gate = LevelGate::new(FULL_SCALE, FULL_SCALE - 1).unwrap();
        gate.update(&[i16::MIN; MIN_SAMPLES]).unwrap();
        assert!(gate.active());
        gate.update(&[i16::MAX; MIN_SAMPLES]).unwrap();
        assert!(!gate.active());
    }
}
