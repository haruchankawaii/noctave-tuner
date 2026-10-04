//! Qualify microphone pitch candidates before they enter smoothing or a session.
//!
//! A normalized periodicity score can remain high when the instrument has faded
//! and a quieter room tone becomes dominant. Keep a per-pluck envelope as well
//! as adaptive noise evidence, and require temporal agreement for acquisition
//! and abrupt frequency changes. Rejected frames never substitute an old pitch.

use crate::ac_rms;
use std::time::Duration;

/// Amplitude evidence from a whole overlapping analysis frame and its halves.
#[derive(Debug, Clone, Copy)]
pub struct SignalEnvelope {
    pub rms: f32,
    pub head_rms: f32,
    pub tail_rms: f32,
    pub clipping_ratio: f32,
    pub valid: bool,
}

impl SignalEnvelope {
    pub fn from_frame(samples: &[f32]) -> Self {
        let valid = samples.len() >= 16 && samples.iter().all(|value| value.is_finite());
        if !valid {
            return Self {
                rms: 0.0,
                head_rms: 0.0,
                tail_rms: 0.0,
                clipping_ratio: 0.0,
                valid: false,
            };
        }
        let half = samples.len() / 2;
        Self {
            rms: ac_rms(samples),
            head_rms: ac_rms(&samples[..half]),
            tail_rms: ac_rms(&samples[half..]),
            clipping_ratio: samples.iter().filter(|value| value.abs() >= 0.995).count() as f32
                / samples.len() as f32,
            valid: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalDecision {
    /// The raw candidate is trustworthy. History resets also occur for pitch
    /// changes and reacquisition, while `new_pluck` requires a confirmed rise
    /// in sustained signal energy and is emitted only once for that onset.
    Accepted {
        reset_history: bool,
        new_pluck: bool,
    },
    NoSignal,
    WeakSignal,
    TooNoisy,
    Unstable,
}

#[derive(Debug, Clone, Copy)]
struct Agreement {
    log_hz: f32,
    elapsed: Duration,
    count: u8,
}

impl Agreement {
    fn first(log_hz: f32, elapsed: Duration) -> Self {
        Self {
            log_hz,
            elapsed,
            count: 1,
        }
    }

    fn matches(&self, log_hz: f32) -> bool {
        ((log_hz - self.log_hz) * 1200.0).abs() <= 8.0
    }

    fn add(&mut self, log_hz: f32, elapsed: Duration) {
        // This history is evidence only; accepted output remains the unmodified
        // latest frequency, rather than an average that hides a pitch change.
        self.log_hz = log_hz;
        self.elapsed += elapsed;
        self.count = self.count.saturating_add(1);
    }

    fn settled(&self) -> bool {
        self.count >= 2 && self.elapsed >= Duration::from_millis(65)
    }
}

/// Allocation-free adaptive envelope, noise, attack and pitch-agreement gate.
#[derive(Debug, Clone)]
pub struct SignalQualityGate {
    confidence_threshold: f32,
    noise_floor: f32,
    pluck_peak: f32,
    previous_tail: f32,
    silent_for: Duration,
    rejected_for: Duration,
    since_onset: Duration,
    ended: bool,
    ended_level: f32,
    accepted_log: Option<f32>,
    decay_anchor: Option<f32>,
    acquisition: Option<Agreement>,
    challenger: Option<Agreement>,
    new_epoch: bool,
    onset_floor: Option<f32>,
}

impl SignalQualityGate {
    pub fn new(confidence_threshold: f32) -> Self {
        Self {
            confidence_threshold: if confidence_threshold.is_finite() {
                confidence_threshold.clamp(0.70, 0.99)
            } else {
                0.85
            },
            noise_floor: 0.00015,
            pluck_peak: 0.0,
            previous_tail: 0.0,
            silent_for: Duration::ZERO,
            rejected_for: Duration::ZERO,
            since_onset: Duration::from_secs(1),
            ended: false,
            ended_level: 0.0,
            accepted_log: None,
            decay_anchor: None,
            acquisition: None,
            challenger: None,
            new_epoch: true,
            onset_floor: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.confidence_threshold);
    }

    /// `elapsed` is newly consumed audio duration (frame hop / sample rate),
    /// not wall-clock processing time or a number of detector calls.
    /// `candidate` contains raw frequency and periodicity confidence only.
    pub fn observe(
        &mut self,
        envelope: SignalEnvelope,
        candidate: Option<(f32, f32)>,
        elapsed: Duration,
    ) -> SignalDecision {
        let elapsed = elapsed.max(Duration::from_millis(1));
        self.since_onset += elapsed;
        if !envelope.valid
            || [
                envelope.rms,
                envelope.head_rms,
                envelope.tail_rms,
                envelope.clipping_ratio,
            ]
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return self.reject(SignalDecision::Unstable, elapsed);
        }
        let level = envelope.tail_rms;
        if envelope.rms < 0.00005 {
            self.silent_for += elapsed;
            self.previous_tail = level;
            if self.silent_for >= Duration::from_millis(180) {
                self.begin_epoch(0.0);
            }
            return self.reject(SignalDecision::NoSignal, elapsed);
        }
        self.silent_for = Duration::ZERO;

        let rise = self.previous_tail > 0.0
            && level > self.previous_tail * 1.75
            && level - self.previous_tail > 0.00035;
        let attack = envelope.head_rms > 0.0 && level > envelope.head_rms * 1.5;
        // Beating between a fading string and room hum can create a large
        // frame-to-frame rise. Once faded, an onset must also rise above the
        // sustained background envelope, rather than its last trough alone.
        let above_ended_background = !self.ended || level > self.ended_level * 3.0;
        let onset = (rise || attack)
            && above_ended_background
            && self.since_onset >= Duration::from_millis(120);
        if self.pluck_peak == 0.0 || onset {
            let previous_level = self.previous_tail;
            let observed_onset = self.pluck_peak > 0.0 && onset;
            self.begin_epoch(envelope.head_rms.max(level));
            if observed_onset {
                self.onset_floor = Some(previous_level * 1.5);
            }
        }
        if self.onset_floor.is_some_and(|floor| level < floor) {
            // A transient noise burst that returns to the old ringing level
            // cannot be reported to the session as a new string being plucked.
            self.onset_floor = None;
        }
        if self.ended {
            let alpha = 1.0 - (-elapsed.as_secs_f32() / 0.4).exp();
            self.ended_level += alpha * (level - self.ended_level);
        }
        self.previous_tail = level;
        self.pluck_peak = self.pluck_peak.max(envelope.head_rms.max(level));

        if envelope.clipping_ratio > 0.15 {
            return self.reject(SignalDecision::TooNoisy, elapsed);
        }
        if attack {
            return self.reject(SignalDecision::Unstable, elapsed);
        }

        let candidate = candidate.filter(|&(hz, confidence)| {
            hz.is_finite()
                && hz > 0.0
                && confidence.is_finite()
                && (0.0..=1.0).contains(&confidence)
        });
        // Periodicity residual estimates the uncorrelated energy of a candidate.
        // Clean quiet notes may lower an old room-noise estimate immediately;
        // absence of a candidate updates room noise slowly, avoiding an attack
        // being permanently mistaken for the ambient noise floor.
        if let Some((_, confidence)) = candidate {
            let residual = level * ((1.0 - confidence).max(0.0) * 0.5).sqrt();
            if confidence >= 0.985 {
                self.noise_floor = self.noise_floor.min(residual.max(0.00002));
            } else {
                self.update_noise(residual, elapsed, 0.7);
            }
        } else {
            self.update_noise(level.min(0.03), elapsed, 0.7);
        }

        let tracking = self.accepted_log.is_some();
        let absolute_floor: f32 = if tracking { 0.00025 } else { 0.0004 };
        let noise_margin = if tracking { 3.0 } else { 4.0 };
        let relative_floor = if tracking { 0.09 } else { 0.13 };
        let above_noise = level >= absolute_floor.max(self.noise_floor * noise_margin);
        let decayed = level < self.pluck_peak * relative_floor;
        // A quiet nylon sustain remains useful even far below its initial
        // attack if periodicity and the earlier real pitch still agree. A
        // decayed pluck cannot instead acquire a different periodic room tone.
        let clean_continuation = tracking
            && candidate.is_some_and(|(hz, confidence)| {
                confidence >= 0.985
                    && self
                        .decay_anchor
                        .is_some_and(|anchor| ((hz.log2() - anchor) * 1200.0).abs() <= 6.0)
            });
        if !above_noise || (decayed && !clean_continuation) || self.ended {
            // Once a pluck has faded, stable room hum must not acquire as a
            // new note. A new amplitude onset or a real silence starts an epoch.
            if tracking || level < self.pluck_peak * 0.09 {
                if !self.ended {
                    self.ended_level = level;
                }
                self.ended = true;
            }
            return self.reject(SignalDecision::WeakSignal, elapsed);
        }
        let Some((hz, confidence)) = candidate else {
            return self.reject(SignalDecision::TooNoisy, elapsed);
        };
        let relative_level = level / self.pluck_peak.max(f32::MIN_POSITIVE);
        let required_confidence =
            self.confidence_threshold
                .max(if relative_level < 0.25 { 0.965 } else { 0.90 });
        if confidence < required_confidence {
            return self.reject(SignalDecision::TooNoisy, elapsed);
        }

        let log_hz = hz.log2();
        if let Some(previous) = self.accepted_log {
            // Allow ordinary tuning motion, while a single abrupt outlier must
            // be confirmed. The allowance scales with actual audio hop time.
            let allowance = 8.0 + 150.0 * elapsed.as_secs_f32();
            if ((log_hz - previous) * 1200.0).abs() <= allowance {
                self.challenger = None;
                return self.accept(log_hz, false, relative_level);
            }
            if self.challenge(log_hz, elapsed) {
                return self.accept(log_hz, true, relative_level);
            }
            return self.reject(SignalDecision::Unstable, elapsed);
        }

        match &mut self.acquisition {
            Some(agreement) if agreement.matches(log_hz) => {
                agreement.add(log_hz, elapsed);
                if agreement.settled() {
                    return self.accept(log_hz, true, relative_level);
                }
                self.challenger = None;
            }
            None => self.acquisition = Some(Agreement::first(log_hz, elapsed)),
            Some(_) => {
                // Preserve the initial candidate across one bad early reading.
                // A repeated different candidate can still replace it quickly.
                if self.challenge(log_hz, elapsed) {
                    return self.accept(log_hz, true, relative_level);
                }
            }
        }
        self.reject(SignalDecision::Unstable, elapsed)
    }

    fn begin_epoch(&mut self, peak: f32) {
        self.pluck_peak = peak;
        self.ended = false;
        self.ended_level = 0.0;
        self.accepted_log = None;
        self.decay_anchor = None;
        self.acquisition = None;
        self.challenger = None;
        self.rejected_for = Duration::ZERO;
        self.since_onset = Duration::ZERO;
        self.new_epoch = true;
        self.onset_floor = None;
    }

    fn update_noise(&mut self, noise: f32, elapsed: Duration, time_constant: f32) {
        let alpha = 1.0 - (-elapsed.as_secs_f32() / time_constant).exp();
        self.noise_floor += alpha * (noise.max(0.00002) - self.noise_floor);
    }

    fn challenge(&mut self, log_hz: f32, elapsed: Duration) -> bool {
        match &mut self.challenger {
            Some(agreement) if agreement.matches(log_hz) => agreement.add(log_hz, elapsed),
            _ => self.challenger = Some(Agreement::first(log_hz, elapsed)),
        }
        self.challenger.is_some_and(|agreement| agreement.settled())
    }

    fn accept(&mut self, log_hz: f32, reset: bool, relative_level: f32) -> SignalDecision {
        self.accepted_log = Some(log_hz);
        if relative_level >= 0.25 {
            self.decay_anchor = Some(log_hz);
        }
        self.acquisition = None;
        self.challenger = None;
        self.rejected_for = Duration::ZERO;
        let reset_history = reset || self.new_epoch;
        self.new_epoch = false;
        let new_pluck = self.onset_floor.take().is_some();
        SignalDecision::Accepted {
            reset_history,
            new_pluck,
        }
    }

    fn reject(&mut self, decision: SignalDecision, elapsed: Duration) -> SignalDecision {
        self.rejected_for += elapsed;
        if self.rejected_for >= Duration::from_millis(240)
            && (self.accepted_log.is_some() || decision != SignalDecision::Unstable)
        {
            self.accepted_log = None;
            self.acquisition = None;
            self.challenger = None;
            self.new_epoch = true;
            self.onset_floor = None;
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(amplitude: f32) -> SignalEnvelope {
        let samples: Vec<_> = (0..1600)
            .map(|index| {
                amplitude * (std::f32::consts::TAU * 100.0 * index as f32 / 16_000.0).sin()
            })
            .collect();
        SignalEnvelope::from_frame(&samples)
    }

    fn candidate(
        gate: &mut SignalQualityGate,
        hz: f32,
        amplitude: f32,
        hop_ms: u64,
    ) -> SignalDecision {
        gate.observe(
            envelope(amplitude),
            Some((hz, 0.999)),
            Duration::from_millis(hop_ms),
        )
    }

    #[test]
    fn clean_quiet_tone_is_accepted_without_a_high_fixed_volume_threshold() {
        let mut gate = SignalQualityGate::new(0.85);
        assert_eq!(
            candidate(&mut gate, 100.0, 0.001, 50),
            SignalDecision::Unstable
        );
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.001, 50),
            SignalDecision::Accepted { .. }
        ));
    }

    #[test]
    fn isolated_outlier_never_enters_an_early_or_established_reading() {
        let mut gate = SignalQualityGate::new(0.85);
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 40),
            SignalDecision::Unstable
        );
        assert_eq!(
            candidate(&mut gate, 103.0, 0.2, 40),
            SignalDecision::Unstable
        );
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.2, 40),
            SignalDecision::Accepted { .. }
        ));
        assert_eq!(
            candidate(&mut gate, 104.0, 0.2, 40),
            SignalDecision::Unstable
        );
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 40),
            SignalDecision::Accepted {
                reset_history: false,
                new_pluck: false,
            }
        );
    }

    #[test]
    fn decay_latches_weak_and_a_new_softer_pluck_acquires_fresh_history() {
        let mut gate = SignalQualityGate::new(0.85);
        candidate(&mut gate, 100.0, 0.2, 50);
        candidate(&mut gate, 100.0, 0.2, 50);
        for amplitude in [0.15, 0.1, 0.06, 0.03] {
            assert!(matches!(
                candidate(&mut gate, 100.0, amplitude, 50),
                SignalDecision::Accepted { .. }
            ));
        }
        for _ in 0..8 {
            assert_eq!(
                candidate(&mut gate, 104.0, 0.006, 50),
                SignalDecision::WeakSignal
            );
        }
        assert_eq!(
            candidate(&mut gate, 110.0, 0.03, 50),
            SignalDecision::Unstable
        );
        assert_eq!(
            candidate(&mut gate, 110.0, 0.03, 50),
            SignalDecision::Accepted {
                reset_history: true,
                new_pluck: true,
            }
        );
    }

    #[test]
    fn gradual_tuning_motion_is_not_clamped_to_an_old_note() {
        let mut gate = SignalQualityGate::new(0.85);
        candidate(&mut gate, 100.0, 0.2, 50);
        candidate(&mut gate, 100.0, 0.2, 50);
        for cents in (0..=90).step_by(3) {
            let hz = 100.0 * (cents as f32 / 1200.0).exp2();
            assert_eq!(
                candidate(&mut gate, hz, 0.2, 20),
                SignalDecision::Accepted {
                    reset_history: false,
                    new_pluck: false,
                }
            );
        }
    }

    #[test]
    fn clean_sustain_is_not_cut_off_only_because_the_pluck_was_loud() {
        let mut gate = SignalQualityGate::new(0.85);
        candidate(&mut gate, 100.0, 0.2, 50);
        candidate(&mut gate, 100.0, 0.2, 50);
        for amplitude in [0.15, 0.08, 0.025, 0.008, 0.002, 0.001] {
            assert!(matches!(
                candidate(&mut gate, 100.0, amplitude, 50),
                SignalDecision::Accepted { .. }
            ));
        }
        assert_eq!(
            candidate(&mut gate, 101.0, 0.001, 50),
            SignalDecision::WeakSignal
        );
    }

    #[test]
    fn confirmed_pitch_jump_resets_history_without_reporting_an_amplitude_onset() {
        let mut gate = SignalQualityGate::new(0.85);
        candidate(&mut gate, 100.0, 0.2, 50);
        candidate(&mut gate, 100.0, 0.2, 50);
        assert_eq!(
            candidate(&mut gate, 104.0, 0.2, 50),
            SignalDecision::Unstable
        );
        assert_eq!(
            candidate(&mut gate, 104.0, 0.2, 50),
            SignalDecision::Accepted {
                reset_history: true,
                new_pluck: false,
            }
        );
    }

    #[test]
    fn acquisition_uses_audio_duration_and_always_needs_multiple_readings() {
        let mut gate = SignalQualityGate::new(0.85);
        for _ in 0..3 {
            assert_eq!(
                candidate(&mut gate, 100.0, 0.2, 16),
                SignalDecision::Unstable
            );
        }
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 16),
            SignalDecision::Unstable
        );
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.2, 16),
            SignalDecision::Accepted { .. }
        ));
        gate.reset();
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 200),
            SignalDecision::Unstable
        );
        gate.reset();
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 500),
            SignalDecision::Unstable
        );
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.2, 500),
            SignalDecision::Accepted { .. }
        ));
    }
}
