//! Instrument-specific detection defaults, independent of the UI and audio backend.

use noctave_tuner_core::{Result, TunerError, Tuning};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstrumentKind {
    ElectricGuitar6,
    ElectricGuitar7,
    ElectricGuitar8,
    ElectricGuitar9,
    AcousticGuitar,
    ClassicalGuitar,
    Guitar12,
    Bass4,
    Bass5,
    Bass6,
    UkuleleSoprano,
    UkuleleConcert,
    UkuleleTenor,
    UkuleleBaritone,
    Violin,
    Viola,
    Cello,
    DoubleBass,
    Mandolin,
    Banjo,
    Chromatic,
}

impl InstrumentKind {
    pub const ALL: [Self; 21] = [
        Self::ElectricGuitar6,
        Self::ElectricGuitar7,
        Self::ElectricGuitar8,
        Self::ElectricGuitar9,
        Self::AcousticGuitar,
        Self::ClassicalGuitar,
        Self::Guitar12,
        Self::Bass4,
        Self::Bass5,
        Self::Bass6,
        Self::UkuleleSoprano,
        Self::UkuleleConcert,
        Self::UkuleleTenor,
        Self::UkuleleBaritone,
        Self::Violin,
        Self::Viola,
        Self::Cello,
        Self::DoubleBass,
        Self::Mandolin,
        Self::Banjo,
        Self::Chromatic,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ElectricGuitar6 => "electric-guitar-6",
            Self::ElectricGuitar7 => "electric-guitar-7",
            Self::ElectricGuitar8 => "electric-guitar-8",
            Self::ElectricGuitar9 => "electric-guitar-9",
            Self::AcousticGuitar => "acoustic-guitar-6",
            Self::ClassicalGuitar => "classical-guitar-6",
            Self::Guitar12 => "acoustic-guitar-12",
            Self::Bass4 => "bass-4",
            Self::Bass5 => "bass-5",
            Self::Bass6 => "bass-6",
            Self::UkuleleSoprano => "ukulele-soprano",
            Self::UkuleleConcert => "ukulele-concert",
            Self::UkuleleTenor => "ukulele-tenor",
            Self::UkuleleBaritone => "ukulele-baritone",
            Self::Violin => "violin",
            Self::Viola => "viola",
            Self::Cello => "cello",
            Self::DoubleBass => "double-bass",
            Self::Mandolin => "mandolin",
            Self::Banjo => "banjo",
            Self::Chromatic => "chromatic",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::ElectricGuitar6 => "Electric guitar · 6 strings",
            Self::ElectricGuitar7 => "Electric guitar · 7 strings",
            Self::ElectricGuitar8 => "Electric guitar · 8 strings",
            Self::ElectricGuitar9 => "Electric guitar · 9 strings",
            Self::AcousticGuitar => "Acoustic guitar",
            Self::ClassicalGuitar => "Classical / nylon guitar",
            Self::Guitar12 => "12-string acoustic guitar",
            Self::Bass4 => "Bass · 4 strings",
            Self::Bass5 => "Bass · 5 strings",
            Self::Bass6 => "Bass · 6 strings",
            Self::UkuleleSoprano => "Soprano ukulele",
            Self::UkuleleConcert => "Concert ukulele",
            Self::UkuleleTenor => "Tenor ukulele",
            Self::UkuleleBaritone => "Baritone ukulele",
            Self::Violin => "Violin",
            Self::Viola => "Viola",
            Self::Cello => "Cello",
            Self::DoubleBass => "Double bass",
            Self::Mandolin => "Mandolin",
            Self::Banjo => "Banjo",
            Self::Chromatic => "Chromatic / universal",
        }
    }

    pub const fn string_count(self) -> Option<u8> {
        match self {
            Self::ElectricGuitar6 | Self::AcousticGuitar | Self::ClassicalGuitar | Self::Bass6 => {
                Some(6)
            }
            Self::ElectricGuitar7 => Some(7),
            Self::ElectricGuitar8 | Self::Mandolin => Some(8),
            Self::ElectricGuitar9 => Some(9),
            Self::Guitar12 => Some(12),
            Self::Bass5 | Self::Banjo => Some(5),
            Self::Bass4
            | Self::UkuleleSoprano
            | Self::UkuleleConcert
            | Self::UkuleleTenor
            | Self::UkuleleBaritone
            | Self::Violin
            | Self::Viola
            | Self::Cello
            | Self::DoubleBass => Some(4),
            Self::Chromatic => None,
        }
    }

    pub const fn uses_courses(self) -> bool {
        matches!(self, Self::Guitar12 | Self::Mandolin)
    }

    pub fn detection_profile(self) -> DetectionProfile {
        let mut profile = DetectionProfile {
            min_frequency_hz: 55.0,
            max_frequency_hz: 1_400.0,
            smoothing_factor: 0.24,
            confidence_threshold: 0.83,
            analysis_window_ms: 80,
            attack_delay_ms: 16,
            harmonic_tolerance: 0.16,
        };
        match self {
            Self::ElectricGuitar6 => {}
            Self::ElectricGuitar7 => {
                profile.min_frequency_hz = 38.0;
                profile.analysis_window_ms = 96;
            }
            Self::ElectricGuitar8 => {
                profile.min_frequency_hz = 28.0;
                profile.analysis_window_ms = 128;
            }
            Self::ElectricGuitar9 => {
                profile.min_frequency_hz = 22.0;
                profile.analysis_window_ms = 148;
            }
            Self::AcousticGuitar | Self::Guitar12 => {
                profile.smoothing_factor = 0.22;
                profile.attack_delay_ms = 20;
                profile.confidence_threshold = 0.81;
                profile.harmonic_tolerance = 0.20;
                profile.analysis_window_ms = 88;
            }
            Self::ClassicalGuitar => {
                profile.smoothing_factor = 0.22;
                profile.attack_delay_ms = 24;
                profile.confidence_threshold = 0.81;
                profile.analysis_window_ms = 88;
            }
            Self::Bass4 | Self::Bass5 | Self::Bass6 | Self::DoubleBass => {
                profile.min_frequency_hz = 25.0;
                profile.max_frequency_hz = 600.0;
                profile.smoothing_factor = 0.22;
                profile.analysis_window_ms = 144;
                profile.attack_delay_ms = 24;
                profile.confidence_threshold = 0.83;
                profile.harmonic_tolerance = 0.22;
            }
            Self::UkuleleSoprano | Self::UkuleleConcert | Self::UkuleleTenor => {
                profile.min_frequency_hz = 150.0;
                profile.max_frequency_hz = 1_600.0;
                profile.analysis_window_ms = 56;
                profile.smoothing_factor = 0.26;
            }
            Self::UkuleleBaritone => {
                profile.min_frequency_hz = 100.0;
                profile.max_frequency_hz = 1_400.0;
                profile.analysis_window_ms = 64;
            }
            Self::Violin | Self::Mandolin => {
                profile.min_frequency_hz = 150.0;
                profile.max_frequency_hz = 2_500.0;
                profile.analysis_window_ms = 56;
                profile.smoothing_factor = 0.28;
                profile.attack_delay_ms = 10;
            }
            Self::Viola => {
                profile.min_frequency_hz = 110.0;
                profile.max_frequency_hz = 2_000.0;
                profile.analysis_window_ms = 64;
                profile.smoothing_factor = 0.26;
                profile.attack_delay_ms = 10;
            }
            Self::Cello => {
                profile.min_frequency_hz = 50.0;
                profile.max_frequency_hz = 1_200.0;
                profile.analysis_window_ms = 96;
                profile.smoothing_factor = 0.24;
                profile.attack_delay_ms = 15;
            }
            Self::Banjo => {
                profile.min_frequency_hz = 100.0;
                profile.max_frequency_hz = 2_000.0;
                profile.analysis_window_ms = 64;
            }
            Self::Chromatic => {
                profile.min_frequency_hz = 25.0;
                profile.max_frequency_hz = 3_500.0;
                profile.analysis_window_ms = 128;
                profile.smoothing_factor = 0.25;
                profile.attack_delay_ms = 15;
            }
        }
        profile
    }

    pub fn profile(self) -> DetectionProfile {
        self.detection_profile()
    }
}

