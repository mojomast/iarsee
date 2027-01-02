//! Constant-space timing for one synthetic sequence. Start a fresh tracker
//! for each session or sequence reset. Sequence numbers never wrap.

/// Timestamps are monotonic microseconds. The two clocks may have different
/// origins; only differences within each clock are compared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub sequence: u64,
    pub sent_us: u64,
    pub arrived_us: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Accepted,
    Duplicate,
    OutOfOrder,
    ClockRegression,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Metrics {
    pub accepted: u64,
    pub dropped: u64,
    /// Sequence numbers skipped between accepted samples. Late arrivals
    /// are dropped and do not reverse this count.
    pub skipped: u64,
    /// Mean absolute difference between arrival and send intervals,
    /// rounded down. Both jitter metrics are zero until the second sample.
    pub mean_jitter_us: u64,
    pub peak_jitter_us: u64,
}

#[derive(Default)]
pub struct PacketTiming {
    last: Option<Sample>,
    intervals: u64,
    total_jitter_us: u128,
    metrics: Metrics,
}

impl PacketTiming {
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// Only the most recent accepted sequence can be identified as a
    /// duplicate. All lower numbers count as out of order. Counts saturate.
    pub fn observe(&mut self, sample: Sample) -> Outcome {
        if let Some(last) = self.last {
            let rejection = if sample.sequence == last.sequence {
                Some(Outcome::Duplicate)
            } else if sample.sequence < last.sequence {
                Some(Outcome::OutOfOrder)
            } else if sample.sent_us < last.sent_us || sample.arrived_us < last.arrived_us {
                Some(Outcome::ClockRegression)
            } else {
                None
            };
            if let Some(reason) = rejection {
                self.metrics.dropped = self.metrics.dropped.saturating_add(1);
                return reason;
            }

            let sent = sample.sent_us - last.sent_us;
            let arrived = sample.arrived_us - last.arrived_us;
            let jitter = arrived.abs_diff(sent);
            // Strict sequence growth bounds intervals and cumulative gaps
            // by u64::MAX. Even that many u64 jitter values fit in u128.
            self.intervals += 1;
            self.metrics.skipped += sample.sequence - last.sequence - 1;
            self.total_jitter_us += u128::from(jitter);
            self.metrics.mean_jitter_us =
                (self.total_jitter_us / u128::from(self.intervals)) as u64;
            self.metrics.peak_jitter_us = self.metrics.peak_jitter_us.max(jitter);
        }
        self.last = Some(sample);
        self.metrics.accepted = self.metrics.accepted.saturating_add(1);
        Outcome::Accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(sequence: u64, sent_us: u64, arrived_us: u64) -> Sample {
        Sample {
            sequence,
            sent_us,
            arrived_us,
        }
    }

    #[test]
    fn clock_offsets_and_sequence_gaps_do_not_add_jitter() {
        let mut timing = PacketTiming::default();
        for fact in [
            sample(7, 1000, 10),
            sample(10, 1060, 70),
            sample(11, 1080, 96),
            sample(12, 1100, 112),
        ] {
            assert_eq!(timing.observe(fact), Outcome::Accepted);
        }
        assert_eq!(
            timing.metrics(),
            Metrics {
                accepted: 4,
                dropped: 0,
                skipped: 2,
                mean_jitter_us: 3,
                peak_jitter_us: 6,
            }
        );
    }

    #[test]
    fn rejected_samples_leave_the_baseline_intact() {
        let mut timing = PacketTiming::default();
        timing.observe(sample(2, 10, 30));
        assert_eq!(timing.observe(sample(2, 99, 99)), Outcome::Duplicate);
        assert_eq!(timing.observe(sample(1, 11, 31)), Outcome::OutOfOrder);
        assert_eq!(timing.observe(sample(3, 9, 40)), Outcome::ClockRegression);
        assert_eq!(timing.observe(sample(3, 20, 29)), Outcome::ClockRegression);
        assert_eq!(timing.observe(sample(3, 20, 40)), Outcome::Accepted);
        assert_eq!(
            timing.metrics(),
            Metrics {
                accepted: 2,
                dropped: 4,
                ..Metrics::default()
            }
        );
    }

    #[test]
    fn full_width_gaps_and_jitter_do_not_wrap() {
        let mut timing = PacketTiming::default();
        let max = u64::MAX;
        timing.observe(sample(0, 0, 0));
        timing.observe(sample(max - 1, max, 0));
        timing.observe(sample(max, max, max));
        assert_eq!(timing.observe(sample(0, 0, 0)), Outcome::OutOfOrder);
        let metrics = timing.metrics();
        assert_eq!(metrics.skipped, max - 2);
        assert_eq!(metrics.mean_jitter_us, max);
        assert_eq!(metrics.peak_jitter_us, max);
    }

    #[test]
    fn counters_saturate_at_the_last_sequence() {
        let max = u64::MAX;
        let mut timing = PacketTiming {
            last: Some(sample(max - 1, 0, 0)),
            intervals: max - 1,
            metrics: Metrics {
                accepted: max,
                dropped: max,
                ..Metrics::default()
            },
            ..PacketTiming::default()
        };
        assert_eq!(timing.observe(sample(max, 0, 0)), Outcome::Accepted);
        assert_eq!(timing.observe(sample(max, 0, 0)), Outcome::Duplicate);
        assert_eq!(timing.metrics().accepted, max);
        assert_eq!(timing.metrics().dropped, max);
    }
}
