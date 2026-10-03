//! Monophonic YIN pitch detection, independent of instruments and platforms.
//!
//! Run the detector on an audio worker, never in the microphone callback or UI
//! thread. It reuses its analysis buffers after the first frame. A frame must
//! contain at least two periods of the desired lowest note (around 67 ms for
//! 30 Hz); 4096 or 8192 samples at 48 kHz are useful guitar/bass starting points.

use noctave_dsp::{ac_rms, remove_dc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PitchEstimate {
    pub frequency_hz: f32,
    /// Periodicity confidence in `0.0..=1.0`, not a statistical probability.
    pub confidence: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PitchState {
    NoSignal,
    TooNoisy,
    Unstable,
    Detected(PitchEstimate),
}

pub trait PitchDetector {
    fn detect(&mut self, samples: &[f32], sample_rate: u32) -> PitchState;
}

/// YIN's difference function, cumulative normalization and parabolic lag
/// interpolation. Stronger periodicity at an integer multiple of a candidate
/// period can correct an octave error caused by a dominant second harmonic.
#[derive(Debug, Clone)]
pub struct YinDetector {
    min_hz: f32,
    max_hz: f32,
    silence_threshold: f32,
    confidence_threshold: f32,
    samples: Vec<f32>,
    difference: Vec<f32>,
    raw_difference: Vec<f32>,
}

impl YinDetector {
    /// Invalid bounds fall back to 30–1400 Hz. Configuration is deliberately
    /// infallible so a damaged saved profile cannot crash audio processing.
    pub fn new(min_hz: f32, max_hz: f32) -> Self {
        let (min_hz, max_hz) = if min_hz.is_finite()
            && max_hz.is_finite()
            && min_hz >= 10.0
            && max_hz > min_hz
            && max_hz <= 20_000.0
        {
            (min_hz, max_hz)
        } else {
            (30.0, 1400.0)
        };
        Self {
            min_hz,
            max_hz,
            silence_threshold: 0.002,
            confidence_threshold: 0.85,
            samples: Vec::new(),
            difference: Vec::new(),
            raw_difference: Vec::new(),
        }
    }

    /// Set the noise gate in full-scale PCM amplitude. The default 0.002 is
    /// about -54 dBFS. This does not estimate environmental noise by itself.
    pub fn set_silence_threshold(&mut self, threshold: f32) {
        if threshold.is_finite() && threshold >= 0.0 {
            self.silence_threshold = threshold;
        }
    }

    /// Confidence needed to report a pitch; lower confidence yields a friendly
    /// noisy/unstable state instead of a false confident note.
    pub fn set_confidence_threshold(&mut self, threshold: f32) {
        if threshold.is_finite() {
            self.confidence_threshold = threshold.clamp(0.70, 0.99);
        }
    }

    /// Drop old contents while preserving buffer capacity for a restarted
    /// stream. Analysis itself has no hidden pitch history.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.difference.clear();
        self.raw_difference.clear();
    }

    /// Inherent convenience method; also available via [`PitchDetector`].
    pub fn detect(&mut self, samples: &[f32], sample_rate: u32) -> PitchState {
        if samples.is_empty() {
            return PitchState::NoSignal;
        }
        if !(4_000..=384_000).contains(&sample_rate) || samples.len() < 16 {
            return PitchState::Unstable;
        }

        // Bound both processing time and memory even if a caller passes a whole
        // recording. Four periods of the lowest configured note are sufficient.
        let maximum_frame = ((sample_rate as f32 / self.min_hz).ceil() as usize * 4).max(64);
        let input = &samples[samples.len().saturating_sub(maximum_frame)..];
        if input.iter().any(|value| !value.is_finite()) {
            return PitchState::Unstable;
        }
        let signal_rms = ac_rms(input);
        if !signal_rms.is_finite() {
            return PitchState::Unstable;
        }
        if signal_rms <= self.silence_threshold {
            return PitchState::NoSignal;
        }

        self.samples.clear();
        self.samples.extend_from_slice(input);
        remove_dc(&mut self.samples);
        // Normalize to avoid tiny-signal underflow and large-PCM overflow. RMS
        // gating happens before normalization, so noise is never amplified past
        // the gate merely because the mathematical difference is scale-free.
        let peak = self
            .samples
            .iter()
            .map(|value| value.abs())
            .fold(0.0, f32::max);
        if !peak.is_finite() || peak <= 0.0 {
            return PitchState::Unstable;
        }
        for sample in &mut self.samples {
            *sample /= peak;
        }

        let wanted_lag = (sample_rate as f32 / self.min_hz).ceil() as usize + 1;
        let maximum_lag = wanted_lag.min((self.samples.len() - 1) / 2);
        if maximum_lag < 3 {
            return PitchState::Unstable;
        }
        // Equal integration length at each lag matters: summing fewer samples
        // at larger lags would create a downward bias toward lower frequencies.
        let integration_length = self.samples.len() - maximum_lag;
        self.difference.resize(maximum_lag + 1, 0.0);
        self.raw_difference.resize(maximum_lag + 1, 0.0);
        self.difference[0] = 1.0;
        self.raw_difference[0] = 0.0;
        let mut accumulated = 0.0_f64;
        for lag in 1..=maximum_lag {
            let energy: f64 = self.samples[..integration_length]
                .iter()
                .zip(&self.samples[lag..lag + integration_length])
                .map(|(&left, &right)| {
                    let difference = f64::from(left) - f64::from(right);
                    difference * difference
                })
                .sum();
            accumulated += energy;
            self.raw_difference[lag] = energy as f32;
            self.difference[lag] = if accumulated > f64::EPSILON {
                (energy * lag as f64 / accumulated) as f32
            } else {
                1.0
            };
        }

        // Search from the first usable lag, including periods above the maximum
        // configured frequency. Otherwise an out-of-range high tone can be
        // incorrectly accepted at its octave-down/subharmonic period.
        let threshold = 1.0 - self.confidence_threshold;
        let mut candidate = None;
        let mut lag = 2;
        while lag < maximum_lag {
            if self.difference[lag] < threshold {
                while lag + 1 < maximum_lag && self.difference[lag + 1] < self.difference[lag] {
                    lag += 1;
                }
                candidate = Some(lag);
                break;
            }
            lag += 1;
        }
        let Some(mut candidate) = candidate else {
            let best = self.difference[2..]
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min);
            return if best < 0.35 {
                PitchState::Unstable
            } else {
                PitchState::TooNoisy
            };
        };

        let mut candidate_depth = interpolated_depth(&self.difference, candidate);
        // A legitimate first minimum should stay selected for a clean sine.
        // A substantially deeper multiple is evidence for a weak fundamental.
        // Compare interpolated depths so sample-grid error alone cannot create
        // a spurious octave correction at high frequencies.
        let initial_candidate = candidate;
        for multiple in 2..=4 {
            let expected = initial_candidate * multiple;
            if expected + 1 >= maximum_lag {
                break;
            }
            let radius = multiple + 1;
            let start = expected.saturating_sub(radius).max(2);
            let end = (expected + radius).min(maximum_lag - 1);
            let best = (start..=end)
                .min_by(|&left, &right| self.difference[left].total_cmp(&self.difference[right]))
                .unwrap_or(expected);
            let depth = interpolated_depth(&self.difference, best);
            if depth < candidate_depth * 0.3 && candidate_depth - depth > 0.01 {
                candidate = best;
                candidate_depth = depth;
            }
        }

        // Normalization is necessary to select a reliable period, but distorts
        // the parabola at short lags. Refine using the original difference
        // function to retain cents accuracy for high notes at 16 kHz.
        let refined_lag = interpolated_lag(&self.raw_difference, candidate);
        let frequency_hz = sample_rate as f32 / refined_lag;
        let confidence = (1.0 - candidate_depth).clamp(0.0, 1.0);
        if !frequency_hz.is_finite() || !confidence.is_finite() {
            return PitchState::Unstable;
        }
        // Interpolation can land just beyond an inclusive profile boundary.
        // Allow two cents of numerical tolerance without clamping the measured
        // value, which would incorrectly imply a perfectly tuned boundary note.
        let boundary_tolerance = (2.0_f32 / 1200.0).exp2();
        if frequency_hz < self.min_hz / boundary_tolerance
            || frequency_hz > self.max_hz * boundary_tolerance
        {
            return PitchState::Unstable;
        }
        PitchState::Detected(PitchEstimate {
            frequency_hz,
            confidence,
        })
    }
}