/// Smoothing factor is the weight of the new estimate (lower = stronger smoothing).
/// Profiles are starting parameters; actual phone latency and accuracy need device tests.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DetectionProfile {
    pub min_frequency_hz: f32,
    pub max_frequency_hz: f32,
    pub smoothing_factor: f32,
    pub confidence_threshold: f32,
    pub analysis_window_ms: u32,
    pub attack_delay_ms: u32,
    pub harmonic_tolerance: f32,
}

impl DetectionProfile {
    pub fn validate(self) -> Result<()> {
        if !self.min_frequency_hz.is_finite()
            || !self.max_frequency_hz.is_finite()
            || self.min_frequency_hz <= 0.0
            || self.max_frequency_hz <= self.min_frequency_hz
            || self.max_frequency_hz > 20_000.0
        {
            return Err(TunerError::InvalidSession(
                "invalid instrument frequency range".into(),
            ));
        }
        for (name, value) in [
            ("smoothing", self.smoothing_factor),
            ("confidence", self.confidence_threshold),
            ("harmonic tolerance", self.harmonic_tolerance),
        ] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(TunerError::InvalidSession(format!(
                    "{name} must be finite and 0..=1"
                )));
            }
        }
        if self.smoothing_factor == 0.0
            || !(16..=2_000).contains(&self.analysis_window_ms)
            || self.attack_delay_ms > self.analysis_window_ms
        {
            return Err(TunerError::InvalidSession(
                "invalid instrument timing parameters".into(),
            ));
        }
        Ok(())
    }

    /// Round up to a reusable power-of-two PCM analysis buffer.
    pub fn window_size(self, sample_rate: u32) -> usize {
        let samples = (u64::from(sample_rate) * u64::from(self.analysis_window_ms)).div_ceil(1_000);
        (samples.clamp(1_024, 262_144) as usize).next_power_of_two()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Instrument {
    pub id: String,
    pub name: String,
    pub variants: Vec<InstrumentVariant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstrumentVariant {
    pub id: String,
    pub name: String,
    pub string_count: Option<u8>,
    pub detection_profile: DetectionProfile,
    #[serde(default)]
    pub tunings: Vec<Tuning>,
}

pub fn built_in_instruments() -> Vec<Instrument> {
    InstrumentKind::ALL
        .iter()
        .map(|kind| Instrument {
            id: kind.id().into(),
            name: kind.name().into(),
            variants: vec![InstrumentVariant {
                id: kind.id().into(),
                name: kind.name().into(),
                string_count: kind.string_count(),
                detection_profile: kind.detection_profile(),
                tunings: Vec::new(),
            }],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_profiles_are_valid_and_ids_unique() {
        let mut ids = std::collections::HashSet::new();
        for kind in InstrumentKind::ALL {
            assert!(ids.insert(kind.id()));
            kind.detection_profile().validate().unwrap();
            for sample_rate in [44_100, 48_000] {
                let size = kind.detection_profile().window_size(sample_rate);
                assert!(size.is_power_of_two());
                assert!(size >= 1_024);
            }
        }
    }

    #[test]
    fn bass_gets_longer_windows_than_normal_guitar() {
        let bass = InstrumentKind::Bass5.detection_profile();
        let guitar = InstrumentKind::ElectricGuitar6.detection_profile();
        assert!(bass.analysis_window_ms > guitar.analysis_window_ms);
        assert!(bass.min_frequency_hz < guitar.min_frequency_hz);
        assert!(InstrumentKind::Guitar12.uses_courses());
    }
}
