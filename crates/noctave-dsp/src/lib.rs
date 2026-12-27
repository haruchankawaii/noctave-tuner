//! Small, platform-independent utilities for the audio worker.
//!
//! These functions allocate no memory. PCM samples use the usual full-scale
//! floating point convention, approximately `-1.0..=1.0`.

use std::f32::consts::PI;
mod quality;
mod resample;
pub use quality::{SignalDecision, SignalEnvelope, SignalQualityGate};
pub use resample::FirDecimator;

/// Root-mean-square amplitude. Empty input has zero energy; non-finite input
/// produces a non-finite result so a caller can reject a damaged audio frame.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let energy: f64 = samples.iter().map(|&value| f64::from(value).powi(2)).sum();
    (energy / samples.len() as f64).sqrt() as f32
}

/// RMS after removing the constant offset. A DC-only frame is silent.
pub fn ac_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mean = samples.iter().map(|&value| f64::from(value)).sum::<f64>() / samples.len() as f64;
    let energy: f64 = samples
        .iter()
        .map(|&value| (f64::from(value) - mean).powi(2))
        .sum();
    (energy / samples.len() as f64).sqrt() as f32
}

/// Remove DC from a whole analysis frame. Prefer this to a stateful filter when
/// processing overlapping frames, since refeeding samples into a stateful
/// filter would count them twice.
pub fn remove_dc(samples: &mut [f32]) {
    if samples.is_empty() {
        return;
    }
    let mean = samples.iter().map(|&value| f64::from(value)).sum::<f64>() / samples.len() as f64;
    for value in samples {
        *value = (f64::from(*value) - mean) as f32;
    }
}

/// A one-pole DC blocker for contiguous, non-overlapping audio samples.
///
/// `y[n] = x[n] - x[n-1] + r*y[n-1]`. A 5 Hz corner preserves low bass
/// fundamentals while removing microphone bias. Reset when a stream restarts.
#[derive(Debug, Clone)]
pub struct DcBlocker {
    coefficient: f32,
    previous_input: f32,
    previous_output: f32,
}

impl DcBlocker {
    pub fn new(sample_rate: u32, cutoff_hz: f32) -> Self {
        let sample_rate = sample_rate.max(1) as f32;
        let cutoff_hz = if cutoff_hz.is_finite() {
            cutoff_hz.clamp(0.0, sample_rate * 0.25)
        } else {
            5.0
        };
        Self {
            coefficient: (-2.0 * PI * cutoff_hz / sample_rate).exp(),
            previous_input: 0.0,
            previous_output: 0.0,
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        if !input.is_finite() {
            self.reset();
            return 0.0;
        }
        let output = input - self.previous_input + self.coefficient * self.previous_output;
        self.previous_input = input;
        self.previous_output = output;
        output
    }

    pub fn process_in_place(&mut self, samples: &mut [f32]) {
        for value in samples {
            *value = self.process(*value);
        }
    }

    pub fn reset(&mut self) {
        self.previous_input = 0.0;
        self.previous_output = 0.0;
    }
}

/// Apply a Hann window in place. Pitch detection need not use this: a window
/// changes sample pairs in YIN and can lower confidence for low notes.
pub fn hann_window(samples: &mut [f32]) {
    let last = samples.len().saturating_sub(1);
    if last == 0 {
        return;
    }
    for (index, value) in samples.iter_mut().enumerate() {
        *value *= 0.5 - 0.5 * (2.0 * PI * index as f32 / last as f32).cos();
    }
}

/// Five-reading rolling median followed by velocity-adaptive exponential
/// smoothing in logarithmic frequency space. At 60 Hz updates, a 5-frame median
/// (83 ms) eliminates harmonic/beat blips while velocity-adaptive EMA tracks
/// rapid peg turns immediately and holds steady without jitter on sustained notes.
#[derive(Debug, Clone)]
pub struct FrequencySmoother {
    values: [f32; 5],
    length: usize,
    next: usize,
    alpha: f32,
    smoothed_log: Option<f32>,
}

impl FrequencySmoother {
    /// `alpha` is the moderate-motion fraction of each new median reading (`0..=1`).
    pub fn new(alpha: f32) -> Self {
        Self {
            values: [0.0; 5],
            length: 0,
            next: 0,
            alpha: if alpha.is_finite() {
                alpha.clamp(0.0, 1.0)
            } else {
                0.24
            },
            smoothed_log: None,
        }
    }

