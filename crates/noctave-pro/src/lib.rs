//! Platform-independent setup tools. These calculations do not implement billing,
//! grant purchase entitlements, or infer hardware faults from microphone data.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;

pub const MIN_MEASUREMENT_CONFIDENCE: f64 = 0.85;
pub const NEWTONS_PER_POUND_FORCE: f64 = 4.448_221_615_260_5;

#[derive(Debug, Error, PartialEq)]
pub enum ToolError {
    #[error("{0} must be positive and finite")]
    InvalidPositiveValue(&'static str),
    #[error("confidence must be finite and between 0 and 1")]
    InvalidConfidence,
    #[error("measurement uncertainty must be finite and nonnegative")]
    InvalidUncertainty,
    #[error("elapsed seconds must be finite and nonnegative")]
    InvalidElapsedTime,
    #[error("{0} must not be empty")]
    EmptyField(&'static str),
    #[error("string measurements must contain unique labels and the same strings")]
    MismatchedStrings,
    #[error("calculation exceeded the supported numerical range")]
    NumericalOverflow,
    #[error("invalid instrument profile: {0}")]
    InvalidProfile(String),
    #[error("invalid stability report: {0}")]
    InvalidReport(&'static str),
}

fn positive(value: f64, name: &'static str) -> Result<(), ToolError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(ToolError::InvalidPositiveValue(name))
    }
}

fn text(value: &str, name: &'static str) -> Result<(), ToolError> {
    if value.trim().is_empty() {
        Err(ToolError::EmptyField(name))
    } else {
        Ok(())
    }
}

fn cents_between(frequency_hz: f64, reference_hz: f64) -> Result<f64, ToolError> {
    positive(frequency_hz, "frequency")?;
    positive(reference_hz, "reference frequency")?;
    // Subtract logarithms instead of dividing first; this avoids overflow for
    // finite but very different frequencies.
    let cents = 1200.0 * (frequency_hz.log2() - reference_hz.log2());
    if cents.is_finite() {
        Ok(cents)
    } else {
        Err(ToolError::NumericalOverflow)
    }
}

/// A settled monophonic measurement, including a conservative uncertainty band.
/// Detector confidence alone is not an accuracy bound. The application should
/// derive uncertainty from the spread of repeated stable readings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PitchMeasurement {
    pub frequency_hz: f64,
    pub confidence: f64,
    pub uncertainty_cents: f64,
}

impl PitchMeasurement {
    pub fn new(
        frequency_hz: f64,
        confidence: f64,
        uncertainty_cents: f64,
    ) -> Result<Self, ToolError> {
        let measurement = Self {
            frequency_hz,
            confidence,
            uncertainty_cents,
        };
        measurement.validate()?;
        Ok(measurement)
    }

