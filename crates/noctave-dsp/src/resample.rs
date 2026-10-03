//! Streaming integer-factor decimation with an anti-alias FIR.
//!
//! Feed contiguous PCM samples exactly once, before creating overlapping YIN
//! analysis frames. The output sample rate is exact, so frequency calculations
//! do not accumulate resampling drift. Construction allocates; `push` does not.

/// A symmetric Hamming-windowed sinc, evaluated only at output sample times.
/// Invalid source rates fall back to 48 kHz; invalid requested minimum rates
/// fall back to 16 kHz. A request above the source rate keeps the source intact.
#[derive(Debug, Clone)]
pub struct FirDecimator {
    output_rate: u32,
    factor: usize,
    coefficients: Vec<f32>,
    history: Vec<f32>,
    next: usize,
    phase: usize,
}

impl FirDecimator {
    pub fn new(input_rate: u32, min_output_rate: u32) -> Self {
        // Limit filter size and processing cost even for damaged profile data.
        let input_rate = if (4_000..=384_000).contains(&input_rate) {
            input_rate
        } else {
            48_000
        };
        let minimum = if min_output_rate == 0 {
            16_000
        } else {
            min_output_rate.max(4_000)
        };
        let maximum_factor = (input_rate / minimum).max(1);
        let divisor = (1..=maximum_factor)
            .rev()
            .find(|factor| input_rate.is_multiple_of(*factor))
            .unwrap_or(1);
        let factor = divisor as usize;
        let coefficients = if factor == 1 {
            vec![1.0]
        } else {
            let taps = 48 * factor + 1;
            let centre = (taps - 1) as f64 / 2.0;
            // 90% of output Nyquist leaves a transition band before aliasing.
            let cutoff = 0.45 / factor as f64;
            let mut coefficients = (0..taps)
                .map(|index| {
                    let displacement = index as f64 - centre;
                    let sinc = if displacement == 0.0 {
                        2.0 * cutoff
                    } else {
                        (std::f64::consts::TAU * cutoff * displacement).sin()
                            / (std::f64::consts::PI * displacement)
                    };
                    let window = 0.54
                        - 0.46 * (std::f64::consts::TAU * index as f64 / (taps - 1) as f64).cos();
                    sinc * window
                })
                .collect::<Vec<_>>();
            let gain = coefficients.iter().sum::<f64>();
            for coefficient in &mut coefficients {
                *coefficient /= gain;
            }
            coefficients.into_iter().map(|value| value as f32).collect()
        };
        Self {
            output_rate: input_rate / divisor,
            factor,
            history: vec![0.0; coefficients.len()],
            coefficients,
            next: 0,
            phase: 0,
        }
    }

    pub const fn output_sample_rate(&self) -> u32 {
        self.output_rate
    }

