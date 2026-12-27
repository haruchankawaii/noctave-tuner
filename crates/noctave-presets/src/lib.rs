//! Free built-in tunings and validated custom tuning helpers.

use noctave_instruments::InstrumentKind;
use noctave_tuner_core::{Note, ReferencePitch, Result, StringCourse, Tuning, TuningTarget};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub instrument: InstrumentKind,
    pub tuning: Tuning,
}

impl Preset {
    pub fn validate(&self) -> Result<()> {
        self.tuning.validate()?;
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(noctave_tuner_core::TunerError::InvalidTuning(
                "preset needs an id and name".into(),
            ));
        }
        Ok(())
    }
}

/// Targets preserve physical string order, including re-entrant ukulele and banjo.
pub fn custom_tuning(
    id: &str,
    name: &str,
    notes: &[&str],
    reference: ReferencePitch,
) -> Result<Tuning> {
    let targets = notes
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let note = Note::parse(text)?;
            TuningTarget::new(
                format!("{}", notes.len() - index),
                i16::from(note),
                reference,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Tuning::new(id, name, targets)
}

fn preset(kind: InstrumentKind, slug: &str, name: &str, midi: &[i16]) -> Preset {
    let id = format!("{}-{slug}", kind.id());
    let targets = midi
        .iter()
        .enumerate()
        .map(|(index, note)| {
            TuningTarget::new(
                format!("{}", midi.len() - index),
                *note,
                ReferencePitch::default(),
            )
            .expect("built-in MIDI targets are valid")
        })
        .collect();
    Preset {
        id: id.clone(),
        name: name.into(),
        instrument: kind,
        tuning: Tuning::new(id, name, targets).expect("built-in tuning is valid"),
    }
}

fn shifted(kind: InstrumentKind, slug: &str, name: &str, base: &[i16], semitones: i16) -> Preset {
    preset(
        kind,
        slug,
        name,
        &base.iter().map(|midi| midi + semitones).collect::<Vec<_>>(),
    )
}

fn courses(kind: InstrumentKind, slug: &str, name: &str, pairs: &[[i16; 2]]) -> Preset {
    let id = format!("{}-{slug}", kind.id());
    let string_courses: Vec<_> = pairs
        .iter()
        .enumerate()
        .map(|(index, pair)| {
            let course = pairs.len() - index;
            let strings = pair
                .iter()
                .enumerate()
                .map(|(string, midi)| {
                    let label = if pair[0] != pair[1] {
                        if *midi == pair[0].max(pair[1]) {
                            format!("{course} · oct")
                        } else {
                            format!("{course} · main")
                        }
                    } else {
                        format!("{course} · {}", string + 1)
                    };
                    TuningTarget::new(label, *midi, ReferencePitch::default())
                        .expect("built-in course target is valid")
                })
                .collect();
            StringCourse {
                name: format!("Course {course}"),
                strings,
            }
        })
        .collect();
    let targets = string_courses
        .iter()
        .flat_map(|course| course.strings.clone())
        .collect();
    Preset {
        id: id.clone(),
        name: name.into(),
        instrument: kind,
        tuning: Tuning::new(id, name, targets)
            .expect("built-in tuning is valid")
            .with_courses(string_courses)
            .expect("built-in courses are valid"),
    }
}

/// No preset is gated by a purchase. Chromatic mode has no fixed target preset.
pub fn built_in_presets() -> Vec<Preset> {
    use InstrumentKind::*;
    let mut out = Vec::new();
    let guitar = [40, 45, 50, 55, 59, 64];
    for (slug, name, shift) in [
        ("e-standard", "E Standard", 0),
        ("eb-standard", "Eb Standard", -1),
        ("d-standard", "D Standard", -2),
        ("c-sharp-standard", "C# Standard", -3),
        ("c-standard", "C Standard", -4),
    ] {
        out.push(shifted(ElectricGuitar6, slug, name, &guitar, shift));
    }
    let drop_d = [38, 45, 50, 55, 59, 64];
    for (slug, name, shift) in [
        ("drop-d", "Drop D", 0),
        ("drop-c-sharp", "Drop C#", -1),
        ("drop-c", "Drop C", -2),
        ("drop-b", "Drop B", -3),
        ("drop-a", "Drop A", -5),
    ] {
        out.push(shifted(ElectricGuitar6, slug, name, &drop_d, shift));
    }
    for (slug, name, notes) in [
        ("dadgad", "DADGAD", [38, 45, 50, 55, 57, 62]),
        ("open-d", "Open D", [38, 45, 50, 54, 57, 62]),
        ("open-e", "Open E", [40, 47, 52, 56, 59, 64]),
        ("open-g", "Open G", [38, 43, 50, 55, 59, 62]),
        ("open-c", "Open C", [36, 43, 48, 55, 60, 64]),
    ] {
        out.push(preset(ElectricGuitar6, slug, name, &notes));
    }

    let guitar7 = [35, 40, 45, 50, 55, 59, 64];
    for (slug, name, shift) in [
        ("b-standard", "B Standard", 0),
        ("bb-standard", "Bb Standard", -1),
        ("a-standard", "A Standard", -2),
    ] {
        out.push(shifted(ElectricGuitar7, slug, name, &guitar7, shift));
    }
    let drop_a7 = [33, 40, 45, 50, 55, 59, 64];
    for (slug, name, shift) in [
        ("drop-a", "Drop A", 0),
        ("drop-g-sharp", "Drop G#", -1),
        ("drop-g", "Drop G", -2),
        ("drop-f-sharp", "Drop F#", -3),
    ] {
        out.push(shifted(ElectricGuitar7, slug, name, &drop_a7, shift));
    }
    let guitar8 = [30, 35, 40, 45, 50, 55, 59, 64];
    out.push(preset(
        ElectricGuitar8,
        "f-sharp-standard",
        "F# Standard",
        &guitar8,
    ));
    out.push(shifted(
        ElectricGuitar8,
        "e-standard",
        "E Standard",
        &guitar8,
        -2,
    ));
    let drop_e8 = [28, 35, 40, 45, 50, 55, 59, 64];
    for (slug, name, shift) in [
        ("drop-e", "Drop E", 0),
        ("drop-d-sharp", "Drop D#", -1),
        ("drop-d", "Drop D", -2),
    ] {
        out.push(shifted(ElectricGuitar8, slug, name, &drop_e8, shift));
    }
    let guitar9 = [25, 30, 35, 40, 45, 50, 55, 59, 64];
    out.push(preset(
        ElectricGuitar9,
        "c-sharp-standard",
        "C# Standard",
        &guitar9,
    ));
    out.push(shifted(
        ElectricGuitar9,
        "b-standard",
        "B Standard",
        &guitar9,
        -2,
    ));
    out.push(preset(
        ElectricGuitar9,
        "drop-b",
        "Drop B",
        &[23, 30, 35, 40, 45, 50, 55, 59, 64],
    ));
    out.push(shifted(
        ElectricGuitar9,
        "drop-a",
        "Drop A",
        &[23, 30, 35, 40, 45, 50, 55, 59, 64],
        -2,
    ));

    for (slug, name, notes) in [
        ("e-standard", "E Standard", guitar),
        ("eb-standard", "Eb Standard", [39, 44, 49, 54, 58, 63]),
        ("d-standard", "D Standard", [38, 43, 48, 53, 57, 62]),
        ("drop-d", "Drop D", drop_d),
        ("drop-c", "Drop C", [36, 43, 48, 53, 57, 62]),
        ("dadgad", "DADGAD", [38, 45, 50, 55, 57, 62]),
        ("open-d", "Open D", [38, 45, 50, 54, 57, 62]),
        ("open-g", "Open G", [38, 43, 50, 55, 59, 62]),
        ("open-c", "Open C", [36, 43, 48, 55, 60, 64]),
    ] {
        out.push(preset(AcousticGuitar, slug, name, &notes));
    }
    out.push(preset(ClassicalGuitar, "e-standard", "E Standard", &guitar));
    out.push(preset(ClassicalGuitar, "drop-d", "Drop D", &drop_d));
    // Standard 12-string acoustic physical nut order places the thin octave
    // string on the bass (upper) side of courses 6 through 3.
    out.push(courses(
        Guitar12,
        "e-standard",
        "E Standard · 6 courses",
        &[[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]],
    ));
    out.push(courses(
        Guitar12,
        "drop-d",
        "Drop D · 6 courses",
        &[[50, 38], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]],
    ));

    let bass4 = [28, 33, 38, 43];
    for (slug, name, shift) in [
        ("e-standard", "E Standard", 0),
        ("eb-standard", "Eb Standard", -1),
        ("d-standard", "D Standard", -2),
    ] {
        out.push(shifted(Bass4, slug, name, &bass4, shift));
    }
    let drop_d_bass = [26, 33, 38, 43];
    for (slug, name, shift) in [
        ("drop-d", "Drop D", 0),
        ("drop-c", "Drop C", -2),
        ("drop-b", "Drop B", -3),
    ] {
        out.push(shifted(Bass4, slug, name, &drop_d_bass, shift));
    }
    out.push(preset(
        Bass5,
        "b-standard",
        "B Standard",
        &[23, 28, 33, 38, 43],
    ));
    out.push(preset(Bass5, "drop-a", "Drop A", &[21, 28, 33, 38, 43]));
    out.push(preset(
        Bass6,
        "b-standard",
        "B Standard",
        &[23, 28, 33, 38, 43, 48],
    ));
    out.push(preset(Bass6, "drop-a", "Drop A", &[21, 28, 33, 38, 43, 48]));
    for kind in [UkuleleSoprano, UkuleleConcert, UkuleleTenor] {
        out.push(preset(kind, "gcea", "Standard · high G", &[67, 60, 64, 69]));
        out.push(preset(kind, "low-g", "Low G", &[55, 60, 64, 69]));
    }
    out.push(preset(
        UkuleleBaritone,
        "dgbe",
        "D G B E",
        &[50, 55, 59, 64],
    ));
    out.push(preset(Violin, "standard", "G D A E", &[55, 62, 69, 76]));
    out.push(preset(Viola, "standard", "C G D A", &[48, 55, 62, 69]));
    out.push(preset(Cello, "standard", "C G D A", &[36, 43, 50, 57]));
    out.push(preset(DoubleBass, "standard", "E A D G", &[28, 33, 38, 43]));
    out.push(courses(
        Mandolin,
        "standard",
        "G D A E · 4 courses",
        &[[55, 55], [62, 62], [69, 69], [76, 76]],
    ));
    // A five-string banjo's short fifth string is first in physical string order.
    out.push(preset(Banjo, "open-g", "Open G", &[67, 50, 55, 59, 62]));
    out.push(preset(Banjo, "double-c", "Double C", &[67, 48, 55, 60, 62]));
    out.push(preset(Banjo, "sawmill", "Sawmill", &[67, 50, 55, 60, 62]));
    out
}

