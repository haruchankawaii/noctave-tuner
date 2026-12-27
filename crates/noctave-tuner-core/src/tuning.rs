use serde::{Deserialize, Serialize};

use crate::{Note, ReferencePitch, Result, TunerError};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TuningTarget {
    pub label: String,
    pub midi_note: i16,
    /// Cached display frequency; sessions derive their frequencies from MIDI and calibration.
    pub frequency_hz: f32,
}

impl TuningTarget {
    pub fn new(
        label: impl Into<String>,
        midi_note: i16,
        reference: ReferencePitch,
    ) -> Result<Self> {
        let target = Self {
            label: label.into(),
            midi_note,
            frequency_hz: Note::from_midi(midi_note)?.frequency(reference),
        };
        target.validate()?;
        Ok(target)
    }

    pub fn note(&self) -> Result<Note> {
        Note::from_midi(self.midi_note)
    }

    pub fn frequency(&self, reference: ReferencePitch) -> Result<f32> {
        Ok(self.note()?.frequency(reference))
    }

    pub fn validate(&self) -> Result<()> {
        self.note()?;
        if self.label.trim().is_empty() || self.label.chars().count() > 80 {
            return Err(TunerError::InvalidTuning(
                "target label must have 1..=80 characters".into(),
            ));
        }
        if !self.frequency_hz.is_finite() || self.frequency_hz <= 0.0 {
            return Err(TunerError::InvalidFrequency);
        }
        let implied_reference =
            self.frequency_hz / self.note()?.frequency(ReferencePitch::default()) * 440.0;
        ReferencePitch::new(implied_reference)?;
        Ok(())
    }
}

/// Paired strings retain a course label for the guided 12-string workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StringCourse {
    pub name: String,
    pub strings: Vec<TuningTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    pub id: String,
    pub name: String,
    /// Low-to-high for most instruments; re-entrant tunings preserve physical string order.
    pub targets: Vec<TuningTarget>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub courses: Vec<StringCourse>,
    /// Optional instrument identifier for custom tunings so they retain the
    /// right headstock visual and detection profile instead of falling back to Chromatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument_id: Option<String>,
}

impl Tuning {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        targets: Vec<TuningTarget>,
    ) -> Result<Self> {
        let tuning = Self {
            id: id.into(),
            name: name.into(),
            targets,
            courses: Vec::new(),
            instrument_id: None,
        };
        tuning.validate()?;
        Ok(tuning)
    }

    pub fn with_instrument(mut self, instrument_id: impl Into<String>) -> Result<Self> {
        let id = instrument_id.into();
        if id.trim().is_empty() || id.chars().count() > 80 {
            return Err(TunerError::InvalidTuning(
                "instrument_id must have 1..=80 characters".into(),
            ));
        }
        self.instrument_id = Some(id);
        self.validate()?;
        Ok(self)
    }

    pub fn with_courses(mut self, courses: Vec<StringCourse>) -> Result<Self> {
        self.courses = courses;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<()> {
        for (field, text) in [("id", &self.id), ("name", &self.name)] {
            if text.trim().is_empty() || text.chars().count() > 200 {
                return Err(TunerError::InvalidTuning(format!(
                    "{field} must have 1..=200 characters"
                )));
            }
        }
        if let Some(instrument_id) = &self.instrument_id
            && (instrument_id.trim().is_empty() || instrument_id.chars().count() > 80)
        {
            return Err(TunerError::InvalidTuning(
                "instrument_id must have 1..=80 characters".into(),
            ));
        }
        if self.targets.is_empty() || self.targets.len() > 32 {
            return Err(TunerError::InvalidTuning(
                "tuning must contain 1..=32 targets".into(),
            ));
        }
        let mut reference_hz: Option<f32> = None;
        for target in &self.targets {
            target.validate()?;
            let implied =
                target.frequency_hz / target.note()?.frequency(ReferencePitch::default()) * 440.0;
            if reference_hz.is_some_and(|first| (first - implied).abs() > 0.02) {
                return Err(TunerError::InvalidTuning(
                    "target frequencies use inconsistent A4 calibration".into(),
                ));
            }
            reference_hz = Some(implied);
        }
        if !self.courses.is_empty() {
            for course in &self.courses {
                if course.name.trim().is_empty()
                    || course.name.chars().count() > 80
                    || course.strings.len() != 2
                {
                    return Err(TunerError::InvalidTuning(
                        "a course needs a name and exactly two strings".into(),
                    ));
                }
            }
            if !self
                .courses
                .iter()
                .flat_map(|course| &course.strings)
                .eq(self.targets.iter())
            {
                return Err(TunerError::InvalidTuning(
                    "course strings must match targets in course order".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn recalibrated(&self, reference: ReferencePitch) -> Result<Self> {
        self.validate()?;
        let mut tuning = self.clone();
        for target in &mut tuning.targets {
            target.frequency_hz = target.frequency(reference)?;
        }
        for course in &mut tuning.courses {
            for target in &mut course.strings {
                target.frequency_hz = target.frequency(reference)?;
            }
        }
        tuning.validate()?;
        Ok(tuning)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_round_trip_and_calibration_preserve_notes() {
        let tuning = Tuning::new(
            "custom-1",
            "My tuning",
            vec![
                TuningTarget::new("6", 36, ReferencePitch::default()).unwrap(),
                TuningTarget::new("1", 62, ReferencePitch::default()).unwrap(),
            ],
        )
        .unwrap();
        let json = serde_json::to_string(&tuning).unwrap();
        assert_eq!(serde_json::from_str::<Tuning>(&json).unwrap(), tuning);
        let calibrated = tuning
            .recalibrated(ReferencePitch::new(432.0).unwrap())
            .unwrap();
        assert_eq!(calibrated.targets[0].midi_note, 36);
        assert!(
            (calibrated.targets[0].frequency_hz / tuning.targets[0].frequency_hz - 432.0 / 440.0)
                .abs()
                < 0.0001
        );
    }

    #[test]
    fn refuses_empty_or_inconsistent_custom_targets() {
        assert!(Tuning::new("custom", "Empty", vec![]).is_err());
        assert!(TuningTarget::new("1", 128, ReferencePitch::default()).is_err());
        assert!(
            Tuning::new(
                "custom",
                "Mixed",
                vec![
                    TuningTarget::new("1", 40, ReferencePitch::default()).unwrap(),
                    TuningTarget::new("2", 45, ReferencePitch::new(432.0).unwrap()).unwrap(),
                ]
            )
            .is_err()
        );
    }
}