    /// Returns one sample for every `factor` source samples. A newly started
    /// filter has a short zero-padded transient; reset at stream discontinuities.
    pub fn push(&mut self, sample: f32) -> Option<f32> {
        let sample = if sample.is_finite() { sample } else { 0.0 };
        if self.factor == 1 {
            return Some(sample);
        }
        self.history[self.next] = sample;
        self.next += 1;
        if self.next == self.history.len() {
            self.next = 0;
        }
        self.phase += 1;
        if self.phase != self.factor {
            return None;
        }
        self.phase = 0;

        // The coefficients are symmetric, so chronological ring-buffer order
        // gives the same convolution as reversing it. Split at the wrap point
        // to avoid modulo arithmetic in the inner dot product.
        let oldest = self.next;
        let output = self.history[oldest..]
            .iter()
            .chain(&self.history[..oldest])
            .zip(&self.coefficients)
            .map(|(&value, &coefficient)| f64::from(value) * f64::from(coefficient))
            .sum::<f64>() as f32;
        Some(if output.is_finite() { output } else { 0.0 })
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.next = 0;
        self.phase = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_rms(source_rate: u32, frequency: f64) -> f64 {
        let mut decimator = FirDecimator::new(source_rate, 16_000);
        let mut energy = 0.0;
        let mut count = 0;
        // Two seconds, discarding the first second to remove the FIR transient.
        for index in 0..source_rate * 2 {
            let sample = (std::f64::consts::TAU * frequency * f64::from(index)
                / f64::from(source_rate))
            .sin() as f32
                * 0.5;
            if let Some(output) = decimator.push(sample)
                && index >= source_rate
            {
                energy += f64::from(output).powi(2);
                count += 1;
            }
        }
        (energy / f64::from(count)).sqrt()
    }

    #[test]
    fn preserves_dc_unity_and_has_symmetric_coefficients() {
        let mut decimator = FirDecimator::new(48_000, 16_000);
        assert_eq!(decimator.output_sample_rate(), 16_000);
        for (left, right) in decimator
            .coefficients
            .iter()
            .zip(decimator.coefficients.iter().rev())
        {
            assert!((left - right).abs() < 1e-8);
        }
        let mut last = 0.0;
        for _ in 0..1_000 {
            if let Some(output) = decimator.push(0.4) {
                last = output;
            }
        }
        assert!((last - 0.4).abs() < 1e-6);
    }

    #[test]
    fn preserves_bass_guitar_and_upper_supported_passband() {
        let expected_rms = 0.5 / 2.0_f64.sqrt();
        for source_rate in [44_100, 48_000, 96_000] {
            for frequency in [30.867_7, 82.406_9, 440.0, 659.255, 3_500.0, 5_000.0] {
                let measured = tone_rms(source_rate, frequency);
                assert!(
                    (measured / expected_rms - 1.0).abs() < 0.02,
                    "{source_rate} Hz, tone {frequency} Hz: RMS {measured}"
                );
            }
        }
    }

    #[test]
    fn suppresses_high_frequencies_that_would_alias_into_guitar_notes() {
        for frequency in [10_000.0, 12_000.0, 18_000.0, 22_000.0] {
            assert!(
                tone_rms(48_000, frequency) < 0.002,
                "48k input tone {frequency} Hz was not sufficiently rejected"
            );
        }
        assert!(tone_rms(44_100, 14_000.0) < 0.002);
    }

    #[test]
    fn exact_rates_and_output_counts_have_no_fractional_drift() {
        for (source, expected) in [
            (48_000, 16_000),
            (44_100, 22_050),
            (96_000, 16_000),
            (16_000, 16_000),
        ] {
            let mut decimator = FirDecimator::new(source, 16_000);
            assert_eq!(decimator.output_sample_rate(), expected);
            let outputs = (0..source).filter_map(|_| decimator.push(0.0)).count();
            assert_eq!(outputs, expected as usize);
        }
    }

    #[test]
    fn invalid_rates_and_nonfinite_samples_are_safe() {
        for (source, minimum) in [(0, 0), (u32::MAX, 1), (48_000, u32::MAX), (8_000, 16_000)] {
            let mut decimator = FirDecimator::new(source, minimum);
            assert!(decimator.output_sample_rate() >= 4_000);
            for sample in [f32::NAN, f32::INFINITY, -f32::INFINITY, 0.0] {
                if let Some(output) = decimator.push(sample) {
                    assert!(output.is_finite());
                }
            }
        }
        let mut passthrough = FirDecimator::new(16_000, 16_000);
        assert_eq!(passthrough.push(0.25), Some(0.25));
    }

    #[test]
    fn reset_discards_samples_and_partial_output_phase() {
        let mut decimator = FirDecimator::new(48_000, 16_000);
        for _ in 0..200 {
            decimator.push(1.0);
        }
        decimator.reset();
        assert_eq!(decimator.push(0.0), None);
        assert_eq!(decimator.push(0.0), None);
        assert_eq!(decimator.push(0.0), Some(0.0));
        assert!(decimator.history.iter().all(|sample| *sample == 0.0));
    }
}