impl Default for YinDetector {
    fn default() -> Self {
        Self::new(30.0, 1400.0)
    }
}

impl PitchDetector for YinDetector {
    fn detect(&mut self, samples: &[f32], sample_rate: u32) -> PitchState {
        YinDetector::detect(self, samples, sample_rate)
    }
}

fn interpolated_lag(difference: &[f32], lag: usize) -> f32 {
    if lag == 0 || lag + 1 >= difference.len() {
        return lag as f32;
    }
    let left = difference[lag - 1];
    let middle = difference[lag];
    let right = difference[lag + 1];
    let denominator = left - 2.0 * middle + right;
    if denominator.abs() < f32::EPSILON {
        return lag as f32;
    }
    lag as f32 + ((left - right) / (2.0 * denominator)).clamp(-1.0, 1.0)
}

fn interpolated_depth(difference: &[f32], lag: usize) -> f32 {
    if lag == 0 || lag + 1 >= difference.len() {
        return difference[lag];
    }
    let left = difference[lag - 1];
    let middle = difference[lag];
    let right = difference[lag + 1];
    let curvature = left - 2.0 * middle + right;
    if curvature <= f32::EPSILON {
        return middle;
    }
    (middle - (left - right).powi(2) / (8.0 * curvature)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_allocated_analysis_buffers() {
        let signal: Vec<f32> = (0..4096)
            .map(|index| (index as f32 * std::f32::consts::TAU * 110.0 / 48_000.0).sin())
            .collect();
        let mut detector = YinDetector::default();
        assert!(matches!(
            detector.detect(&signal, 48_000),
            PitchState::Detected(_)
        ));
        let sample_pointer = detector.samples.as_ptr();
        let difference_pointer = detector.difference.as_ptr();
        let raw_difference_pointer = detector.raw_difference.as_ptr();
        for _ in 0..3 {
            assert!(matches!(
                detector.detect(&signal, 48_000),
                PitchState::Detected(_)
            ));
            assert_eq!(detector.samples.as_ptr(), sample_pointer);
            assert_eq!(detector.difference.as_ptr(), difference_pointer);
            assert_eq!(detector.raw_difference.as_ptr(), raw_difference_pointer);
        }
    }
}
