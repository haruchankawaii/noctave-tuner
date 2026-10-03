use serde::{Deserialize, Serialize};

use crate::{Result, TunerError};

/// Scientific pitch notation uses C4 for middle C and A4 for MIDI note 69.
/// Deserialization preserves the MIDI range invariant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i16", into = "i16")]
pub struct Note(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum NoteNaming {
    #[default]
    Sharps,
    Flats,
}

/// Reference frequency for A4. All target calculations use this calibration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f32", into = "f32")]
pub struct ReferencePitch(f32);

impl ReferencePitch {
    pub fn new(hz: f32) -> Result<Self> {
        if !hz.is_finite() || !(1.0..=20_000.0).contains(&hz) {
            return Err(TunerError::InvalidReference);
        }
        Ok(Self(hz))
    }

    pub const fn hz(self) -> f32 {
        self.0
    }
}

impl Default for ReferencePitch {
    fn default() -> Self {
        Self(440.0)
    }
}

impl TryFrom<f32> for ReferencePitch {
    type Error = TunerError;

    fn try_from(value: f32) -> Result<Self> {
        Self::new(value)
    }
}

impl From<ReferencePitch> for f32 {
    fn from(value: ReferencePitch) -> Self {
        value.hz()
    }
}

impl Note {
    pub fn from_midi(midi: i16) -> Result<Self> {
        if !(0..=127).contains(&midi) {
            return Err(TunerError::InvalidMidi(midi));
        }
        Ok(Self(midi as u8))
    }

    pub const fn midi(self) -> u8 {
        self.0
    }

    pub const fn octave(self) -> i8 {
        (self.0 / 12) as i8 - 1
    }

    pub fn name(self, naming: NoteNaming) -> String {
        let names = match naming {
            NoteNaming::Sharps => [
                "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
            ],
            NoteNaming::Flats => [
                "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
            ],
        };
        format!("{}{}", names[usize::from(self.0 % 12)], self.octave())
    }

    pub fn frequency(self, reference: ReferencePitch) -> f32 {
        (f64::from(reference.hz()) * 2.0_f64.powf((f64::from(self.0) - 69.0) / 12.0)) as f32
    }

    /// Accepts scientific notation such as `E2`, `F#3`, `Bb1`, or `C-1`.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let mut chars = text.chars();
        let base = match chars.next().map(|c| c.to_ascii_uppercase()) {
            Some('C') => 0,
            Some('D') => 2,
            Some('E') => 4,
            Some('F') => 5,
            Some('G') => 7,
            Some('A') => 9,
            Some('B') => 11,
            _ => return Err(TunerError::InvalidNote(text.to_owned())),
        };
        let tail = chars.as_str();
        let (accidental, octave_text) = if let Some(rest) = tail.strip_prefix('#') {
            (1, rest)
        } else if let Some(rest) = tail.strip_prefix('♯') {
            (1, rest)
        } else if let Some(rest) = tail.strip_prefix('b') {
            (-1, rest)
        } else if let Some(rest) = tail.strip_prefix('♭') {
            (-1, rest)
        } else {
            (0, tail)
        };
        let octave: i16 = octave_text
            .parse()
            .map_err(|_| TunerError::InvalidNote(text.to_owned()))?;
        // Use a wide type before conversion to avoid overflow on malicious input.
        let midi = (i32::from(octave) + 1) * 12 + base + accidental;
        if !(0..=127).contains(&midi) {
            return Err(TunerError::InvalidNote(text.to_owned()));
        }
        Self::from_midi(midi as i16)
    }
}

impl std::str::FromStr for Note {
    type Err = TunerError;

    fn from_str(text: &str) -> Result<Self> {
        Self::parse(text)
    }
}

impl std::fmt::Display for Note {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name(NoteNaming::Sharps))
    }
}

impl TryFrom<i16> for Note {
    type Error = TunerError;

    fn try_from(value: i16) -> Result<Self> {
        Self::from_midi(value)
    }
}

