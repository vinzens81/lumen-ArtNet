use std::collections::VecDeque;

use crate::time::Instant;

const MIN_BPM: f64 = 40.0;
const MAX_BPM: f64 = 300.0;
/// Taps older than this are forgotten, so a pause and resume does not distort the average.
const TAP_WINDOW_MS: i64 = 2000;
const MAX_TAPS: usize = 8;

/// The tempo of party mode: BPM set by tapping or entering a value, and the origin of the beat cycle for the UI to
/// animate a beat indicator on.
///
/// The beat phase is computed on the client from [`bpm`](Self::bpm) and [`origin_millis`](Self::origin_millis): the
/// phase is `((now - origin) / (60 / bpm)) % 1`, so the indicator advances smoothly without per-tick messages.
#[derive(Debug, Clone)]
pub struct BeatClock {
    bpm: f64,
    origin: Option<Instant>,
    taps: VecDeque<Instant>,
}

impl Default for BeatClock {
    fn default() -> Self {
        Self { bpm: Self::DEFAULT_BPM, origin: None, taps: VecDeque::new() }
    }
}

impl BeatClock {
    pub const DEFAULT_BPM: f64 = 120.0;

    /// The tempo in beats per minute.
    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    /// Sets the tempo directly, clearing any tap history.
    pub fn set_bpm(&mut self, value: f64) {
        self.bpm = value.clamp(MIN_BPM, MAX_BPM);
        self.taps.clear();
    }

    /// Taps the tempo. Two or more taps within the window set the BPM from their average interval; the beat origin
    /// is the last tap so the phase starts fresh.
    pub fn tap(&mut self, now: Instant) {
        let window_start = now.millis() - TAP_WINDOW_MS;
        self.taps.retain(|t| t.millis() >= window_start);
        self.taps.push_back(now);
        while self.taps.len() > MAX_TAPS + 1 {
            self.taps.pop_front();
        }
        if self.taps.len() >= 2 {
            let total: i64 = self.taps.iter().zip(self.taps.iter().skip(1)).map(|(a, b)| b.millis() - a.millis()).sum();
            let average = total as f64 / (self.taps.len() - 1) as f64;
            if average > 0.0 {
                self.bpm = (60_000.0 / average).clamp(MIN_BPM, MAX_BPM);
            }
        }
        self.origin = Some(now);
    }

    /// Epoch milliseconds of the last beat, or -1 if no tempo has been tapped.
    pub fn origin_millis(&self) -> i64 {
        self.origin.map_or(-1, Instant::millis)
    }

    /// Resets to the default tempo and clears the tap history.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_set_the_tempo() {
        let mut beat = BeatClock::default();
        for ms in [0, 500, 1000, 1500] {
            beat.tap(Instant::from_millis(ms));
        }
        assert_eq!(beat.bpm(), 120.0);
        beat.tap(Instant::from_millis(10_000));
        assert_eq!(beat.bpm(), 120.0);
        beat.tap(Instant::from_millis(10_400));
        assert_eq!(beat.bpm(), 150.0);
        assert_eq!(beat.origin_millis(), 10_400);
    }
}
