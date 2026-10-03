use noctave_pitch::{PitchDetector, PitchEstimate, PitchState, YinDetector};
use std::f32::consts::TAU;

fn sine(frequency: f32, sample_rate: u32, duration_seconds: f32) -> Vec<f32> {
    (0..(sample_rate as f32 * duration_seconds) as usize)
        .map(|index| 0.6 * (TAU * frequency * index as f32 / sample_rate as f32).sin())
        .collect()
}

fn detected(state: PitchState) -> PitchEstimate {
    match state {
        PitchState::Detected(estimate) => estimate,
        other => panic!("expected pitch, received {other:?}"),
    }
}

fn assert_cents_accuracy(estimate: PitchEstimate, expected_hz: f32, tolerance: f32) {
    let cents = 1200.0 * (estimate.frequency_hz / expected_hz).log2();
    assert!(
        cents.abs() <= tolerance,
        "expected {expected_hz} Hz, got {} Hz ({cents:.3} cents, confidence {})",
        estimate.frequency_hz,
        estimate.confidence
    );
    assert!(estimate.confidence >= 0.85);
}

#[test]
fn sine_notes_cover_low_bass_through_violin_at_multiple_sample_rates() {
    for sample_rate in [16_000, 44_100, 48_000, 96_000] {
        let mut detector = YinDetector::new(30.0, 1400.0);
        for frequency in [
            30.0,
            30.867_706,
            41.203_445,
            82.406_89,
            110.0,
            329.627_56,
            440.0,
            1_318.510_3,
            1400.0,
        ] {
            let signal = sine(frequency, sample_rate, 0.18);
            let estimate = detected(detector.detect(&signal, sample_rate));
            assert_cents_accuracy(estimate, frequency, 3.0);
        }
    }
}

#[test]
fn guitar_attack_decay_and_dc_bias_preserve_pitch() {
    let sample_rate = 48_000;
    let frequency = 82.406_89;
    let signal: Vec<f32> = (0..8192)
        .map(|index| {
            let time = index as f32 / sample_rate as f32;
            let phase = TAU * frequency * time;
            let envelope = (time / 0.006).min(1.0) * (-time * 2.5).exp();
            0.17 + envelope
                * (0.45 * phase.sin() + 0.3 * (phase * 2.0).sin() + 0.14 * (phase * 3.0).sin())
        })
        .collect();
    let estimate = detected(YinDetector::default().detect(&signal, sample_rate));
    assert_cents_accuracy(estimate, frequency, 2.0);
}

#[test]
fn weak_fundamental_dominant_second_harmonic_avoids_octave_error() {
    let sample_rate = 48_000;
    let frequency = 61.735_413;
    let signal: Vec<f32> = (0..8192)
        .map(|index| {
            let phase = TAU * frequency * index as f32 / sample_rate as f32;
            0.12 * phase.sin() + 0.75 * (phase * 2.0).sin()
        })
        .collect();
    let estimate = detected(YinDetector::default().detect(&signal, sample_rate));
    assert_cents_accuracy(estimate, frequency, 2.0);
}

#[test]
fn moderate_noise_does_not_hide_a_periodic_instrument() {
    let sample_rate = 44_100;
    let frequency = 196.0;
    let mut seed = 42_u32;
    let mut signal = sine(frequency, sample_rate, 0.15);
    for value in &mut signal {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *value += (seed as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32 * 0.04;
    }
    let estimate = detected(YinDetector::default().detect(&signal, sample_rate));
    assert_cents_accuracy(estimate, frequency, 3.0);
}

#[test]
fn silence_dc_bias_and_weak_signal_do_not_report_false_notes() {
    let mut detector = YinDetector::default();
    assert_eq!(detector.detect(&[], 48_000), PitchState::NoSignal);
    assert_eq!(detector.detect(&[0.0; 4096], 48_000), PitchState::NoSignal);
    assert_eq!(detector.detect(&[0.31; 4096], 48_000), PitchState::NoSignal);
    let signal: Vec<f32> = sine(440.0, 48_000, 0.1)
        .into_iter()
        .map(|sample| sample * 0.001)
        .collect();
    assert_eq!(detector.detect(&signal, 48_000), PitchState::NoSignal);
}

#[test]
fn deterministic_white_noise_is_rejected() {
    let mut seed = 7_u32;
    let signal: Vec<f32> = (0..8192)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32 * 0.25
        })
        .collect();
    assert_eq!(
        YinDetector::default().detect(&signal, 48_000),
        PitchState::TooNoisy
    );
}

#[test]
fn invalid_input_recovers_on_next_frame() {
    let mut detector = YinDetector::default();
    assert_eq!(
        detector.detect(&[f32::NAN; 4096], 48_000),
        PitchState::Unstable
    );
    assert_eq!(
        detector.detect(&[f32::INFINITY; 4096], 48_000),
        PitchState::Unstable
    );
    assert_eq!(detector.detect(&[0.2; 4096], 0), PitchState::Unstable);
    assert_eq!(detector.detect(&[0.2; 4], 48_000), PitchState::Unstable);
    let estimate = detected(detector.detect(&sine(440.0, 48_000, 0.1), 48_000));
    assert_cents_accuracy(estimate, 440.0, 1.0);
}

#[test]
fn frequency_bounds_reject_out_of_range_tones_and_allow_profile_changes() {
    let mut detector = YinDetector::new(70.0, 400.0);
    assert!(!matches!(
        detector.detect(&sine(880.0, 48_000, 0.1), 48_000),
        PitchState::Detected(_)
    ));
    assert!(!matches!(
        detector.detect(&sine(41.203_445, 48_000, 0.2), 48_000),
        PitchState::Detected(_)
    ));
    let estimate = detected(detector.detect(&sine(82.406_89, 48_000, 0.1), 48_000));
    assert_cents_accuracy(estimate, 82.406_89, 1.0);
}

#[test]
fn detector_trait_supports_replacing_algorithms() {
    let mut detector: Box<dyn PitchDetector> = Box::new(YinDetector::default());
    assert_cents_accuracy(
        detected(detector.detect(&sine(440.0, 48_000, 0.1), 48_000)),
        440.0,
        1.0,
    );
}
