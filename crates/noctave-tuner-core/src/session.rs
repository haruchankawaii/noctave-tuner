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
    streak: u16,
    chromatic_note: Option<Note>,
    // Auto-advance waits for the newly selected string rather than reinterpreting
    // the previous string's still-ringing note as an extremely flat next string.
    awaiting_new_string: bool,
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
            streak: 0,
            chromatic_note: None,
            awaiting_new_string: false,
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
            streak: 0,
            chromatic_note: None,
            awaiting_new_string: false,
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

    /// `None` returns to automatic closest-string detection.
    pub fn select_target(&mut self, index: Option<usize>) -> Result<()> {
        if let Some(index) = index
            && index >= self.states.len()
        {
            return Err(TunerError::InvalidTargetIndex(index));
        }
        self.manual_target = index;
        self.active_target = index;
        self.streak = 0;
        self.awaiting_new_string = false;
        Ok(())
    }

    pub fn reset_progress(&mut self) {
        self.states.fill(StringState::Untouched);
        self.active_target = self.manual_target;
        self.chromatic_note = None;
        self.streak = 0;
        self.awaiting_new_string = false;
    }

    pub fn clear_signal(&mut self, status: TunerStatus) -> SessionReading {
        self.streak = 0;
        // After silence, automatic detection starts fresh; completed progress remains.
        self.active_target = self.manual_target;
        self.chromatic_note = None;
        SessionReading {
            target_index: self.manual_target,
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
                if self.awaiting_new_string && best_index != manual && best_distance < 100.0 {
                    return Ok(self.clear_signal(TunerStatus::NoSignal));
                }
                self.awaiting_new_string = false;
                manual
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
            && self.manual_target.is_some()
            && let Some(next) = self
                .states
                .iter()
                .position(|state| *state != StringState::Tuned)
        {
            self.manual_target = Some(next);
            self.active_target = Some(next);
            self.awaiting_new_string = true;
            self.streak = 0;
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
        for _ in 0..3 {
            session.observe(other, 0.95).unwrap();
        }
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
            session
                .observe(midpoint * 2.0_f32.powf(10.0 / 1200.0), 1.0)
                .unwrap()
                .target_index,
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
    fn auto_advance_does_not_mark_still_ringing_previous_string_as_next() {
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
        assert_eq!(
            session.observe(82.40689, 1.0).unwrap().status,
            TunerStatus::NoSignal
        );
        assert_eq!(
            session.observe(110.0, 1.0).unwrap().status,
            TunerStatus::InTune
        );
        assert!(session.is_complete());
    }
}
