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

#[test]
fn nylon_low_e_with_a_dominant_fourth_harmonic_retains_its_fundamental() {
    for sample_rate in [16_000, 48_000] {
        for fundamental_amplitude in [0.04_f32, 0.06, 0.1] {
            for start_seconds in [0.02_f32, 0.16, 0.6] {
                let frequency = 82.406_89;
                let signal: Vec<f32> = (0..(sample_rate as f32 * 0.128) as usize)
                    .map(|index| {
                        let time = start_seconds + index as f32 / sample_rate as f32;
                        let phase = TAU * frequency * time;
                        (-time * 1.5).exp()
                            * (fundamental_amplitude * phase.sin()
                                + 0.02 * (phase * 2.0 + 0.3).sin()
                                + 0.015 * (phase * 3.0 + 0.7).sin()
                                + 0.7 * (phase * 4.0 + 0.1).sin())
                    })
                    .collect();
                let estimate =
                    detected(YinDetector::new(45.0, 1400.0).detect(&signal, sample_rate));
                assert_cents_accuracy(estimate, frequency, 3.0);
            }
        }
    }
}

#[test]
fn decaying_high_e_does_not_invent_a_lower_octave_or_low_e() {
    for sample_rate in [16_000, 48_000] {
        for start_seconds in [0.0_f32, 0.02, 0.16, 0.35] {
            for decay in [1.5_f32, 5.0] {
                for cents in [-12.0_f32, 0.0, 12.0] {
                    let frequency = 329.627_56 * (cents / 1200.0).exp2();
                    for harmonics in [false, true] {
                        let signal: Vec<f32> = (0..(sample_rate as f32 * 0.128) as usize)
                            .map(|index| {
                                let time = start_seconds + index as f32 / sample_rate as f32;
                                let phase = TAU * frequency * time;
                                let envelope = (time / 0.004).min(1.0) * (-time * decay).exp();
                                // Every component is a harmonic of E4; no lower
                                // string fundamental is present to recover.
                                let upper_partials = if harmonics {
                                    0.18 * (phase * 2.0 + 0.3).sin()
                                        + 0.12 * (phase * 3.0 + 0.7).sin()
                                } else {
                                    0.0
                                };
                                envelope * (0.6 * phase.sin() + upper_partials)
                            })
                            .collect();
                        let estimate =
                            detected(YinDetector::new(45.0, 1400.0).detect(&signal, sample_rate));
                        assert_cents_accuracy(estimate, frequency, 3.0);
                    }
                }
            }
        }
    }
}

#[test]
fn pure_short_periods_do_not_gain_subharmonics_from_sample_grid_error() {
    let sample_rate = 16_000;
    let mut detector = YinDetector::new(45.0, 1400.0);
    // At this phone analysis rate, high notes have only 11–40 samples per
    // period. A longer multiple can fall much closer to an integer sample.
    for frequency in (400..=1400).step_by(17) {
        let frequency = frequency as f32;
        for phase_offset in [0.1_f32, 0.7, 1.4] {
            let signal: Vec<f32> = (0..2048)
                .map(|index| {
                    let time = index as f32 / sample_rate as f32;
                    0.6 * (-time * 2.0).exp() * (TAU * frequency * time + phase_offset).sin()
                })
                .collect();
            let estimate = detected(detector.detect(&signal, sample_rate));
            assert_cents_accuracy(estimate, frequency, 3.0);
        }
    }
}

#[test]
fn electric_high_e_with_inharmonic_bridge_resonance_locks_onto_e4_not_plus_200c() {
    let sample_rate = 24_000;
    let e4 = 329.627_56_f32;
    let resonance = e4 * (200.0_f32 / 1200.0).exp2(); // +200 cents inharmonic partial
    let mut detector = YinDetector::new(55.0, 1400.0);
    detector.set_confidence_threshold(0.83);
    // True E4 fundamental + harmonics mixed with a strong +200c metallic resonance
    let signal: Vec<f32> = (0..1920)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            let p = TAU * e4 * t;
            0.55 * p.sin()
                + 0.35 * (p * 2.0).sin()
                + 0.20 * (p * 3.0).sin()
                + 0.24 * (TAU * resonance * t).sin()
        })
        .collect();
    let estimate = detected(detector.detect(&signal, sample_rate));
    let cents = 1200.0 * (estimate.frequency_hz / e4).log2();
    assert!(
        cents.abs() < 15.0,
        "must lock onto E4 (329.63 Hz), not +200c resonance; got {:.2} Hz ({:+.1}c)",
        estimate.frequency_hz,
        cents
    );
}
