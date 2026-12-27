use serde::{Deserialize, Serialize};

use crate::{Note, ReferencePitch, Result, TunerError, Tuning, cents_between, frequency_to_note};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionConfig {
    pub reference_pitch: ReferencePitch,
    pub tolerance_cents: f32,
    pub confidence_threshold: f32,
    pub hysteresis_cents: f32,
    /// Require multiple reliable estimates before confirming a string.
    pub tuned_frames: u16,
    /// Workflow preference. An explicit target lock always takes precedence.
    pub auto_advance: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            reference_pitch: ReferencePitch::default(),
            tolerance_cents: 3.0,
            confidence_threshold: 0.85,
            hysteresis_cents: 15.0,
            tuned_frames: 3,
            auto_advance: false,
        }
    }
}

impl SessionConfig {
    pub fn validate(self) -> Result<()> {
        if !self.tolerance_cents.is_finite() || !(0.1..=50.0).contains(&self.tolerance_cents) {
            return Err(TunerError::InvalidSession(
                "cents tolerance must be 0.1..=50".into(),
            ));
        }
        if !self.confidence_threshold.is_finite()
            || !(0.0..=1.0).contains(&self.confidence_threshold)
        {
            return Err(TunerError::InvalidSession(
                "confidence threshold must be 0..=1".into(),
            ));
        }
        if !self.hysteresis_cents.is_finite() || !(0.0..=100.0).contains(&self.hysteresis_cents) {
            return Err(TunerError::InvalidSession(
                "hysteresis must be 0..=100 cents".into(),
            ));
        }
        if self.tuned_frames == 0 || self.tuned_frames > 100 {
            return Err(TunerError::InvalidSession(
                "confirmation frames must be 1..=100".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TunerStatus {
    NoSignal,
    WeakSignal,
    TooNoisy,
    Unstable,
    Flat,
    Sharp,
    InTune,
}

impl TunerStatus {
    pub const fn message(self) -> &'static str {
        match self {
            Self::NoSignal => "Play a string",
            Self::WeakSignal => "Move closer to the instrument",
            Self::TooNoisy => "Background noise is too high",
            Self::Unstable => "Let the note ring",
            Self::Flat => "Tune up",
            Self::Sharp => "Tune down",
            Self::InTune => "In tune",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StringState {
    Untouched,
    Active,
    Flat,
    Sharp,
    Tuned,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionReading {
    pub target_index: Option<usize>,
    pub note: Option<Note>,
    pub frequency_hz: Option<f32>,
    pub target_frequency_hz: Option<f32>,
    pub cents: Option<f32>,
    pub confidence: f32,
    pub status: TunerStatus,
    pub is_complete: bool,
}

/// A session accepts pitch estimates, never microphone samples. Confirmation frames
/// must represent separate analysis updates, not duplicate UI redraws.
#[derive(Debug, Clone)]
pub struct TunerSession {
    tuning: Option<Tuning>,
    config: SessionConfig,
    states: Vec<StringState>,
    active_target: Option<usize>,
    manual_target: Option<usize>,
    guided_target: Option<usize>,
    /// Completed unison target whose ring must not count as its partner.
    awaiting_from: Option<usize>,
    /// A different pitched string must survive several independent updates.
    /// This guards AUTO against a short harmonic or sympathetic-string estimate.
    switch_candidate: Option<(usize, u16)>,
    /// True after the upstream quality gate already vetted a new-string onset,
    /// avoiding redundant double-gating delay in AUTO mode.
    confirmed_onset_switch: bool,
    streak: u16,
    chromatic_note: Option<Note>,
}

impl TunerSession {
    pub fn new(tuning: Tuning, config: SessionConfig) -> Result<Self> {
        tuning.validate()?;
        config.validate()?;
        Ok(Self {
            states: vec![StringState::Untouched; tuning.targets.len()],
            tuning: Some(tuning),
            config,
            active_target: None,
            manual_target: None,
            guided_target: None,
            awaiting_from: None,
            switch_candidate: None,
            confirmed_onset_switch: false,
            streak: 0,
            chromatic_note: None,
        })
    }

    pub fn chromatic(config: SessionConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            tuning: None,
            config,
            states: Vec::new(),
            active_target: None,
            manual_target: None,
            guided_target: None,
            awaiting_from: None,
            switch_candidate: None,
            confirmed_onset_switch: false,
            streak: 0,
            chromatic_note: None,
        })
    }

    pub fn config(&self) -> SessionConfig {
        self.config
    }

    pub fn tuning(&self) -> Option<&Tuning> {
        self.tuning.as_ref()
    }

    pub fn string_states(&self) -> &[StringState] {
        &self.states
    }

    pub fn is_complete(&self) -> bool {
        !self.states.is_empty() && self.states.iter().all(|state| *state == StringState::Tuned)
    }

    /// The explicitly locked target, independent of the currently audible pitch.
    /// Silence, poor confidence, and progress resets preserve this selection.
    pub const fn locked_target_index(&self) -> Option<usize> {
        self.manual_target
    }

    /// `Some(index)` locks all readings to that target until this method is
    /// called again. Auto-advance never changes an explicit lock. `None`
    /// releases the lock and returns to automatic closest-string detection.
    pub fn select_target(&mut self, index: Option<usize>) -> Result<()> {
        if let Some(index) = index
            && index >= self.states.len()
        {
            return Err(TunerError::InvalidTargetIndex(index));
        }
        self.manual_target = index;
        self.guided_target = None;
        self.awaiting_from = None;
        self.switch_candidate = None;
        self.confirmed_onset_switch = false;
        self.active_target = index;
        self.streak = 0;
        self.chromatic_note = None;
        Ok(())
    }

    pub fn reset_progress(&mut self) {
        self.states.fill(StringState::Untouched);
        self.active_target = self.manual_target;
        self.guided_target = None;
        self.awaiting_from = None;
        self.switch_candidate = None;
        self.confirmed_onset_switch = false;
        self.chromatic_note = None;
        self.streak = 0;
    }

    /// A qualified fresh amplitude onset releases the previous-string guard,
    /// allowing automatic matching to revisit any string or acquire a ringing
    /// unison partner. Pitch history resets alone must not call this. Progress
    /// and an explicit target lock are preserved.
    pub fn begin_pluck(&mut self) {
        self.awaiting_from = None;
        self.switch_candidate = None;
    }

    /// Call when the upstream adaptive signal-quality gate has already
    /// verified a sustained new-note pluck across multiple analysis frames.
    /// Releases the redundant multi-frame switch wait for the very next
    /// observation while preserving progress and any explicit lock.
    pub fn begin_confirmed_note_change(&mut self) {
        self.awaiting_from = None;
        self.switch_candidate = None;
        self.confirmed_onset_switch = true;
    }

    pub fn clear_signal(&mut self, status: TunerStatus) -> SessionReading {
        self.streak = 0;
        self.switch_candidate = None;
        self.confirmed_onset_switch = false;
        // Keep the last audible string visible through silence. The guided
        // target is a workflow suggestion, not a newly detected string.
        if matches!(status, TunerStatus::NoSignal | TunerStatus::WeakSignal) {
            self.awaiting_from = None;
        }
        self.chromatic_note = None;
        self.empty_reading(status)
    }

    /// A brief attack or rejected outlier temporarily has no trustworthy pitch,
    /// but does not erase same-string confirmation. The worker uses this only
    /// for a bounded interruption; actual silence calls `clear_signal`.
    pub fn interrupt_signal(&mut self, status: TunerStatus) -> SessionReading {
        self.switch_candidate = None;
        self.empty_reading(status)
    }

    fn empty_reading(&self, status: TunerStatus) -> SessionReading {
        SessionReading {
            target_index: self
                .manual_target
                .or(self.active_target)
                .or(self.guided_target),
            note: None,
            frequency_hz: None,
            target_frequency_hz: None,
            cents: None,
            confidence: 0.0,
            status,
            is_complete: self.is_complete(),
        }
    }

    pub fn observe(&mut self, frequency_hz: f32, confidence: f32) -> Result<SessionReading> {
        if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
            return Err(TunerError::InvalidSession(
                "pitch confidence must be finite and 0..=1".into(),
            ));
        }
        if !frequency_hz.is_finite() || frequency_hz <= 0.0 {
            return Err(TunerError::InvalidFrequency);
        }
        if confidence < self.config.confidence_threshold {
            return Ok(self.clear_signal(TunerStatus::TooNoisy));
        }

        let (target_index, note, target_frequency_hz) = if let Some(tuning) = &self.tuning {
            let mut best_index = 0;
            let mut best_distance = f32::INFINITY;
            for (index, target) in tuning.targets.iter().enumerate() {
                let distance =
                    cents_between(frequency_hz, target.frequency(self.config.reference_pitch)?)?
                        .abs();
                if distance < best_distance {
                    best_index = index;
                    best_distance = distance;
                }
            }
            let index = if let Some(manual) = self.manual_target {
                manual
            } else if let Some(guided) = self.guided_target {
                let guided_distance = cents_between(
                    frequency_hz,
                    tuning.targets[guided].frequency(self.config.reference_pitch)?,
                )?
                .abs();
                if let Some(previous) = self.awaiting_from {
                    let previous_distance = cents_between(
                        frequency_hz,
                        tuning.targets[previous].frequency(self.config.reference_pitch)?,
                    )?
                    .abs();
                    if previous_distance < 100.0 && previous_distance <= guided_distance {
                        // Keep waiting without interpreting the previous note as
                        // silence. Identical unison course strings need a muted
                        // interval/new attack or an explicit manual selection.
                        self.streak = 0;
                        return Ok(self.empty_reading(TunerStatus::NoSignal));
                    }
                }
                self.awaiting_from = None;
                // Progress suggests the next string; it never locks AUTO to
                // that string. Keep the suggestion only when it is as plausible
                // as the closest pitch (including indistinguishable unisons).
                if best_distance + self.config.hysteresis_cents >= guided_distance {
                    guided
                } else {
                    best_index
                }
            } else if let Some(previous) = self.active_target {
                let previous_distance = cents_between(
                    frequency_hz,
                    tuning.targets[previous].frequency(self.config.reference_pitch)?,
                )?
                .abs();
                if best_distance + self.config.hysteresis_cents >= previous_distance {
                    previous
                } else {
                    best_index
                }
            } else {
                best_index
            };
            let target = &tuning.targets[index];
            (
                Some(index),
                target.note()?,
                target.frequency(self.config.reference_pitch)?,
            )
        } else {
            let reading = frequency_to_note(frequency_hz, self.config.reference_pitch.hz())?;
            let selected = if let Some(previous) = self.chromatic_note {
                let previous_frequency = previous.frequency(self.config.reference_pitch);
                if reading.cents.abs() + self.config.hysteresis_cents
                    >= cents_between(frequency_hz, previous_frequency)?.abs()
                {
                    previous
                } else {
                    reading.note
                }
            } else {
                reading.note
            };
            (
                None,
                selected,
                selected.frequency(self.config.reference_pitch),
            )
        };

        let fast_switch = std::mem::take(&mut self.confirmed_onset_switch);
        if !fast_switch
            && self.manual_target.is_none()
            && let (Some(previous), Some(candidate), Some(tuning)) =
                (self.active_target, target_index, self.tuning.as_ref())
            && previous != candidate
            && tuning.targets[previous].midi_note != tuning.targets[candidate].midi_note
        {
            let frames = match self.switch_candidate {
                Some((pending, frames)) if pending == candidate => frames.saturating_add(1),
                _ => 1,
            };
            self.switch_candidate = Some((candidate, frames));
            if frames < 3 {
                // Do not display an octave jump against the old string, or
                // claim the candidate before its identity is stable. A genuine
                // new string still acquires within three accepted estimates.
                return Ok(self.empty_reading(TunerStatus::Unstable));
            }
        }
        self.switch_candidate = None;
        if self.active_target != target_index
            || (target_index.is_none() && self.chromatic_note != Some(note))
        {
            self.streak = 0;
        }
        self.active_target = target_index;
        self.chromatic_note = Some(note);
        let cents = cents_between(frequency_hz, target_frequency_hz)?;
        let status = if cents.abs() <= self.config.tolerance_cents {
            self.streak = self.streak.saturating_add(1);
            if self.streak >= self.config.tuned_frames {
                TunerStatus::InTune
            } else {
                TunerStatus::Unstable
            }
        } else {
            self.streak = 0;
            if cents < 0.0 {
                TunerStatus::Flat
            } else {
                TunerStatus::Sharp
            }
        };
        if let Some(index) = target_index {
            self.states[index] = match status {
                TunerStatus::InTune => StringState::Tuned,
                TunerStatus::Flat => StringState::Flat,
                TunerStatus::Sharp => StringState::Sharp,
                _ => StringState::Active,
            };
        }
        let reading = SessionReading {
            target_index,
            note: Some(note),
            frequency_hz: Some(frequency_hz),
            target_frequency_hz: Some(target_frequency_hz),
            cents: Some(cents),
            confidence,
            status,
            is_complete: self.is_complete(),
        };
        if status == TunerStatus::InTune
            && self.config.auto_advance
            && self.manual_target.is_none()
            && let Some(completed) = target_index
        {
            self.guided_target = self
                .states
                .iter()
                .position(|state| *state != StringState::Tuned);
            self.awaiting_from = self.guided_target.and_then(|next| {
                let tuning = self.tuning.as_ref()?;
                (tuning.targets[completed].midi_note == tuning.targets[next].midi_note)
                    .then_some(completed)
            });
            // Keep the audible target and its confirmation streak. A different
            // pitched next string cannot be completed by this sustain; only a
            // unison partner needs to wait for a new onset or a muted interval.
        }
        Ok(reading)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TuningTarget;

    fn session(config: SessionConfig) -> TunerSession {
        let tuning = Tuning::new(
            "guitar",
            "Two strings",
            vec![
                TuningTarget::new("6", 40, ReferencePitch::default()).unwrap(),
                TuningTarget::new("5", 45, ReferencePitch::default()).unwrap(),
            ],
        )
        .unwrap();
        TunerSession::new(tuning, config).unwrap()
    }

    fn settle(session: &mut TunerSession, frequency: f32, confidence: f32) -> SessionReading {
        let mut reading = session.observe(frequency, confidence).unwrap();
        for _ in 0..session.config.tuned_frames.saturating_add(1) {
            reading = session.observe(frequency, confidence).unwrap();
        }
        reading
    }

    fn six_string_session() -> TunerSession {
        let reference = ReferencePitch::default();
        let targets = [40, 45, 50, 55, 59, 64]
            .into_iter()
            .enumerate()
            .map(|(index, midi)| {
                TuningTarget::new((6 - index).to_string(), midi, reference).unwrap()
            })
            .collect();
        TunerSession::new(
            Tuning::new("classical", "Nylon E Standard", targets).unwrap(),
            SessionConfig {
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn completion_requires_consecutive_confident_frames() {
        let mut session = session(SessionConfig::default());
        let frequency = Note::from_midi(40)
            .unwrap()
            .frequency(ReferencePitch::default());
        assert_eq!(
            session.observe(frequency, 0.95).unwrap().status,
            TunerStatus::Unstable
        );
        assert_eq!(
            session.observe(frequency, 0.2).unwrap().status,
            TunerStatus::TooNoisy
        );
        for _ in 0..2 {
            assert_ne!(
                session.observe(frequency, 0.95).unwrap().status,
                TunerStatus::InTune
            );
        }
        assert_eq!(
            session.observe(frequency, 0.95).unwrap().status,
            TunerStatus::InTune
        );
        assert!(!session.is_complete());
        let other = Note::from_midi(45)
            .unwrap()
            .frequency(ReferencePitch::default());
        settle(&mut session, other, 0.95);
        assert!(session.is_complete());
        session.clear_signal(TunerStatus::NoSignal);
        assert!(session.is_complete());
        session.reset_progress();
        assert!(!session.is_complete());
    }

    #[test]
    fn automatic_matching_has_hysteresis_and_guided_selection() {
        let mut session = session(SessionConfig::default());
        let reference = ReferencePitch::default();
        let e = Note::from_midi(40).unwrap().frequency(reference);
        assert_eq!(session.observe(e, 1.0).unwrap().target_index, Some(0));
        // Exactly between E2 and A2 is 250 cents from either string.
        let midpoint = e * 2.0_f32.powf(250.0 / 1200.0);
        assert_eq!(
            session
                .observe(midpoint * 2.0_f32.powf(2.0 / 1200.0), 1.0)
                .unwrap()
                .target_index,
            Some(0)
        );
        assert_eq!(
            settle(&mut session, midpoint * 2.0_f32.powf(10.0 / 1200.0), 1.0).target_index,
            Some(1)
        );
        session.select_target(Some(0)).unwrap();
        assert_eq!(session.observe(110.0, 1.0).unwrap().target_index, Some(0));
        assert!(session.select_target(Some(2)).is_err());
    }

    #[test]
    fn calibration_and_chromatic_boundaries_work() {
        let mut chromatic = TunerSession::chromatic(SessionConfig {
            reference_pitch: ReferencePitch::new(432.0).unwrap(),
            tuned_frames: 1,
            ..SessionConfig::default()
        })
        .unwrap();
        let result = chromatic.observe(432.0, 1.0).unwrap();
        assert_eq!(result.note.unwrap().to_string(), "A4");
        assert_eq!(result.cents, Some(0.0));
        assert!(!result.is_complete);
        assert!(chromatic.observe(f32::NAN, 1.0).is_err());
        assert!(chromatic.observe(432.0, 1.5).is_err());
    }

    #[test]
    fn manual_lock_never_advances_even_when_auto_advance_is_enabled() {
        let mut session = session(SessionConfig {
            tuned_frames: 1,
            auto_advance: true,
            ..SessionConfig::default()
        });
        session.select_target(Some(0)).unwrap();
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        assert_eq!(session.locked_target_index(), Some(0));
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        let other_string = session.observe(110.0, 1.0).unwrap();
        assert_eq!(other_string.target_index, Some(0));
        assert_eq!(other_string.note.unwrap().to_string(), "E2");
        assert_eq!(other_string.status, TunerStatus::Sharp);
        assert_eq!(session.locked_target_index(), Some(0));
        assert_eq!(session.string_states()[1], StringState::Untouched);
        assert!(!session.is_complete());
    }

    #[test]
    fn third_guitar_string_stays_locked_through_other_notes_and_fade_out() {
        let targets = [40, 45, 50, 55, 59, 64]
            .into_iter()
            .enumerate()
            .map(|(index, note)| {
                TuningTarget::new((6 - index).to_string(), note, ReferencePitch::default()).unwrap()
            })
            .collect();
        let tuning = Tuning::new("guitar-6", "E Standard", targets).unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                tuned_frames: 1,
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        session.select_target(Some(3)).unwrap();
        let g3 = Note::from_midi(55)
            .unwrap()
            .frequency(ReferencePitch::default());
        assert_eq!(
            session.observe(g3, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        for midi in [50, 59, 64, 40, 45, 54, 56] {
            let frequency = Note::from_midi(midi)
                .unwrap()
                .frequency(ReferencePitch::default());
            let reading = session.observe(frequency, 1.0).unwrap();
            assert_eq!(reading.target_index, Some(3));
            assert_eq!(reading.note.unwrap().to_string(), "G3");
            assert_eq!(reading.target_frequency_hz, Some(g3));
            assert_eq!(session.locked_target_index(), Some(3));
        }
        for status in [
            TunerStatus::NoSignal,
            TunerStatus::WeakSignal,
            TunerStatus::TooNoisy,
            TunerStatus::Unstable,
        ] {
            let reading = session.clear_signal(status);
            assert_eq!(reading.target_index, Some(3));
            assert_eq!(reading.note, None);
            assert_eq!(reading.frequency_hz, None);
            assert_eq!(session.locked_target_index(), Some(3));
        }
        assert_eq!(session.observe(110.0, 0.2).unwrap().target_index, Some(3));
        assert_eq!(session.locked_target_index(), Some(3));
        assert_eq!(session.observe(g3, 1.0).unwrap().target_index, Some(3));
        assert!(
            session
                .string_states()
                .iter()
                .enumerate()
                .all(|(index, state)| index == 3 || *state == StringState::Untouched)
        );
    }

    #[test]
    fn progress_reset_keeps_lock_and_selection_changes_restart_confirmation() {
        let mut session = session(SessionConfig {
            auto_advance: true,
            ..SessionConfig::default()
        });
        session.select_target(Some(0)).unwrap();
        for _ in 0..2 {
            assert_eq!(
                session.observe(82.40689, 1.0).unwrap().status,
                TunerStatus::Unstable
            );
        }
        session.select_target(Some(1)).unwrap();
        assert!(session.select_target(Some(2)).is_err());
        assert_eq!(session.locked_target_index(), Some(1));
        for _ in 0..2 {
            assert_eq!(
                session.observe(110.0, 1.0).unwrap().status,
                TunerStatus::Unstable
            );
        }
        assert_eq!(
            session.observe(110.0, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        session.reset_progress();
        assert_eq!(session.locked_target_index(), Some(1));
        assert_eq!(session.string_states(), [StringState::Untouched; 2]);
        let reading = session.observe(82.40689, 1.0).unwrap();
        assert_eq!(reading.target_index, Some(1));
        assert_eq!(reading.status, TunerStatus::Flat);
        assert_eq!(
            session.observe(110.0, 1.0).unwrap().status,
            TunerStatus::Unstable
        );
    }

    #[test]
    fn explicit_unlock_restores_free_automatic_target_detection() {
        let mut session = session(SessionConfig {
            tuned_frames: 1,
            auto_advance: false,
            ..SessionConfig::default()
        });
        session.select_target(Some(1)).unwrap();
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().target_index,
            Some(1)
        );
        session.select_target(None).unwrap();
        assert_eq!(session.locked_target_index(), None);
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().target_index,
            Some(0)
        );
        assert_eq!(settle(&mut session, 110.0, 1.0).target_index, Some(1));
        assert_eq!(session.locked_target_index(), None);
        session.clear_signal(TunerStatus::NoSignal);
        assert_eq!(settle(&mut session, 82.40689, 1.0).target_index, Some(0));
    }

    #[test]
    fn unlocked_guidance_never_assigns_previous_string_ring_to_the_next_string() {
        let mut session = session(SessionConfig {
            tuned_frames: 1,
            auto_advance: true,
            ..SessionConfig::default()
        });
        let first = session.observe(82.40689, 1.0).unwrap();
        assert_eq!(first.target_index, Some(0));
        assert_eq!(first.status, TunerStatus::InTune);
        assert_eq!(session.locked_target_index(), None);
        for _ in 0..3 {
            let ringing = session.observe(82.40689, 1.0).unwrap();
            assert_eq!(ringing.target_index, Some(0));
            assert_eq!(ringing.status, TunerStatus::InTune);
            assert_eq!(ringing.frequency_hz, Some(82.40689));
            assert_eq!(session.string_states()[1], StringState::Untouched);
        }
        let next = settle(&mut session, 110.0, 1.0);
        assert_eq!(next.target_index, Some(1));
        assert_eq!(next.status, TunerStatus::InTune);
        assert!(next.is_complete);
        assert_eq!(session.locked_target_index(), None);
    }

    #[test]
    fn six_string_auto_keeps_clean_low_e_live_after_confirmation() {
        let reference = ReferencePitch::default();
        let targets = [40, 45, 50, 55, 59, 64]
            .into_iter()
            .enumerate()
            .map(|(index, midi)| {
                TuningTarget::new((6 - index).to_string(), midi, reference).unwrap()
            })
            .collect();
        let tuning = Tuning::new("classical", "Nylon E Standard", targets).unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let low_e = Note::from_midi(40).unwrap().frequency(reference);
        for frame in 0..80 {
            let hz = low_e * (if frame % 2 == 0 { -1.0_f32 } else { 1.0 } / 1200.0).exp2();
            let reading = session.observe(hz, 0.99).unwrap();
            assert_eq!(reading.target_index, Some(0));
            assert_eq!(reading.note.unwrap().to_string(), "E2");
            assert_eq!(reading.frequency_hz, Some(hz));
            assert!(reading.cents.unwrap().abs() < 1.01);
            if frame >= 2 {
                assert_eq!(reading.status, TunerStatus::InTune);
                assert_eq!(session.string_states()[0], StringState::Tuned);
                assert_eq!(session.guided_target, Some(1));
            }
            assert!(
                session.string_states()[1..]
                    .iter()
                    .all(|state| *state == StringState::Untouched)
            );
        }
        // Losing the live pitch does not claim the guided A2 is now audible.
        let silent = session.clear_signal(TunerStatus::NoSignal);
        assert_eq!(silent.target_index, Some(0));
        assert_eq!(silent.frequency_hz, None);
        assert_eq!(session.locked_target_index(), None);
    }

    #[test]
    fn explicit_lock_overrides_pending_guided_progression_and_reset_clears_guidance() {
        let mut session = session(SessionConfig {
            tuned_frames: 1,
            auto_advance: true,
            ..SessionConfig::default()
        });
        session.observe(82.40689, 1.0).unwrap();
        assert_eq!(
            session.clear_signal(TunerStatus::NoSignal).target_index,
            Some(0)
        );
        session.select_target(Some(0)).unwrap();
        let locked = session.observe(82.40689, 1.0).unwrap();
        assert_eq!(locked.target_index, Some(0));
        assert_eq!(locked.status, TunerStatus::InTune);
        assert_eq!(session.locked_target_index(), Some(0));
        assert_eq!(session.observe(110.0, 1.0).unwrap().target_index, Some(0));
        session.select_target(None).unwrap();
        session.reset_progress();
        assert_eq!(session.locked_target_index(), None);
        assert_eq!(session.observe(110.0, 1.0).unwrap().target_index, Some(1));
        assert_eq!(
            session.clear_signal(TunerStatus::NoSignal).target_index,
            Some(1)
        );
        session.reset_progress();
        assert_eq!(
            session.clear_signal(TunerStatus::NoSignal).target_index,
            None
        );
    }

    #[test]
    fn guided_unison_courses_require_new_attack_after_previous_string() {
        let tuning = Tuning::new(
            "unison",
            "Paired strings",
            vec![
                TuningTarget::new("2 · 1", 59, ReferencePitch::default()).unwrap(),
                TuningTarget::new("2 · 2", 59, ReferencePitch::default()).unwrap(),
            ],
        )
        .unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                tuned_frames: 1,
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let frequency = Note::from_midi(59)
            .unwrap()
            .frequency(ReferencePitch::default());
        assert_eq!(
            session.observe(frequency, 1.0).unwrap().target_index,
            Some(0)
        );
        let ringing = session.observe(frequency, 1.0).unwrap();
        assert_eq!(ringing.target_index, Some(0));
        assert_eq!(ringing.status, TunerStatus::NoSignal);
        assert!(!ringing.is_complete);
        session.clear_signal(TunerStatus::NoSignal);
        let next_attack = session.observe(frequency, 1.0).unwrap();
        assert_eq!(next_attack.target_index, Some(1));
        assert_eq!(next_attack.status, TunerStatus::InTune);
        assert!(next_attack.is_complete);
    }

    #[test]
    fn automatic_detection_can_revisit_a_completed_string_after_guidance_moves_on() {
        let reference = ReferencePitch::default();
        let targets = [40, 45, 50, 55, 59, 64]
            .into_iter()
            .enumerate()
            .map(|(index, midi)| {
                TuningTarget::new((6 - index).to_string(), midi, reference).unwrap()
            })
            .collect();
        let tuning = Tuning::new("classical", "Nylon E Standard", targets).unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        for (index, midi) in [(0, 40), (1, 45), (0, 40), (5, 64)] {
            // AUTO must follow the actual new pluck, including a completed
            // string or a string skipped ahead of the suggested next one.
            session.begin_pluck();
            let frequency = Note::from_midi(midi).unwrap().frequency(reference);
            if session.active_target != Some(index) && session.active_target.is_some() {
                for _ in 0..2 {
                    let pending = session.observe(frequency, 0.99).unwrap();
                    assert_eq!(pending.frequency_hz, None);
                    assert_eq!(pending.cents, None);
                }
            }
            for frame in 0..3 {
                let reading = session.observe(frequency, 0.99).unwrap();
                assert_eq!(reading.target_index, Some(index));
                assert_eq!(reading.note, Some(Note::from_midi(midi).unwrap()));
                assert!(reading.cents.unwrap().abs() < 0.01);
                if frame == 2 {
                    assert_eq!(reading.status, TunerStatus::InTune);
                }
            }
        }
        assert_eq!(session.locked_target_index(), None);
        assert_eq!(session.string_states()[2], StringState::Untouched);
    }

    #[test]
    fn only_an_explicit_lock_can_compare_low_e_to_the_d_string() {
        let reference = ReferencePitch::default();
        let targets = [40, 45, 50, 55, 59, 64]
            .into_iter()
            .enumerate()
            .map(|(index, midi)| {
                TuningTarget::new((6 - index).to_string(), midi, reference).unwrap()
            })
            .collect();
        let tuning = Tuning::new("classical", "Nylon E Standard", targets).unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                tuned_frames: 1,
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let low_e = Note::from_midi(40).unwrap().frequency(reference);
        session.select_target(Some(2)).unwrap();
        let locked = session.observe(low_e, 0.99).unwrap();
        assert_eq!(locked.note.unwrap().to_string(), "D3");
        assert!((locked.cents.unwrap() + 1000.0).abs() < 0.01);
        session.select_target(None).unwrap();
        let automatic = session.observe(low_e, 0.99).unwrap();
        assert_eq!(automatic.target_index, Some(0));
        assert_eq!(automatic.note.unwrap().to_string(), "E2");
        assert!(automatic.cents.unwrap().abs() < 0.01);
    }

    #[test]
    fn fresh_pluck_keeps_same_string_confirmation_and_an_explicit_lock() {
        let mut session = session(SessionConfig {
            auto_advance: true,
            ..SessionConfig::default()
        });
        session.select_target(Some(0)).unwrap();
        for _ in 0..3 {
            session.observe(82.40689, 1.0).unwrap();
        }
        assert_eq!(session.string_states()[0], StringState::Tuned);
        session.begin_pluck();
        assert_eq!(session.locked_target_index(), Some(0));
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        assert_eq!(session.observe(110.0, 1.0).unwrap().target_index, Some(0));
        assert_eq!(session.string_states()[1], StringState::Untouched);
        assert_eq!(session.locked_target_index(), Some(0));
    }

    #[test]
    fn repeated_same_string_plucks_keep_progress_while_the_peg_moves() {
        let mut session = six_string_session();
        let low_e = Note::from_midi(40)
            .unwrap()
            .frequency(ReferencePitch::default());
        for (frame, cents) in [-18.0_f32, -12.0, -5.0, -2.0, -1.0, 0.0, 1.0, -1.0]
            .into_iter()
            .enumerate()
        {
            let before = session.string_states().to_vec();
            let attack = session.interrupt_signal(TunerStatus::Unstable);
            assert_eq!(attack.frequency_hz, None);
            assert_eq!(attack.cents, None);
            if frame > 0 {
                assert_eq!(attack.target_index, Some(0));
            }
            assert_eq!(session.string_states(), before);
            session.begin_pluck();
            let frequency = low_e * (cents / 1200.0).exp2();
            let reading = session.observe(frequency, 0.99).unwrap();
            assert_eq!(reading.target_index, Some(0));
            assert!((reading.cents.unwrap() - cents).abs() < 0.01);
            assert_eq!(reading.frequency_hz, Some(frequency));
            assert_eq!(
                reading.status,
                match frame {
                    0..=2 => TunerStatus::Flat,
                    3..=4 => TunerStatus::Unstable,
                    _ => TunerStatus::InTune,
                }
            );
            assert_eq!(session.string_states()[1], StringState::Untouched);
        }
        assert_eq!(session.guided_target, Some(1));
        // Even after completion, the next-string hint is not a detection.
        let next_attack = session.interrupt_signal(TunerStatus::Unstable);
        assert_eq!(next_attack.target_index, Some(0));
        assert_eq!(session.string_states()[0], StringState::Tuned);
        session.begin_pluck();
        assert_eq!(
            session.observe(low_e, 0.99).unwrap().status,
            TunerStatus::InTune
        );
    }

    #[test]
    fn automatic_target_rejects_short_high_e_low_e_and_a_string_flashes() {
        let mut session = six_string_session();
        let reference = ReferencePitch::default();
        let low_e = Note::from_midi(40).unwrap().frequency(reference);
        let high_e = Note::from_midi(64).unwrap().frequency(reference);
        settle(&mut session, low_e, 0.99);

        for (midi, frames) in [(64, 2), (45, 1), (64, 1), (45, 2)] {
            let transient = Note::from_midi(midi).unwrap().frequency(reference);
            for _ in 0..frames {
                let reading = session.observe(transient, 0.99).unwrap();
                assert_eq!(reading.target_index, Some(0));
                assert_eq!(reading.status, TunerStatus::Unstable);
                assert_eq!(reading.frequency_hz, None);
                assert_eq!(reading.cents, None);
                assert!(
                    session.string_states()[1..]
                        .iter()
                        .all(|s| *s == StringState::Untouched)
                );
            }
            let recovery = session.observe(low_e, 0.99).unwrap();
            assert_eq!(recovery.target_index, Some(0));
            assert_eq!(recovery.status, TunerStatus::InTune);
        }

        assert_eq!(settle(&mut session, high_e, 0.99).target_index, Some(5));
        for _ in 0..2 {
            let transient = session.observe(low_e, 0.99).unwrap();
            assert_eq!(transient.target_index, Some(5));
            assert_eq!(transient.frequency_hz, None);
        }
        let recovery = session.observe(high_e, 0.99).unwrap();
        assert_eq!(recovery.target_index, Some(5));
        assert_eq!(recovery.status, TunerStatus::InTune);
    }

    #[test]
    fn sustained_new_strings_switch_without_folding_octaves_into_old_targets() {
        let mut session = six_string_session();
        let reference = ReferencePitch::default();
        let low_e = Note::from_midi(40).unwrap().frequency(reference);
        settle(&mut session, low_e, 0.99);
        for (target, midi) in [(5, 64), (1, 45), (0, 40), (5, 64)] {
            let previous = session.active_target;
            let frequency = Note::from_midi(midi).unwrap().frequency(reference);
            session.begin_pluck();
            for _ in 0..2 {
                let pending = session.observe(frequency, 0.99).unwrap();
                assert_eq!(pending.target_index, previous);
                assert_eq!(pending.frequency_hz, None);
                assert_eq!(pending.cents, None);
            }
            let acquired = session.observe(frequency, 0.99).unwrap();
            assert_eq!(acquired.target_index, Some(target));
            assert_eq!(i16::from(acquired.note.unwrap().midi()), midi);
            assert_eq!(acquired.frequency_hz, Some(frequency));
            assert!(acquired.cents.unwrap().abs() < 0.01);
            assert_eq!(
                settle(&mut session, frequency, 0.99).status,
                TunerStatus::InTune
            );
        }
    }

    #[test]
    fn silence_keeps_the_last_string_but_requires_fresh_tuning_confirmation() {
        let mut session = six_string_session();
        let low_e = Note::from_midi(40)
            .unwrap()
            .frequency(ReferencePitch::default());
        settle(&mut session, low_e, 0.99);
        for status in [
            TunerStatus::NoSignal,
            TunerStatus::WeakSignal,
            TunerStatus::TooNoisy,
        ] {
            let empty = session.clear_signal(status);
            assert_eq!(empty.target_index, Some(0));
            assert_eq!(empty.frequency_hz, None);
            assert_eq!(empty.cents, None);
            assert_eq!(empty.status, status);
        }
        session.begin_pluck();
        assert_eq!(
            session.observe(low_e, 0.99).unwrap().status,
            TunerStatus::Unstable
        );
        assert_eq!(
            session.observe(low_e, 0.99).unwrap().status,
            TunerStatus::Unstable
        );
        assert_eq!(
            session.observe(low_e, 0.99).unwrap().status,
            TunerStatus::InTune
        );
    }

    #[test]
    fn onset_releases_unison_guard_without_reusing_previous_strings_confirmation() {
        let reference = ReferencePitch::default();
        let frequency = Note::from_midi(59).unwrap().frequency(reference);
        let tuning = Tuning::new(
            "unison",
            "Paired strings",
            vec![
                TuningTarget::new("2 · 1", 59, reference).unwrap(),
                TuningTarget::new("2 · 2", 59, reference).unwrap(),
            ],
        )
        .unwrap();
        let mut session = TunerSession::new(
            tuning,
            SessionConfig {
                auto_advance: true,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        for _ in 0..3 {
            session.observe(frequency, 0.99).unwrap();
        }
        let ringing = session.observe(frequency, 0.99).unwrap();
        assert_eq!(ringing.target_index, Some(0));
        assert_eq!(ringing.frequency_hz, None);
        session.interrupt_signal(TunerStatus::Unstable);
        assert!(session.awaiting_from.is_some());
        session.begin_pluck();
        for _ in 0..2 {
            let next = session.observe(frequency, 0.99).unwrap();
            assert_eq!(next.target_index, Some(1));
            assert_eq!(next.status, TunerStatus::Unstable);
            assert!(!next.is_complete);
        }
        let completed = session.observe(frequency, 0.99).unwrap();
        assert_eq!(completed.status, TunerStatus::InTune);
        assert!(completed.is_complete);
    }
}
