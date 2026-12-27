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
        // Real loud guitar plucks sharpen by 15-35 cents on attack and settle
        // quickly; 25 cents distinguishes neighboring semitones (100c) while
        // locking onto strong plucks without stalling.
        ((log_hz - self.log_hz) * 1200.0).abs() <= 25.0
    }

    fn add(&mut self, log_hz: f32, elapsed: Duration) {
        // This history is evidence only; accepted output remains the unmodified
        // latest frequency, rather than an average that hides a pitch change.
        self.log_hz = log_hz;
        self.elapsed += elapsed;
        self.count = self.count.saturating_add(1);
    }

    fn settled(&self) -> bool {
        self.count >= 2 && self.elapsed >= Duration::from_millis(28)
    }

    fn settled_onset(&self, anchor: f32) -> bool {
        let change = ((self.log_hz - anchor) * 1200.0).abs();
        // Retain a ringing string through another pick and ordinary peg
        // adjustment. A genuinely different string requires three agreeing
        // frames (~48 ms at 60 Hz hop) so brief attack harmonics never hijack.
        let (count, duration_ms) = if change <= 60.0 { (2, 28) } else { (3, 45) };
        self.count >= count && self.elapsed >= Duration::from_millis(duration_ms)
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
    onset_anchor: Option<f32>,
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
            onset_anchor: None,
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
        let above_ended_background = !self.ended || level > self.ended_level * 2.2;
        let onset = (rise || attack)
            && above_ended_background
            && self.since_onset >= Duration::from_millis(120);
        if self.pluck_peak == 0.0 || onset {
            let previous_level = self.previous_tail;
            let observed_onset = self.pluck_peak > 0.0 && onset;
            let tracking_anchor = observed_onset
                .then_some(self.accepted_log)
                .flatten()
                .filter(|_| !self.ended);
            let decay_anchor = self.decay_anchor;
            self.begin_epoch(envelope.head_rms.max(level));
            if observed_onset {
                self.onset_floor = Some(previous_level * 1.5);
            }
            if let Some(anchor) = tracking_anchor {
                // An amplitude attack is evidence of a pick, not evidence
                // that its string or pitch changed. Keep the former pitch as
                // an acquisition anchor until the new audio agrees.
                self.accepted_log = Some(anchor);
                self.decay_anchor = decay_anchor;
                self.onset_anchor = Some(anchor);
                self.new_epoch = false;
            }
        }
        if self.onset_floor.is_some_and(|floor| level < floor) {
            // A transient noise burst that returns to the old ringing level
            // cannot be reported to the session as a new string being plucked.
            self.onset_floor = None;
        }
        if self.ended {
            if level < self.ended_level {
                // Follow silence immediately so a softer follow-up pluck wakes the gate.
                self.ended_level = level;
            } else {
                let alpha = 1.0 - (-elapsed.as_secs_f32() / 0.4).exp();
                self.ended_level += alpha * (level - self.ended_level);
            }
        }
        self.previous_tail = level;
        self.pluck_peak = self.pluck_peak.max(envelope.head_rms.max(level));

        if envelope.clipping_ratio > 0.18 {
            return self.reject(SignalDecision::TooNoisy, elapsed);
        }
        let candidate = candidate.filter(|&(hz, confidence)| {
            hz.is_finite()
                && hz > 0.0
                && confidence.is_finite()
                && (0.0..=1.0).contains(&confidence)
        });
        if attack {
            if let Some(anchor) = self.onset_anchor
                && let Some((hz, confidence)) = candidate
                && confidence >= self.confidence_threshold.max(0.93)
                && ((hz.log2() - anchor) * 1200.0).abs() <= 60.0
                && level >= 0.00025_f32.max(self.noise_floor * 2.5)
                && level >= self.pluck_peak * 0.06
            {
                // Clean periodic attack matching the ringing string seeds
                // continuation; next steady frame goes live immediately.
                self.qualify_onset(hz.log2(), anchor, elapsed);
            }
            return self.reject(SignalDecision::Unstable, elapsed);
        }
        // Periodicity residual estimates the uncorrelated energy of a candidate.
        // Clean periodic notes lower an old room-noise estimate immediately;
        // absence of a candidate updates room noise slowly, and never during
        // the initial pick-attack transient so a loud pick scrape cannot poison
        // the room noise floor and lock out the sustain that follows.
        if let Some((_, confidence)) = candidate {
            let residual = level * ((1.0 - confidence).max(0.0) * 0.5).sqrt();
            if confidence >= 0.85 {
                self.noise_floor = self.noise_floor.min(residual.max(0.00002));
            } else {
                self.update_noise(residual, elapsed, 0.5);
            }
        } else if self.since_onset >= Duration::from_millis(140) || level < self.noise_floor {
            self.update_noise(level.min(0.03), elapsed, 0.7);
        }

        let tracking = self.accepted_log.is_some();
        let absolute_floor: f32 = if tracking { 0.00020 } else { 0.00030 };
        let noise_margin = if tracking { 1.8 } else { 2.2 };
        let relative_floor = if tracking { 0.08 } else { 0.10 };
        let above_noise = level >= absolute_floor.max(self.noise_floor * noise_margin);
        let decayed = level < self.pluck_peak * relative_floor;
        // A quiet sustain remains useful well below its loud initial pick
        // transient if periodicity and the earlier real pitch still agree.
        let clean_continuation = tracking
            && candidate.is_some_and(|(hz, confidence)| {
                confidence >= 0.92
                    && self
                        .decay_anchor
                        .is_some_and(|anchor| ((hz.log2() - anchor) * 1200.0).abs() <= 8.0)
            });
        if !above_noise || (decayed && !clean_continuation) || self.ended {
            // Once a pluck has faded, stable room hum must not acquire as a
            // new note. A new amplitude onset or a real silence starts an epoch.
            if tracking || level < self.pluck_peak * 0.08 {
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
        // Require slightly cleaner periodicity (0.88) during initial lock from
        // silence so brief guitar body-thump subharmonics (e.g. E3 +200c on
        // high-E attack) cannot seed a false lock, while keeping active sustain
        // responsive at `confidence_threshold`.
        let required_confidence = if relative_level < 0.25 {
            self.confidence_threshold.max(0.94)
        } else if !tracking {
            self.confidence_threshold.max(0.88)
        } else {
            self.confidence_threshold
        };
        if confidence < required_confidence {
            return self.reject(SignalDecision::TooNoisy, elapsed);
        }

        let log_hz = hz.log2();
        if let Some(anchor) = self.onset_anchor {
            if self.qualify_onset(log_hz, anchor, elapsed) {
                let changed_note = ((log_hz - anchor) * 1200.0).abs() > 60.0;
                return self.accept(log_hz, changed_note, relative_level);
            }
            return self.reject(SignalDecision::Unstable, elapsed);
        }
        if let Some(previous) = self.accepted_log {
            // Allow rapid peg turning and loud-pluck pitch drop, while sudden
            // harmonic blips or octave glitches during sustain must confirm.
            let allowance = 14.0 + 240.0 * elapsed.as_secs_f32();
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
        self.onset_anchor = None;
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

    fn qualify_onset(&mut self, log_hz: f32, anchor: f32, elapsed: Duration) -> bool {
        match &mut self.acquisition {
            Some(agreement) if agreement.matches(log_hz) => {
                agreement.add(log_hz, elapsed);
                self.challenger = None;
                agreement.settled_onset(anchor)
            }
            None => {
                self.acquisition = Some(Agreement::first(log_hz, elapsed));
                false
            }
            Some(_) => {
                match &mut self.challenger {
                    Some(agreement) if agreement.matches(log_hz) => agreement.add(log_hz, elapsed),
                    _ => self.challenger = Some(Agreement::first(log_hz, elapsed)),
                }
                self.challenger
                    .is_some_and(|agreement| agreement.settled_onset(anchor))
            }
        }
    }

    fn accept(&mut self, log_hz: f32, reset: bool, relative_level: f32) -> SignalDecision {
        self.accepted_log = Some(log_hz);
        if relative_level >= 0.25 {
            self.decay_anchor = Some(log_hz);
        }
        self.acquisition = None;
        self.challenger = None;
        self.onset_anchor = None;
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
            self.onset_anchor = None;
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
    fn repeated_same_string_plucks_keep_history_while_the_peg_moves() {
        let mut gate = SignalQualityGate::new(0.85);
        let low_e = 82.40689;
        candidate(&mut gate, low_e, 0.08, 40);
        candidate(&mut gate, low_e, 0.08, 40);
        let mut previous_hz = low_e;
        for step in 1..=12 {
            for amplitude in [0.04, 0.02] {
                assert_eq!(
                    candidate(&mut gate, previous_hz, amplitude, 40),
                    SignalDecision::Accepted {
                        reset_history: false,
                        new_pluck: false,
                    }
                );
            }
            let attack_hz = low_e * (step as f32 * 3.0 / 1200.0).exp2();
            let settled_hz = low_e * ((step as f32 * 3.0 + 2.0) / 1200.0).exp2();
            assert_eq!(
                candidate(&mut gate, attack_hz, 0.08, 40),
                SignalDecision::Unstable
            );
            assert_eq!(
                candidate(&mut gate, settled_hz, 0.08, 40),
                SignalDecision::Accepted {
                    reset_history: false,
                    new_pluck: true,
                }
            );
            assert_eq!(gate.accepted_log, Some(settled_hz.log2()));
            previous_hz = settled_hz;
        }
    }

    #[test]
    fn a_clean_matching_attack_is_evidence_but_only_the_next_steady_frame_is_live() {
        let mut gate = SignalQualityGate::new(0.85);
        let low_e = 82.40689;
        candidate(&mut gate, low_e, 0.08, 40);
        candidate(&mut gate, low_e, 0.08, 40);
        candidate(&mut gate, low_e, 0.04, 40);
        candidate(&mut gate, low_e, 0.02, 40);
        let mut attack = envelope(0.08);
        attack.head_rms = envelope(0.02).rms;
        let attack_hz = low_e * (3.0_f32 / 1200.0).exp2();
        let steady_hz = low_e * (5.0_f32 / 1200.0).exp2();
        assert_eq!(
            gate.observe(attack, Some((attack_hz, 0.999)), Duration::from_millis(40)),
            SignalDecision::Unstable
        );
        assert_eq!(gate.accepted_log, Some(low_e.log2()));
        assert_eq!(
            candidate(&mut gate, steady_hz, 0.08, 40),
            SignalDecision::Accepted {
                reset_history: false,
                new_pluck: true,
            }
        );
        assert_eq!(gate.accepted_log, Some(steady_hz.log2()));
    }

    #[test]
    fn noisy_octave_or_invalid_attack_cannot_seed_same_string_acquisition() {
        for attack_candidate in [
            Some((82.40689, 0.92)),
            Some((164.81378, 0.999)),
            Some((110.0, 0.999)),
            Some((f32::NAN, 0.999)),
            Some((82.40689, f32::NAN)),
            None,
        ] {
            let mut gate = SignalQualityGate::new(0.85);
            candidate(&mut gate, 82.40689, 0.08, 40);
            candidate(&mut gate, 82.40689, 0.08, 40);
            candidate(&mut gate, 82.40689, 0.04, 40);
            candidate(&mut gate, 82.40689, 0.02, 40);
            let mut attack = envelope(0.08);
            attack.head_rms = envelope(0.02).rms;
            assert_eq!(
                gate.observe(attack, attack_candidate, Duration::from_millis(40)),
                SignalDecision::Unstable
            );
            assert!(gate.acquisition.is_none());
            assert_eq!(
                candidate(&mut gate, 82.40689, 0.08, 40),
                SignalDecision::Unstable
            );
            assert_eq!(
                candidate(&mut gate, 82.40689, 0.08, 40),
                SignalDecision::Accepted {
                    reset_history: false,
                    new_pluck: true,
                }
            );
        }
    }

    #[test]
    fn repluck_attack_does_not_replace_the_string_with_brief_octave_or_a_candidates() {
        for transient_hz in [164.81378, 329.62756, 110.0] {
            let mut gate = SignalQualityGate::new(0.85);
            let low_e = 82.40689;
            candidate(&mut gate, low_e, 0.08, 40);
            candidate(&mut gate, low_e, 0.08, 40);
            candidate(&mut gate, low_e, 0.04, 40);
            candidate(&mut gate, low_e, 0.02, 40);
            for _ in 0..2 {
                assert_eq!(
                    candidate(&mut gate, transient_hz, 0.08, 40),
                    SignalDecision::Unstable
                );
                assert_eq!(gate.accepted_log, Some(low_e.log2()));
            }
            assert_eq!(
                candidate(&mut gate, low_e, 0.08, 40),
                SignalDecision::Unstable
            );
            assert_eq!(
                candidate(&mut gate, low_e, 0.08, 40),
                SignalDecision::Accepted {
                    reset_history: false,
                    new_pluck: true,
                }
            );
        }
    }

    #[test]
    fn a_genuine_new_string_is_accepted_after_sustained_onset_agreement() {
        for next_hz in [110.0, 329.62756] {
            let mut gate = SignalQualityGate::new(0.85);
            candidate(&mut gate, 82.40689, 0.08, 40);
            candidate(&mut gate, 82.40689, 0.08, 40);
            candidate(&mut gate, 82.40689, 0.04, 40);
            candidate(&mut gate, 82.40689, 0.02, 40);
            for _ in 0..2 {
                assert_eq!(
                    candidate(&mut gate, next_hz, 0.08, 40),
                    SignalDecision::Unstable
                );
            }
            assert_eq!(
                candidate(&mut gate, next_hz, 0.08, 40),
                SignalDecision::Accepted {
                    reset_history: true,
                    new_pluck: true,
                }
            );
        }
    }

    #[test]
    fn returning_from_a_noise_burst_preserves_history_without_inventing_a_pluck() {
        let mut gate = SignalQualityGate::new(0.85);
        candidate(&mut gate, 100.0, 0.08, 40);
        candidate(&mut gate, 100.0, 0.08, 40);
        candidate(&mut gate, 100.0, 0.04, 40);
        candidate(&mut gate, 100.0, 0.02, 40);
        let mut burst = envelope(0.08);
        burst.clipping_ratio = 0.2;
        assert_eq!(
            gate.observe(burst, Some((100.0, 0.999)), Duration::from_millis(40)),
            SignalDecision::TooNoisy
        );
        assert_eq!(
            candidate(&mut gate, 100.0, 0.02, 40),
            SignalDecision::Unstable
        );
        assert_eq!(
            candidate(&mut gate, 100.0, 0.02, 40),
            SignalDecision::Accepted {
                reset_history: false,
                new_pluck: false,
            }
        );
    }

    #[test]
    fn acquisition_uses_audio_duration_and_always_needs_multiple_readings() {
        let mut gate = SignalQualityGate::new(0.85);
        assert_eq!(
            candidate(&mut gate, 100.0, 0.2, 16),
            SignalDecision::Unstable
        );
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.2, 16),
            SignalDecision::Accepted { .. }
        ));
        gate.reset();
        // Sub-10ms micro-hops still require >= 28ms of audio evidence.
        for _ in 0..2 {
            assert_eq!(
                candidate(&mut gate, 100.0, 0.2, 10),
                SignalDecision::Unstable
            );
        }
        assert!(matches!(
            candidate(&mut gate, 100.0, 0.2, 10),
            SignalDecision::Accepted { .. }
        ));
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