    pub fn validate(&self) -> Result<(), ToolError> {
        positive(self.frequency_hz, "frequency")?;
        if !self.confidence.is_finite() || !(0.0..=1.0).contains(&self.confidence) {
            return Err(ToolError::InvalidConfidence);
        }
        if !self.uncertainty_cents.is_finite() || self.uncertainty_cents < 0.0 {
            return Err(ToolError::InvalidUncertainty);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntonationAction {
    InTune,
    /// Increase speaking length: move a conventional guitar saddle away from
    /// the nut. The application must account for the user's bridge design.
    LengthenString,
    /// Decrease speaking length: move a conventional saddle toward the nut.
    ShortenString,
    MeasureAgain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntonationResult {
    pub deviation_cents: f64,
    pub uncertainty_cents: f64,
    pub action: IntonationAction,
}

impl IntonationResult {
    /// Human-readable guidance, including cautious handling of unreliable data.
    pub fn guidance(&self) -> &'static str {
        match self.action {
            IntonationAction::InTune => {
                "The 12th-fret reading is within tolerance. Recheck after playing."
            }
            IntonationAction::LengthenString => {
                "The 12th-fret note is sharp. On a conventional adjustable bridge, lengthen the string by moving the saddle a little away from the nut. Follow the bridge manufacturer's instructions, retune the open string, and measure again."
            }
            IntonationAction::ShortenString => {
                "The 12th-fret note is flat. On a conventional adjustable bridge, shorten the string by moving the saddle a little toward the nut. Follow the bridge manufacturer's instructions, retune the open string, and measure again."
            }
            IntonationAction::MeasureAgain => {
                "The readings do not support a reliable adjustment. Retune the open string, use light fretting pressure at fret 12, and take repeated stable readings before moving the saddle."
            }
        }
    }
}

/// Compare the fretted 12th-fret note against one octave above the measured open
/// string. A confidently sharp result means the string needs more speaking
/// length. No adjustment amount is inferred from the pitch deviation.
pub fn compare_intonation(
    open: PitchMeasurement,
    fretted: PitchMeasurement,
    tolerance_cents: f64,
) -> Result<IntonationResult, ToolError> {
    open.validate()?;
    fretted.validate()?;
    positive(tolerance_cents, "intonation tolerance")?;
    let deviation_cents = cents_between(fretted.frequency_hz, open.frequency_hz)? - 1200.0;
    let uncertainty_cents = open.uncertainty_cents + fretted.uncertainty_cents;
    if !uncertainty_cents.is_finite() {
        return Err(ToolError::NumericalOverflow);
    }
    // A semitone or more is more likely a wrong note, fret, or octave than a
    // trustworthy saddle instruction. Confidence does not rule that out.
    let action = if open.confidence < MIN_MEASUREMENT_CONFIDENCE
        || fretted.confidence < MIN_MEASUREMENT_CONFIDENCE
        || deviation_cents.abs() > 100.0
    {
        IntonationAction::MeasureAgain
    } else if deviation_cents.abs() + uncertainty_cents <= tolerance_cents {
        IntonationAction::InTune
    } else if deviation_cents - uncertainty_cents > tolerance_cents {
        IntonationAction::LengthenString
    } else if deviation_cents + uncertainty_cents < -tolerance_cents {
        IntonationAction::ShortenString
    } else {
        IntonationAction::MeasureAgain
    };
    Ok(IntonationResult {
        deviation_cents,
        uncertainty_cents,
        action,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringMeasurement {
    pub label: String,
    pub pitch: PitchMeasurement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftState {
    Stable,
    Flat,
    Sharp,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringDrift {
    pub label: String,
    pub drift_cents: f64,
    pub uncertainty_cents: f64,
    pub confidence: f64,
    pub state: DriftState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StabilityReport {
    pub tolerance_cents: f64,
    pub strings: Vec<StringDrift>,
    /// Aggregate values include only strings with a reliable classification.
    pub mean_drift_cents: Option<f64>,
    pub largest_absolute_drift_cents: Option<f64>,
}

impl StabilityReport {
    pub fn validate(&self) -> Result<(), ToolError> {
        positive(self.tolerance_cents, "stability tolerance")?;
        if self.strings.is_empty() {
            return Err(ToolError::EmptyField("stability strings"));
        }
        let mut labels = HashSet::new();
        for drift in &self.strings {
            text(&drift.label, "string label")?;
            if !labels.insert(drift.label.as_str()) {
                return Err(ToolError::MismatchedStrings);
            }
            if !drift.drift_cents.is_finite() {
                return Err(ToolError::NumericalOverflow);
            }
            PitchMeasurement::new(1.0, drift.confidence, drift.uncertainty_cents)?;
            if classify_drift(
                drift.drift_cents,
                drift.uncertainty_cents,
                drift.confidence,
                self.tolerance_cents,
            ) != drift.state
            {
                return Err(ToolError::InvalidReport(
                    "classification does not match string measurements",
                ));
            }
        }
        if self.mean_drift_cents.is_some_and(|v| !v.is_finite())
            || self
                .largest_absolute_drift_cents
                .is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            return Err(ToolError::NumericalOverflow);
        }
        let reliable: Vec<f64> = self
            .strings
            .iter()
            .filter(|drift| drift.state != DriftState::Uncertain)
            .map(|drift| drift.drift_cents)
            .collect();
        let (expected_mean, expected_largest) = drift_aggregates(&reliable);
        let same = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0),
            (None, None) => true,
            _ => false,
        };
        if !same(self.mean_drift_cents, expected_mean)
            || !same(self.largest_absolute_drift_cents, expected_largest)
        {
            return Err(ToolError::InvalidReport(
                "aggregates do not match reliable string measurements",
            ));
        }
        Ok(())
    }

    pub fn guidance(&self) -> &'static str {
        if self
            .strings
            .iter()
            .any(|s| s.state == DriftState::Uncertain)
        {
            "Some readings are uncertain. Repeat the scan in a quieter setting before drawing conclusions."
        } else if self.strings.iter().any(|s| s.state != DriftState::Stable) {
            "Drift was measured. String settling, friction, playing pressure, temperature, or bridge movement may contribute; this test cannot diagnose a hardware fault."
        } else {
            "All measured strings remained within the selected tolerance."
        }
    }
}

fn classify_drift(drift: f64, uncertainty: f64, confidence: f64, tolerance: f64) -> DriftState {
    if confidence < MIN_MEASUREMENT_CONFIDENCE {
        DriftState::Uncertain
    } else if drift.abs() + uncertainty <= tolerance {
        DriftState::Stable
    } else if drift - uncertainty > tolerance {
        DriftState::Sharp
    } else if drift + uncertainty < -tolerance {
        DriftState::Flat
    } else {
        DriftState::Uncertain
    }
}

fn drift_aggregates(reliable: &[f64]) -> (Option<f64>, Option<f64>) {
    let mean = if reliable.is_empty() {
        None
    } else {
        // Divide terms before summing to avoid overflowing the sum.
        let count = reliable.len() as f64;
        Some(reliable.iter().map(|value| value / count).sum())
    };
    (
        mean,
        reliable.iter().map(|value| value.abs()).reduce(f64::max),
    )
}

/// Match before/after scans by their unique string labels, independent of scan
/// order. Drift is measured relative to the initial reading, not a new target.
pub fn analyze_stability(
    before: &[StringMeasurement],
    after: &[StringMeasurement],
    tolerance_cents: f64,
) -> Result<StabilityReport, ToolError> {
    positive(tolerance_cents, "stability tolerance")?;
    if before.is_empty() || before.len() != after.len() {
        return Err(ToolError::MismatchedStrings);
    }
    let validate_scan = |scan: &[StringMeasurement]| -> Result<(), ToolError> {
        let mut labels = HashSet::new();
        for measurement in scan {
            text(&measurement.label, "string label")?;
            measurement.pitch.validate()?;
            if !labels.insert(measurement.label.as_str()) {
                return Err(ToolError::MismatchedStrings);
            }
        }
        Ok(())
    };
    validate_scan(before)?;
    validate_scan(after)?;
    let mut strings = Vec::with_capacity(before.len());
    let mut reliable = Vec::with_capacity(before.len());
    for initial in before {
        let later = after
            .iter()
            .find(|candidate| candidate.label == initial.label)
            .ok_or(ToolError::MismatchedStrings)?;
        let drift_cents = cents_between(later.pitch.frequency_hz, initial.pitch.frequency_hz)?;
        let uncertainty_cents = initial.pitch.uncertainty_cents + later.pitch.uncertainty_cents;
        if !uncertainty_cents.is_finite() {
            return Err(ToolError::NumericalOverflow);
        }
        let confidence = initial.pitch.confidence.min(later.pitch.confidence);
        let state = classify_drift(drift_cents, uncertainty_cents, confidence, tolerance_cents);
        if state != DriftState::Uncertain {
            reliable.push(drift_cents);
        }
        strings.push(StringDrift {
            label: initial.label.clone(),
            drift_cents,
            uncertainty_cents,
            confidence,
            state,
        });
    }
    let (mean_drift_cents, largest_absolute_drift_cents) = drift_aggregates(&reliable);
    let report = StabilityReport {
        tolerance_cents,
        strings,
        mean_drift_cents,
        largest_absolute_drift_cents,
    };
    report.validate()?;
    Ok(report)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TensionEstimate {
    pub newtons: f64,
    pub pounds_force: f64,
}

/// Estimate static string tension using T = mu * (2 * L * f)^2, in SI units.
/// `unit_weight_kg_per_m` is linear MASS density, not force per metre, diameter,
/// or a guessed density from gauge. Obtain it from the string manufacturer.
/// This is an ideal flexible-string estimate; stiffness/construction and setup
/// can affect a real instrument. Reference formula and published string weights:
/// <https://www.daddario.com/globalassets/pdfs/accessories/tension_chart_13934.pdf>
pub fn calculate_tension(
    scale_length_m: f64,
    frequency_hz: f64,
    unit_weight_kg_per_m: f64,
) -> Result<TensionEstimate, ToolError> {
    positive(scale_length_m, "scale length in metres")?;
    positive(frequency_hz, "frequency in hertz")?;
    positive(
        unit_weight_kg_per_m,
        "linear mass density in kilograms per metre",
    )?;
    let velocity = 2.0 * scale_length_m * frequency_hz;
    let newtons = unit_weight_kg_per_m * velocity * velocity;
    if !newtons.is_finite() || newtons <= 0.0 {
        return Err(ToolError::NumericalOverflow);
    }
    Ok(TensionEstimate {
        newtons,
        pounds_force: newtons / NEWTONS_PER_POUND_FORCE,
    })
}

pub fn scale_inches_to_metres(inches: f64) -> Result<f64, ToolError> {
    positive(inches, "scale length in inches")?;
    let metres = inches * 0.0254;
    positive(metres, "converted scale length in metres")?;
    Ok(metres)
}

/// Convert manufacturer linear mass values expressed in pounds per inch.
pub fn unit_weight_lb_per_in_to_kg_per_m(value: f64) -> Result<f64, ToolError> {
    positive(value, "linear mass density in pounds per inch")?;
    let converted = value * (0.453_592_37 / 0.0254);
    if converted.is_finite() && converted > 0.0 {
        Ok(converted)
    } else {
        Err(ToolError::NumericalOverflow)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringTensionInput {
    pub label: String,
    /// A per-string length supports multiscale instruments.
    pub scale_length_m: f64,
    pub frequency_hz: f64,
    pub unit_weight_kg_per_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringTension {
    pub label: String,
    pub tension: TensionEstimate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TensionReport {
    pub strings: Vec<StringTension>,
    pub total_newtons: f64,
    pub total_pounds_force: f64,
}

pub fn calculate_set_tension(inputs: &[StringTensionInput]) -> Result<TensionReport, ToolError> {
    if inputs.is_empty() {
        return Err(ToolError::EmptyField("tension strings"));
    }
    let mut labels = HashSet::new();
    let mut strings = Vec::with_capacity(inputs.len());
    let mut total_newtons = 0.0;
    for input in inputs {
        text(&input.label, "string label")?;
        if !labels.insert(input.label.as_str()) {
            return Err(ToolError::MismatchedStrings);
        }
        let tension = calculate_tension(
            input.scale_length_m,
            input.frequency_hz,
            input.unit_weight_kg_per_m,
        )?;
        total_newtons += tension.newtons;
        strings.push(StringTension {
            label: input.label.clone(),
            tension,
        });
    }
    if !total_newtons.is_finite() {
        return Err(ToolError::NumericalOverflow);
    }
    Ok(TensionReport {
        strings,
        total_newtons,
        total_pounds_force: total_newtons / NEWTONS_PER_POUND_FORCE,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrobeState {
    /// Circular position in [0, 1). Positive motion indicates a sharp note.
    pub phase_cycles: f64,
    pub speed_cycles_per_second: f64,
    pub cents: f64,
    pub gated: bool,
}

/// Phase-like visual movement based on the beat-frequency difference. Feed it
/// settled measurements from the tuner and call at the UI refresh interval.
/// This visual is not an optical phase measurement or an accuracy guarantee.
#[derive(Clone, Debug, Default)]
pub struct StrobeTracker {
    phase_cycles: f64,
}

impl StrobeTracker {
    pub fn reset(&mut self) {
        self.phase_cycles = 0.0;
    }

    pub fn update(
        &mut self,
        pitch: PitchMeasurement,
        target_hz: f64,
        elapsed_seconds: f64,
    ) -> Result<StrobeState, ToolError> {
        pitch.validate()?;
        positive(target_hz, "strobe target frequency")?;
        if !elapsed_seconds.is_finite() || elapsed_seconds < 0.0 {
            return Err(ToolError::InvalidElapsedTime);
        }
        let cents = cents_between(pitch.frequency_hz, target_hz)?;
        let gated = pitch.confidence < MIN_MEASUREMENT_CONFIDENCE || pitch.uncertainty_cents > 5.0;
        let speed = if gated {
            0.0
        } else {
            pitch.frequency_hz - target_hz
        };
        let movement = speed * elapsed_seconds;
        if !movement.is_finite() {
            return Err(ToolError::NumericalOverflow);
        }
        self.phase_cycles = (self.phase_cycles + movement.rem_euclid(1.0)).rem_euclid(1.0);
        Ok(StrobeState {
            phase_cycles: self.phase_cycles,
            speed_cycles_per_second: speed,
            cents,
            gated,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupEntry {
    pub timestamp_unix_ms: u64,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StabilityEntry {
    pub timestamp_unix_ms: u64,
    pub report: StabilityReport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentProfile {
    pub id: String,
    pub name: String,
    pub instrument_id: String,
    pub variant_id: String,
    pub tuning_id: String,
    pub reference_hz: f64,
    #[serde(default)]
    pub scale_length_m: Option<f64>,
    /// Gauge metadata in inches, one item per physical string when supplied.
    /// Gauges never substitute for linear mass in the tension calculator.
    #[serde(default)]
    pub string_gauges_inches: Vec<f64>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub setup_history: Vec<SetupEntry>,
    #[serde(default)]
    pub stability_history: Vec<StabilityEntry>,
}

impl InstrumentProfile {
    pub fn validate(&self) -> Result<(), ToolError> {
        for (value, field) in [
            (&self.id, "profile id"),
            (&self.name, "profile name"),
            (&self.instrument_id, "instrument id"),
            (&self.variant_id, "variant id"),
            (&self.tuning_id, "tuning id"),
        ] {
            text(value, field)?;
        }
        if !self.reference_hz.is_finite() || !(1.0..=20_000.0).contains(&self.reference_hz) {
            return Err(ToolError::InvalidProfile(
                "reference pitch must be 1–20000 Hz".into(),
            ));
        }
        if let Some(scale) = self.scale_length_m {
            positive(scale, "profile scale length in metres")?;
        }
        for &gauge in &self.string_gauges_inches {
            positive(gauge, "string gauge in inches")?;
        }
        for setup in &self.setup_history {
            text(&setup.description, "setup description")?;
        }
        for stability in &self.stability_history {
            stability.report.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pitch(hz: f64) -> PitchMeasurement {
        PitchMeasurement::new(hz, 0.98, 0.25).expect("valid fixture")
    }

    #[test]
    fn octave_comparison_and_saddle_direction() {
        let open = pitch(82.406_889);
        let sharp = pitch(open.frequency_hz * 2.0 * 2.0_f64.powf(9.0 / 1200.0));
        let result = compare_intonation(open, sharp, 3.0).expect("valid comparison");
        assert!((result.deviation_cents - 9.0).abs() < 1e-9);
        assert_eq!(result.action, IntonationAction::LengthenString);
        let flat = pitch(open.frequency_hz * 2.0 * 2.0_f64.powf(-9.0 / 1200.0));
        assert_eq!(
            compare_intonation(open, flat, 3.0)
                .expect("valid comparison")
                .action,
            IntonationAction::ShortenString
        );
        assert_eq!(
            compare_intonation(open, pitch(open.frequency_hz * 2.0), 3.0)
                .expect("valid comparison")
                .action,
            IntonationAction::InTune
        );
    }

    #[test]
    fn uncertainty_and_wrong_octave_do_not_produce_adjustment_guidance() {
        let open = pitch(110.0);
        let uncertain = PitchMeasurement::new(220.0 * 2.0_f64.powf(4.0 / 1200.0), 0.99, 2.0)
            .expect("valid fixture");
        assert_eq!(
            compare_intonation(open, uncertain, 3.0)
                .expect("valid comparison")
                .action,
            IntonationAction::MeasureAgain
        );
        assert_eq!(
            compare_intonation(open, pitch(440.0), 3.0)
                .expect("valid comparison")
                .action,
            IntonationAction::MeasureAgain
        );
        let weak = PitchMeasurement::new(220.0, 0.5, 0.1).expect("valid weak fixture");
        assert_eq!(
            compare_intonation(open, weak, 3.0)
                .expect("valid comparison")
                .action,
            IntonationAction::MeasureAgain
        );
    }

    #[test]
    fn stability_matches_reordered_strings_and_measures_relative_drift() {
        let before = vec![
            StringMeasurement {
                label: "6".into(),
                pitch: pitch(82.0),
            },
            StringMeasurement {
                label: "5".into(),
                pitch: pitch(110.0),
            },
        ];
        let after = vec![
            StringMeasurement {
                label: "5".into(),
                pitch: pitch(110.0),
            },
            StringMeasurement {
                label: "6".into(),
                pitch: pitch(82.0 * 2.0_f64.powf(-8.0 / 1200.0)),
            },
        ];
        let report = analyze_stability(&before, &after, 3.0).expect("valid scans");
        assert_eq!(report.strings[0].state, DriftState::Flat);
        assert_eq!(report.strings[1].state, DriftState::Stable);
        assert!((report.mean_drift_cents.expect("reliable aggregate") + 4.0).abs() < 1e-9);
        assert!(
            (report
                .largest_absolute_drift_cents
                .expect("reliable aggregate")
                - 8.0)
                .abs()
                < 1e-9
        );
        let mut duplicate = after;
        duplicate[0].label = "6".into();
        assert_eq!(
            analyze_stability(&before, &duplicate, 3.0),
            Err(ToolError::MismatchedStrings)
        );
    }

    #[test]
    fn tension_matches_manufacturer_formula_and_physical_scaling() {
        let scale = scale_inches_to_metres(25.5).expect("valid scale");
        let density = unit_weight_lb_per_in_to_kg_per_m(0.000_022_15).expect("valid unit weight");
        let result = calculate_tension(scale, 329.627_557, density).expect("valid string");
        // Manufacturer imperial formula uses the approximate gravitational
        // conversion 386.4 in/s². Exact SI gravity is ~386.0886 in/s², so the
        // comparison permits the resulting <0.1% difference.
        let imperial = 0.000_022_15 * (2.0_f64 * 25.5 * 329.627_557).powi(2) / 386.4;
        assert!((result.pounds_force / imperial - 1.0).abs() < 0.001);
        assert_eq!(
            calculate_tension(0.5, 100.0, 0.001)
                .expect("exact SI fixture")
                .newtons,
            10.0
        );
        let doubled = calculate_tension(scale, 329.627_557 * 2.0, density).expect("valid string");
        assert!((doubled.newtons / result.newtons - 4.0).abs() < 1e-12);
        assert_eq!(
            calculate_tension(scale, f64::NAN, density),
            Err(ToolError::InvalidPositiveValue("frequency in hertz"))
        );
        assert_eq!(
            calculate_tension(scale, 100.0, 0.0),
            Err(ToolError::InvalidPositiveValue(
                "linear mass density in kilograms per metre"
            ))
        );
    }

    #[test]
    fn set_tension_totals_and_accepts_multiscale_lengths() {
        let inputs = vec![
            StringTensionInput {
                label: "low".into(),
                scale_length_m: 0.7,
                frequency_hz: 82.0,
                unit_weight_kg_per_m: 0.005,
            },
            StringTensionInput {
                label: "high".into(),
                scale_length_m: 0.65,
                frequency_hz: 330.0,
                unit_weight_kg_per_m: 0.0004,
            },
        ];
        let report = calculate_set_tension(&inputs).expect("valid set");
        let sum: f64 = report.strings.iter().map(|s| s.tension.newtons).sum();
        assert!((sum - report.total_newtons).abs() < 1e-12);
    }

    #[test]
    fn strobe_direction_wrap_and_confidence_gate() {
        let mut strobe = StrobeTracker::default();
        assert_eq!(
            strobe
                .update(pitch(441.0), 440.0, 0.25)
                .expect("valid strobe")
                .phase_cycles,
            0.25
        );
        let flat = strobe
            .update(pitch(439.0), 440.0, 0.5)
            .expect("valid strobe");
        assert_eq!(flat.phase_cycles, 0.75);
        assert_eq!(flat.speed_cycles_per_second, -1.0);
        let noisy = PitchMeasurement::new(445.0, 0.5, 0.0).expect("valid noisy measurement");
        let gated = strobe.update(noisy, 440.0, 1.0).expect("valid strobe");
        assert!(gated.gated);
        assert_eq!(gated.phase_cycles, 0.75);
        let state_before_error = strobe.phase_cycles;
        assert!(strobe.update(pitch(441.0), 440.0, -1.0).is_err());
        assert_eq!(strobe.phase_cycles, state_before_error);
    }
}
