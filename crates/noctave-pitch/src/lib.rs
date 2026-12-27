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
    prefix_energy: Vec<f64>,
    fft_re: Vec<f64>,
    fft_im: Vec<f64>,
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
            prefix_energy: Vec::new(),
            fft_re: Vec::new(),
            fft_im: Vec::new(),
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
        self.prefix_energy.clear();
        self.fft_re.clear();
        self.fft_im.clear();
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
        if maximum_lag.saturating_mul(integration_length) <= 8_192 {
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
        } else {
            // Exact O(N log N) YIN difference function via FFT cross-correlation:
            // d(lag) = E_0 + E_lag - 2 * sum_{j=0}^{W-1} x[j] * x[j + lag].
            // Packing a = x[..W] into real and b = x[..N] into imaginary computes
            // both transforms in a single forward FFT with zero circular wrap
            // because (W - 1) + maximum_lag = N - 1 < fft_len.
            let n = self.samples.len();
            self.prefix_energy.resize(n + 1, 0.0);
            self.prefix_energy[0] = 0.0;
            for (index, &sample) in self.samples.iter().enumerate() {
                let value = f64::from(sample);
                self.prefix_energy[index + 1] = self.prefix_energy[index] + value * value;
            }
            let e0 = self.prefix_energy[integration_length];

            let fft_len = n.next_power_of_two();
            self.fft_re.resize(fft_len, 0.0);
            self.fft_im.resize(fft_len, 0.0);
            self.fft_re.fill(0.0);
            self.fft_im.fill(0.0);
            for index in 0..integration_length {
                self.fft_re[index] = f64::from(self.samples[index]);
            }
            for index in 0..n {
                self.fft_im[index] = f64::from(self.samples[index]);
            }
            fft_in_place(&mut self.fft_re, &mut self.fft_im, false);

            // Unpack A = FFT(a), B = FFT(b) and store conj(A) * B in place.
            self.fft_re[0] *= self.fft_im[0];
            self.fft_im[0] = 0.0;
            let half = fft_len / 2;
            if half > 0 {
                self.fft_re[half] *= self.fft_im[half];
                self.fft_im[half] = 0.0;
            }
            for k in 1..half {
                let mirror = fft_len - k;
                let (rk, ik) = (self.fft_re[k], self.fft_im[k]);
                let (rm, im) = (self.fft_re[mirror], self.fft_im[mirror]);
                let ar = 0.5 * (rk + rm);
                let ai = 0.5 * (ik - im);
                let br = 0.5 * (ik + im);
                let bi = 0.5 * (rm - rk);
                let cr = ar * br + ai * bi;
                let ci = ar * bi - ai * br;
                self.fft_re[k] = cr;
                self.fft_im[k] = ci;
                self.fft_re[mirror] = cr;
                self.fft_im[mirror] = -ci;
            }
            fft_in_place(&mut self.fft_re, &mut self.fft_im, true);

            for lag in 1..=maximum_lag {
                let shifted_energy =
                    self.prefix_energy[lag + integration_length] - self.prefix_energy[lag];
                let energy = (e0 + shifted_energy - 2.0 * self.fft_re[lag]).max(0.0);
                accumulated += energy;
                self.raw_difference[lag] = energy as f32;
                self.difference[lag] = if accumulated > f64::EPSILON {
                    (energy * lag as f64 / accumulated) as f32
                } else {
                    1.0
                };
            }
        }

        // Search from the first usable lag, including periods above the maximum
        // configured frequency, so out-of-range high tones cannot alias to a
        // subharmonic. Pass 1 takes the first genuine deep dip (<= 0.12) using
        // parabolic interpolated depth so sub-sample grid error on high strings
        // (e.g. E4 at 16 kHz) never walks past 1x onto the 2x subharmonic.
        // Pass 2 falls back to an adaptive bar near the global minimum so
        // shallow inharmonic partials (0.13..0.20) cannot hijack the true pitch.
        let threshold = 1.0 - self.confidence_threshold;
        let strict_bar = threshold.min(0.15);
        let mut candidate = None;
        let mut lag = 2;
        while lag < maximum_lag {
            if self.difference[lag] <= self.difference[lag - 1]
                && self.difference[lag] <= self.difference[lag + 1]
                && interpolated_depth(&self.difference, lag) <= strict_bar
            {
                candidate = Some(lag);
                break;
            }
            lag += 1;
        }
        if candidate.is_none() {
            let mut global_min = f32::INFINITY;
            for l in 2..maximum_lag {
                if self.difference[l] <= self.difference[l - 1]
                    && self.difference[l] <= self.difference[l + 1]
                {
                    let d = interpolated_depth(&self.difference, l);
                    if d < global_min {
                        global_min = d;
                    }
                }
            }
            if global_min >= threshold {
                let best = self.difference[2..maximum_lag]
                    .iter()
                    .copied()
                    .fold(f32::INFINITY, f32::min);
                return if best < 0.35 {
                    PitchState::Unstable
                } else {
                    PitchState::TooNoisy
                };
            }
            let adaptive_bar = (global_min * 1.45).max(global_min + 0.035).min(threshold);
            let mut l = 2;
            while l < maximum_lag {
                if self.difference[l] <= self.difference[l - 1]
                    && self.difference[l] <= self.difference[l + 1]
                    && interpolated_depth(&self.difference, l) <= adaptive_bar
                {
                    candidate = Some(l);
                    break;
                }
                l += 1;
            }
        }
        let Some(mut candidate) = candidate else {
            return PitchState::Unstable;
        };

        let mut candidate_depth = interpolated_depth(&self.difference, candidate);
        let mut candidate_raw_depth = interpolated_depth(&self.raw_difference, candidate);
        // Subharmonic guard: if Pass 1 walked past a 1x dip on a noisy pick
        // attack and landed on 2x (e.g. high-E attack body thump at E3 = D3 +200c),
        // promote back to the half-lag fundamental when confident, or reject
        // the ambiguous transient as Unstable rather than emitting an octave-down error.
        if candidate >= 6 {
            let half = candidate / 2;
            let start = half.saturating_sub(1).max(2);
            let end = (half + 1).min(maximum_lag - 1);
            let best_half = (start..=end)
                .min_by(|&a, &b| self.difference[a].total_cmp(&self.difference[b]))
                .unwrap_or(half);
            if self.difference[best_half] <= self.difference[best_half - 1]
                && self.difference[best_half] <= self.difference[best_half + 1]
            {
                let half_depth = interpolated_depth(&self.difference, best_half);
                let half_bar = (candidate_depth * 1.65).max(candidate_depth + 0.04);
                if half_depth <= half_bar && half_depth < 0.28 {
                    if half_depth <= threshold {
                        candidate = best_half;
                        candidate_depth = half_depth;
                        candidate_raw_depth = interpolated_depth(&self.raw_difference, best_half);
                    } else {
                        return PitchState::Unstable;
                    }
                }
            }
        }
        // A legitimate first minimum should stay selected for a clean sine.
        // A substantially deeper multiple is evidence for a weak fundamental.
        // Compare interpolated depths so sample-grid error alone cannot create
        // a spurious octave correction at high frequencies.
        let initial_candidate = candidate;
        // Short periods have greater interpolation error and inharmonicity on
        // unwound steel strings (e.g. high E4). Require a strong true-fundamental
        // depth reduction (< 0.30x) so weak-fundamental low-E recovers cleanly
        // without pulling a true high-E down an octave to E3 (D3 +200c).
        let minimum_improvement = 0.002 + 0.012 * (24.0 / initial_candidate as f32).powi(2);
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
            let raw_depth = interpolated_depth(&self.raw_difference, best);
            if depth < candidate_depth * 0.20
                && candidate_depth - depth > minimum_improvement
                && raw_depth < candidate_raw_depth * 0.20
            {
                candidate = best;
                candidate_depth = depth;
                candidate_raw_depth = raw_depth;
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

fn fft_in_place(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = sign * std::f64::consts::TAU / len as f64;
        let (w_sin, w_cos) = angle.sin_cos();
        for start in (0..n).step_by(len) {
            let (mut wr, mut wi) = (1.0_f64, 0.0_f64);
            for k in 0..half {
                let u = start + k;
                let v = u + half;
                let vr = re[v] * wr - im[v] * wi;
                let vi = re[v] * wi + im[v] * wr;
                re[v] = re[u] - vr;
                im[v] = im[u] - vi;
                re[u] += vr;
                im[u] += vi;
                let next_wr = wr * w_cos - wi * w_sin;
                wi = wr * w_sin + wi * w_cos;
                wr = next_wr;
            }
        }
        len <<= 1;
    }
    if inverse {
        let scale = 1.0 / n as f64;
        for (r, i) in re.iter_mut().zip(im.iter_mut()) {
            *r *= scale;
            *i *= scale;
        }
    }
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
        let fft_re_pointer = detector.fft_re.as_ptr();
        let fft_im_pointer = detector.fft_im.as_ptr();
        for _ in 0..3 {
            assert!(matches!(
                detector.detect(&signal, 48_000),
                PitchState::Detected(_)
            ));
            assert_eq!(detector.samples.as_ptr(), sample_pointer);
            assert_eq!(detector.difference.as_ptr(), difference_pointer);
            assert_eq!(detector.raw_difference.as_ptr(), raw_difference_pointer);
            assert_eq!(detector.fft_re.as_ptr(), fft_re_pointer);
            assert_eq!(detector.fft_im.as_ptr(), fft_im_pointer);
        }
    }

    #[test]
    fn fft_difference_matches_direct_time_domain_yin() {
        let sample_rate = 48_000;
        let signal: Vec<f32> = (0..4096)
            .map(|index| {
                let t = index as f32 / sample_rate as f32;
                0.5 * (std::f32::consts::TAU * 82.4069 * t).sin()
                    + 0.25 * (std::f32::consts::TAU * 164.8138 * t + 0.4).sin()
                    + 0.1 * (std::f32::consts::TAU * 247.2207 * t + 1.1).sin()
            })
            .collect();
        let mut detector = YinDetector::new(30.0, 1400.0);
        assert!(matches!(
            detector.detect(&signal, sample_rate),
            PitchState::Detected(_)
        ));
        let maximum_lag = detector.raw_difference.len() - 1;
        let integration_length = detector.samples.len() - maximum_lag;
        for lag in [1, 7, 100, 582, 583, maximum_lag] {
            let direct: f64 = detector.samples[..integration_length]
                .iter()
                .zip(&detector.samples[lag..lag + integration_length])
                .map(|(&l, &r)| (f64::from(l) - f64::from(r)).powi(2))
                .sum();
            let fft_val = f64::from(detector.raw_difference[lag]);
            assert!(
                (fft_val - direct).abs() < 1e-3,
                "lag {lag}: fft {fft_val} vs direct {direct}"
            );
        }
    }
}