impl From<Note> for i16 {
    fn from(value: Note) -> Self {
        i16::from(value.midi())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteReading {
    pub note: Note,
    pub frequency_hz: f32,
    pub target_frequency_hz: f32,
    pub cents: f32,
}

pub fn cents_between(frequency_hz: f32, target_frequency_hz: f32) -> Result<f32> {
    if !frequency_hz.is_finite()
        || !target_frequency_hz.is_finite()
        || frequency_hz <= 0.0
        || target_frequency_hz <= 0.0
    {
        return Err(TunerError::InvalidFrequency);
    }
    Ok((1200.0 * (f64::from(frequency_hz) / f64::from(target_frequency_hz)).log2()) as f32)
}

pub fn note_to_frequency(midi: i16, reference_hz: f32) -> Result<f32> {
    Ok(Note::from_midi(midi)?.frequency(ReferencePitch::new(reference_hz)?))
}

pub fn frequency_to_note(frequency_hz: f32, reference_hz: f32) -> Result<NoteReading> {
    if !frequency_hz.is_finite() || frequency_hz <= 0.0 {
        return Err(TunerError::InvalidFrequency);
    }
    let reference = ReferencePitch::new(reference_hz)?;
    let midi = (69.0 + 12.0 * (f64::from(frequency_hz) / f64::from(reference.hz())).log2()).round();
    if !(0.0..=127.0).contains(&midi) {
        return Err(TunerError::InvalidFrequency);
    }
    let note = Note::from_midi(midi as i16)?;
    let target_frequency_hz = note.frequency(reference);
    Ok(NoteReading {
        note,
        frequency_hz,
        target_frequency_hz,
        cents: cents_between(frequency_hz, target_frequency_hz)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_reference_octaves_and_guitar_note() {
        assert_eq!(
            frequency_to_note(440.0, 440.0).unwrap().note.to_string(),
            "A4"
        );
        assert_eq!(
            frequency_to_note(220.0, 440.0).unwrap().note.to_string(),
            "A3"
        );
        let low_e = frequency_to_note(82.4069, 440.0).unwrap();
        assert_eq!(low_e.note.to_string(), "E2");
        assert!(low_e.cents.abs() < 0.001);
        assert_eq!(frequency_to_note(432.0, 432.0).unwrap().cents, 0.0);
        assert!((frequency_to_note(440.0, 432.0).unwrap().cents - 31.76665).abs() < 0.001);
    }

    #[test]
    fn parses_enharmonics_and_every_midi_round_trips() {
        assert_eq!(Note::parse("F#3").unwrap(), Note::parse("Gb3").unwrap());
        assert_eq!(Note::parse("B#3").unwrap(), Note::parse("C4").unwrap());
        assert_eq!(Note::parse("Cb4").unwrap(), Note::parse("B3").unwrap());
        for midi in 0..=127 {
            let note = Note::from_midi(midi).unwrap();
            for naming in [NoteNaming::Sharps, NoteNaming::Flats] {
                assert_eq!(Note::parse(&note.name(naming)).unwrap(), note);
            }
            let reading =
                frequency_to_note(note.frequency(ReferencePitch::default()), 440.0).unwrap();
            assert_eq!(reading.note, note);
            assert!(reading.cents.abs() < 0.001);
        }
    }

    #[test]
    fn rejects_invalid_user_values_including_deserialization() {
        for value in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(frequency_to_note(value, 440.0).is_err());
            assert!(ReferencePitch::new(value).is_err());
        }
        for note in ["", "E", "H2", "E20000", "C-2", "G#9", "440"] {
            assert!(Note::parse(note).is_err(), "{note}");
        }
        assert!(serde_json::from_str::<Note>("128").is_err());
        assert!(serde_json::from_str::<ReferencePitch>("0").is_err());
        assert!((cents_between(880.0, 440.0).unwrap() - 1200.0).abs() < 0.001);
        assert!(cents_between(440.0, 880.0).unwrap() < 0.0);
    }
}