    /// Invalid values are rejected and do not alter the smoothing history.
    pub fn update(&mut self, frequency_hz: f32) -> Option<f32> {
        if !frequency_hz.is_finite() || frequency_hz <= 0.0 {
            return None;
        }
        self.values[self.next] = frequency_hz.log2();
        self.next = (self.next + 1) % self.values.len();
        self.length = (self.length + 1).min(self.values.len());
        let mut sorted = self.values;
        sorted[..self.length].sort_unstable_by(f32::total_cmp);
        let median = if self.length.is_multiple_of(2) {
            (sorted[self.length / 2 - 1] + sorted[self.length / 2]) * 0.5
        } else {
            sorted[self.length / 2]
        };
        let log_frequency = match self.smoothed_log {
            Some(previous) => {
                let delta_cents = ((median - previous) * 1200.0).abs();
                if delta_cents >= 35.0 {
                    // Jump immediately to a new note or rapid large shift.
                    median
                } else {
                    // Fast when actively turning a tuning peg; calm and
                    // rock-steady when letting a string sustain near pitch.
                    let adaptive_alpha = if delta_cents >= 10.0 {
                        self.alpha.max(0.48)
                    } else if delta_cents >= 3.0 {
                        self.alpha.clamp(0.18, 0.30)
                    } else {
                        self.alpha.min(0.12)
                    };
                    previous + adaptive_alpha * (median - previous)
                }
            }
            None => median,
        };
        self.smoothed_log = Some(log_frequency);
        Some(log_frequency.exp2())
    }

    pub fn reset(&mut self) {
        self.length = 0;
        self.next = 0;
        self.smoothed_log = None;
    }
}

impl Default for FrequencySmoother {
    fn default() -> Self {
        Self::new(0.24)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_offset_does_not_count_as_a_signal() {
        assert_eq!(ac_rms(&[0.4; 128]), 0.0);
        assert!((rms(&[0.5, -0.5]) - 0.5).abs() < 1e-6);
        let mut samples = [1.0, 2.0, 3.0];
        remove_dc(&mut samples);
        assert_eq!(samples, [-1.0, 0.0, 1.0]);
    }

    #[test]
    fn blocker_removes_dc_and_recovers_after_invalid_sample() {
        let mut blocker = DcBlocker::new(48_000, 5.0);
        let mut last = 1.0;
        for _ in 0..48_000 {
            last = blocker.process(0.4);
        }
        assert!(last.abs() < 1e-5);
        assert_eq!(blocker.process(f32::NAN), 0.0);
        assert!(blocker.process(0.25).is_finite());
    }

    #[test]
    fn hann_has_zero_endpoints_and_preserves_middle() {
        let mut samples = [1.0; 5];
        hann_window(&mut samples);
        assert!(samples[0].abs() < 1e-6);
        assert!(samples[4].abs() < 1e-6);
        assert!((samples[2] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn smoother_rejects_octave_glitch_and_tracks_real_change() {
        let mut smoother = FrequencySmoother::default();
        for _ in 0..5 {
            smoother.update(110.0);
        }
        let after_glitch = smoother.update(220.0).unwrap();
        assert!((after_glitch - 110.0).abs() < 0.01);
        assert_eq!(smoother.update(f32::NAN), None);
        for _ in 0..4 {
            smoother.update(220.0);
        }
        assert!((smoother.update(220.0).unwrap() - 220.0).abs() < 0.01);
        smoother.reset();
        assert!((smoother.update(440.0).unwrap() - 440.0).abs() < 0.01);
    }
}