pub fn presets_for(instrument: InstrumentKind) -> Vec<Preset> {
    built_in_presets()
        .into_iter()
        .filter(|preset| preset.instrument == instrument)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_is_valid_with_unique_ids_and_instrument_string_count() {
        let presets = built_in_presets();
        let mut ids = std::collections::HashSet::new();
        assert!(presets.len() > 60);
        for preset in presets {
            preset.validate().unwrap();
            assert!(ids.insert(preset.id.clone()), "duplicate {}", preset.id);
            assert_eq!(
                preset.tuning.targets.len(),
                usize::from(preset.instrument.string_count().unwrap())
            );
            let profile = preset.instrument.profile();
            for target in &preset.tuning.targets {
                assert!(
                    target.frequency_hz >= profile.min_frequency_hz
                        && target.frequency_hz <= profile.max_frequency_hz,
                    "{} has target {} outside detection range",
                    preset.id,
                    target.frequency_hz
                );
            }
        }
    }

    #[test]
    fn twelve_string_is_six_courses_and_round_trips() {
        let preset = presets_for(InstrumentKind::Guitar12).remove(0);
        assert_eq!(preset.tuning.courses.len(), 6);
        assert_eq!(
            preset.tuning.courses[0]
                .strings
                .iter()
                .map(|target| target.midi_note)
                .collect::<Vec<_>>(),
            [52, 40]
        );
        assert_eq!(
            preset.tuning.courses[4]
                .strings
                .iter()
                .map(|target| target.midi_note)
                .collect::<Vec<_>>(),
            [59, 59]
        );
        let json = serde_json::to_string(&preset).unwrap();
        let restored: Preset = serde_json::from_str(&json).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored, preset);
    }

    #[test]
    fn core_presets_and_reentrant_order_are_correct() {
        let presets = presets_for(InstrumentKind::ElectricGuitar6);
        let standard = presets
            .iter()
            .find(|preset| preset.name == "E Standard")
            .unwrap();
        assert_eq!(
            standard
                .tuning
                .targets
                .iter()
                .map(|target| target.midi_note)
                .collect::<Vec<_>>(),
            [40, 45, 50, 55, 59, 64]
        );
        let drop_d = presets
            .iter()
            .find(|preset| preset.name == "Drop D")
            .unwrap();
        assert_eq!(drop_d.tuning.targets[0].midi_note, 38);
        let uke = presets_for(InstrumentKind::UkuleleTenor).remove(0);
        assert!(uke.tuning.targets[0].midi_note > uke.tuning.targets[1].midi_note);
    }

    #[test]
    fn custom_tuning_can_use_any_valid_notes_without_limits_on_preset_count() {
        let tuning = custom_tuning(
            "my-open",
            "My open tuning",
            &["D2", "A2", "D3", "F#3", "A3", "D4"],
            ReferencePitch::new(442.0).unwrap(),
        )
        .unwrap();
        tuning.validate().unwrap();
        assert_eq!(tuning.targets[3].midi_note, 54);
        assert!(custom_tuning("bad", "Bad", &["Q2"], ReferencePitch::default()).is_err());
        assert!(custom_tuning("bad", "Bad", &[], ReferencePitch::default()).is_err());
    }
}
