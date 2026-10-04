use noctave_audio::Capture;
use noctave_dsp::{
    FirDecimator, FrequencySmoother, SignalDecision, SignalEnvelope, SignalQualityGate,
};
use noctave_pitch::{PitchState, YinDetector};
use noctave_pro::PitchMeasurement;
use noctave_tuner_core::{
    SessionConfig, SessionReading, StringState, TunerSession, TunerStatus, Tuning,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Config {
    pub revision: u64,
    pub tuning: Option<Tuning>,
    pub session: SessionConfig,
    pub min_hz: f32,
    pub max_hz: f32,
    pub window_ms: u32,
    pub smoothing: f32,
}

pub enum Command {
    Configure(Config),
    Listen(bool),
    SelectTarget(Option<usize>, u64),
    Reset(u64),
    Shutdown,
}

#[derive(Clone)]
pub struct Snapshot {
    pub revision: u64,
    pub reading: Option<SessionReading>,
    pub states: Vec<StringState>,
    pub measured: Vec<Option<PitchMeasurement>>,
    pub measurement: Option<PitchMeasurement>,
    pub locked_target: Option<usize>,
    pub source: String,
    pub error: Option<String>,
    pub running: bool,
    pub updated_at: Instant,
    pub generation: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            reading: None,
            states: Vec::new(),
            measured: Vec::new(),
            measurement: None,
            locked_target: None,
            source: "Microphone off".into(),
            error: None,
            running: false,
            updated_at: Instant::now(),
            generation: 0,
        }
    }
}

pub struct Worker {
    pub commands: mpsc::Sender<Command>,
    pub snapshot: Arc<Mutex<Snapshot>>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(config: Config, capture_gate: Arc<AtomicBool>) -> Self {
        let (commands, receiver) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let shared = snapshot.clone();
        let handle = thread::spawn(move || process(config, capture_gate, receiver, shared));
        Self {
            commands,
            snapshot,
            handle: Some(handle),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn session(config: &Config) -> Result<TunerSession, noctave_tuner_core::TunerError> {
    match &config.tuning {
        Some(tuning) => TunerSession::new(tuning.clone(), config.session),
        None => TunerSession::chromatic(config.session),
    }
}

fn publish(shared: &Mutex<Snapshot>, snapshot: &mut Snapshot) {
    snapshot.generation = snapshot.generation.wrapping_add(1);
    if let Ok(mut target) = shared.lock() {
        *target = snapshot.clone();
    }
}

fn process(
    mut config: Config,
    capture_gate: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Command>,
    shared: Arc<Mutex<Snapshot>>,
) {
    let Ok(mut tuner) = session(&config) else {
        return;
    };
    let mut pipeline = PitchPipeline::new(&config);
    let mut capture: Option<Capture> = None;
    let mut decimator: Option<FirDecimator> = None;
    let mut requested = false;
    let mut frame = Vec::<f32>::new();
    let mut latest = Snapshot {
        revision: config.revision,
        measured: vec![None; tuner.string_states().len()],
        states: tuner.string_states().to_vec(),
        locked_target: tuner.locked_target_index(),
        ..Snapshot::default()
    };
    let mut last_audio = Instant::now();
    loop {
        while let Ok(command) = receiver.try_recv() {
            match command {
                Command::Shutdown => return,
                Command::Listen(value) => {
                    requested = value;
                    latest.error = None;
                }
                Command::Configure(next) => match session(&next) {
                    Ok(new_session) => {
                        tuner = new_session;
                        config = next;
                        latest.revision = config.revision;
                        pipeline = PitchPipeline::new(&config);
                        frame.clear();
                        latest.measurement = None;
                        if let Some(capture) = &mut capture {
                            decimator = Some(FirDecimator::new(
                                capture.sample_rate,
                                minimum_analysis_rate(&config),
                            ));
                            while capture.samples.pop().is_ok() {}
                        }
                        latest.reading = None;
                        latest.measured = vec![None; tuner.string_states().len()];
                        latest.error = None;
                    }
                    Err(error) => latest.error = Some(error.to_string()),
                },
                Command::SelectTarget(index, revision) => {
                    config.revision = revision;
                    latest.revision = revision;
                    if let Err(error) = tuner.select_target(index) {
                        latest.error = Some(error.to_string());
                    }
                    pipeline.reset();
                    frame.clear();
                    latest.measurement = None;
                    latest.reading = Some(tuner.clear_signal(TunerStatus::NoSignal));
                    if let Some(input) = &mut capture {
                        while input.samples.pop().is_ok() {}
                    }
                    if let Some(filter) = &mut decimator {
                        filter.reset();
                    }
                }
                Command::Reset(revision) => {
                    config.revision = revision;
                    latest.revision = revision;
                    tuner.reset_progress();
                    pipeline.reset();
                    latest.measured.fill(None);
                    frame.clear();
                    latest.measurement = None;
                    latest.reading = None;
                    if let Some(input) = &mut capture {
                        while input.samples.pop().is_ok() {}
                    }
                    if let Some(filter) = &mut decimator {
                        filter.reset();
                    }
                }
            }
            latest.states = tuner.string_states().to_vec();
            latest.locked_target = tuner.locked_target_index();
            publish(&shared, &mut latest);
        }
        let enabled = capture_requested(&mut requested, capture_gate.load(Ordering::Acquire));
        if !enabled && capture.is_some() {
            capture = None;
            decimator = None;
            frame.clear();
            pipeline.reset();
            latest.measurement = None;
            latest.running = false;
            latest.source = "Microphone off".into();
            latest.reading = Some(tuner.clear_signal(TunerStatus::NoSignal));
            publish(&shared, &mut latest);
        }
        if enabled && capture.is_none() {
            match Capture::open() {
                Ok(input) => {
                    pipeline.reset();
                    latest.source = format!(
                        "{} · {} Hz · audio processed locally",
                        input.device_name, input.sample_rate
                    );
                    latest.running = true;
                    latest.error = None;
                    let filter =
                        FirDecimator::new(input.sample_rate, minimum_analysis_rate(&config));
                    let required = frame_len(filter.output_sample_rate(), &config);
                    decimator = Some(filter);
                    frame.reserve(required);
                    last_audio = Instant::now();
                    capture = Some(input);
                }
                Err(error) => {
                    latest.error = Some(error.to_string());
                    requested = false;
                }
            }
            publish(&shared, &mut latest);
        }
        if let Some(input) = &mut capture {
            if input.failed.load(Ordering::Acquire) {
                requested = false;
                latest.error = Some("Microphone disconnected. Start tuning to reconnect.".into());
                continue;
            }
            let Some(filter) = &mut decimator else {
                continue;
            };
            let analysis_rate = filter.output_sample_rate();
            let required = frame_len(analysis_rate, &config);
            // Drop backlog after an overrun; stale samples must not appear as current pitch.
            if input.dropped_samples.swap(0, Ordering::Relaxed) > 0 {
                while input.samples.pop().is_ok() {}
                frame.clear();
                pipeline.reset();
                latest.measurement = None;
                filter.reset();
            }
            while frame.len() < required {
                match input.samples.pop() {
                    Ok(sample) => {
                        if let Some(sample) = filter.push(sample) {
                            frame.push(sample);
                        }
                        last_audio = Instant::now();
                    }
                    Err(_) => break,
                }
            }
            if frame.len() == required {
                // Gate timings follow audio consumed, including long bass-note
                // windows; worker scheduling does not affect qualification.
                let hop = required / 2;
                let elapsed = Duration::from_secs_f64(hop as f64 / analysis_rate as f64);
                let (reading, measurement) =
                    pipeline.analyze(&frame, analysis_rate, elapsed, &mut tuner);
                latest.measurement = measurement;
                if let (Some(index), Some(cents), Some(measurement)) =
                    (reading.target_index, reading.cents, latest.measurement)
                    && cents.abs() <= 100.0
                {
                    latest.measured[index] = Some(measurement);
                }
                latest.reading = Some(reading);
                latest.states = tuner.string_states().to_vec();
                latest.locked_target = tuner.locked_target_index();
                latest.updated_at = Instant::now();
                publish(&shared, &mut latest);
                // 50% overlap gives regular analysis updates with reused allocation.
                frame.copy_within(hop.., 0);
                frame.truncate(required - hop);
            } else if last_audio.elapsed() > Duration::from_secs(2) {
                latest.error =
                    Some("Microphone stopped sending audio. Start tuning to reconnect.".into());
                requested = false;
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
}

/// No rejected raw estimate can enter display smoothing, hold-time progress or
/// setup measurements. Short gaps retain an agreement anchor, never a live Hz.
struct PitchPipeline {
    detector: YinDetector,
    quality: SignalQualityGate,
    smoother: FrequencySmoother,
    recent: std::collections::VecDeque<(f32, f32)>,
}

impl PitchPipeline {
    fn new(config: &Config) -> Self {
        let mut detector = YinDetector::new(config.min_hz, config.max_hz);
        detector.set_confidence_threshold(config.session.confidence_threshold);
        // The YIN-only floor must allow quiet clean strings to reach the
        // adaptive gate. Envelope decay, periodicity and estimated noise then
        // determine whether the candidate has usable signal-to-noise evidence.
        detector.set_silence_threshold(0.00035);
        Self {
            detector,
            quality: SignalQualityGate::new(config.session.confidence_threshold),
            smoother: FrequencySmoother::new(config.smoothing),
            recent: std::collections::VecDeque::with_capacity(5),
        }
    }

    fn reset(&mut self) {
        self.detector.reset();
        self.quality.reset();
        self.smoother.reset();
        self.recent.clear();
    }

    fn analyze(
        &mut self,
        frame: &[f32],
        sample_rate: u32,
        elapsed: Duration,
        tuner: &mut TunerSession,
    ) -> (SessionReading, Option<PitchMeasurement>) {
        let pitch = self.detector.detect(frame, sample_rate);
        self.apply_candidate(pitch, SignalEnvelope::from_frame(frame), elapsed, tuner)
    }

    fn apply_candidate(
        &mut self,
        pitch: PitchState,
        envelope: SignalEnvelope,
        elapsed: Duration,
        tuner: &mut TunerSession,
    ) -> (SessionReading, Option<PitchMeasurement>) {
        let candidate = match pitch {
            PitchState::Detected(estimate) => Some((estimate.frequency_hz, estimate.confidence)),
            _ => None,
        };
        let decision = self.quality.observe(envelope, candidate, elapsed);
        if let SignalDecision::Accepted {
            reset_history,
            new_pluck,
        } = decision
            && let Some((frequency, confidence)) = candidate
        {
            if reset_history {
                self.smoother.reset();
                self.recent.clear();
            }
            if new_pluck {
                tuner.begin_pluck();
            }
            if self.recent.len() == 5 {
                self.recent.pop_front();
            }
            self.recent.push_back((frequency, confidence));
            let measurement = stable_measurement(&self.recent);
            let frequency = self.smoother.update(frequency).unwrap_or(frequency);
            let reading = tuner
                .observe(frequency, confidence)
                .unwrap_or_else(|_| tuner.clear_signal(TunerStatus::Unstable));
            return (reading, measurement);
        }
        self.recent.clear();
        let status = match decision {
            SignalDecision::NoSignal => TunerStatus::NoSignal,
            SignalDecision::WeakSignal => TunerStatus::WeakSignal,
            SignalDecision::TooNoisy if matches!(pitch, PitchState::Unstable) => {
                TunerStatus::Unstable
            }
            SignalDecision::TooNoisy => TunerStatus::TooNoisy,
            _ => TunerStatus::Unstable,
        };
        (tuner.clear_signal(status), None)
    }
}

fn capture_requested(requested: &mut bool, gate_open: bool) -> bool {
    if !gate_open {
        // A lifecycle interruption ends the request rather than merely
        // suspending the stream. A new Start command is required afterward.
        *requested = false;
    }
    *requested
}

fn frame_len(sample_rate: u32, config: &Config) -> usize {
    let cycles = (sample_rate as f32 * 3.0 / config.min_hz) as usize;
    let profile = sample_rate as usize * config.window_ms as usize / 1000;
    cycles.max(profile).max(512)
}

fn minimum_analysis_rate(config: &Config) -> u32 {
    // Preserve at least 12 samples per period for high notes, and never reduce
    // below the sample rate covered by the detector's instrument benchmarks.
    (config.max_hz * 12.0).ceil().max(16_000.0) as u32
}

fn stable_measurement(recent: &std::collections::VecDeque<(f32, f32)>) -> Option<PitchMeasurement> {
    if recent.len() < 5 {
        return None;
    }
    let mut hz = [0.0_f32; 5];
    let mut confidence = 1.0_f32;
    for (index, (frequency, certainty)) in recent.iter().enumerate() {
        hz[index] = *frequency;
        confidence = confidence.min(*certainty);
    }
    hz.sort_by(f32::total_cmp);
    let spread = 1200.0 * (hz[4] / hz[0]).log2();
    if spread > 8.0 {
        return None;
    }
    PitchMeasurement::new(
        hz[2] as f64,
        confidence as f64,
        (spread as f64 / 2.0).max(1.0),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classical_config() -> Config {
        let profile = noctave_instruments::InstrumentKind::ClassicalGuitar.detection_profile();
        Config {
            revision: 0,
            tuning: None,
            session: SessionConfig {
                confidence_threshold: profile.confidence_threshold,
                ..SessionConfig::default()
            },
            min_hz: profile.min_frequency_hz,
            max_hz: profile.max_frequency_hz,
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        }
    }

    fn tone(hz: f32, amplitude: f32, length: usize) -> Vec<f32> {
        (0..length)
            .map(|index| amplitude * (std::f32::consts::TAU * hz * index as f32 / 16_000.0).sin())
            .collect()
    }

    fn next_noise(state: &mut u32) -> f32 {
        *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((*state >> 8) as f32 / 8_388_607.5) - 1.0
    }

    fn waiting_unison_pair() -> (Config, PitchPipeline, TunerSession, Vec<f32>, Duration) {
        let mut config = classical_config();
        config.session.auto_advance = true;
        config.session.tuned_frames = 2;
        config.tuning = Some(
            Tuning::new(
                "unison",
                "Paired B strings",
                vec![
                    noctave_tuner_core::TuningTarget::new(
                        "2 · 1",
                        59,
                        config.session.reference_pitch,
                    )
                    .unwrap(),
                    noctave_tuner_core::TuningTarget::new(
                        "2 · 2",
                        59,
                        config.session.reference_pitch,
                    )
                    .unwrap(),
                ],
            )
            .unwrap(),
        );
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let hz = config.tuning.as_ref().unwrap().targets[0].frequency_hz;
        let frame = tone(hz, 0.025, frame_len(16_000, &config));
        let elapsed = Duration::from_secs_f64((frame.len() / 2) as f64 / 16_000.0);
        for _ in 0..8 {
            pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
        }
        assert_eq!(
            tuner.string_states(),
            [StringState::Tuned, StringState::Untouched]
        );
        assert!(!tuner.is_complete());
        (config, pipeline, tuner, frame, elapsed)
    }

    #[test]
    fn guided_unison_waits_for_a_confirmed_fresh_amplitude_attack_without_silence() {
        let (config, _, _, frame, elapsed) = waiting_unison_pair();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let hz = config.tuning.as_ref().unwrap().targets[0].frequency_hz;
        let length = frame.len();
        let audio: Vec<_> = (0..32_000)
            .map(|index| {
                let time = index as f32 / 16_000.0;
                let next_time = time - 1.0;
                let new_pluck = if next_time >= 0.0 {
                    0.075 * (1.0 - (-next_time / 0.025).exp()) * (-next_time / 0.8).exp()
                } else {
                    0.0
                };
                // The first course keeps ringing; the same-frequency next course
                // has a soft attack without any silent or weak-signal gap.
                (0.025 + new_pluck) * (std::f32::consts::TAU * hz * time).sin()
            })
            .collect();
        let mut accepted_at = None;
        let mut completed_at = None;
        for start in (0..audio.len() - length).step_by(length / 2) {
            let time = (start + length) as f32 / 16_000.0;
            let (reading, _) =
                pipeline.analyze(&audio[start..start + length], 16_000, elapsed, &mut tuner);
            assert!(!matches!(reading.status, TunerStatus::WeakSignal));
            if (0.5..1.0).contains(&time) {
                assert_eq!(reading.status, TunerStatus::NoSignal);
                assert!(reading.frequency_hz.is_none());
                assert_eq!(tuner.string_states()[1], StringState::Untouched);
            }
            if reading.target_index == Some(1) && reading.frequency_hz.is_some() {
                accepted_at.get_or_insert(time);
            }
            if tuner.is_complete() {
                completed_at.get_or_insert(time);
            }
        }
        assert!(
            accepted_at.is_some_and(|time| (1.0..=1.35).contains(&time)),
            "qualified attack: {accepted_at:?}"
        );
        assert!(
            completed_at.is_some_and(|time| time <= 1.40),
            "completion: {completed_at:?}"
        );
        assert_eq!(tuner.locked_target_index(), None);
    }

    #[test]
    fn a_noise_burst_then_the_old_unison_ring_does_not_simulate_a_new_pluck() {
        let (_, mut pipeline, mut tuner, frame, elapsed) = waiting_unison_pair();
        let mut seed = 73;
        let mut burst = frame.clone();
        for value in &mut burst[frame.len() / 2..] {
            *value += 0.065 * next_noise(&mut seed);
        }
        let (interruption, measurement) = pipeline.analyze(&burst, 16_000, elapsed, &mut tuner);
        assert!(matches!(
            interruption.status,
            TunerStatus::Unstable | TunerStatus::TooNoisy
        ));
        assert!(measurement.is_none());
        for _ in 0..8 {
            let (reading, _) = pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
            assert!(reading.frequency_hz.is_none());
            assert!(!tuner.is_complete());
        }
        assert_eq!(tuner.string_states()[1], StringState::Untouched);
    }

    #[test]
    fn pitch_change_history_resets_do_not_release_waiting_unison_progression() {
        let (_, mut pipeline, mut tuner, frame, elapsed) = waiting_unison_pair();
        let envelope = SignalEnvelope::from_frame(&frame);
        let hz = tuner.tuning().unwrap().targets[0].frequency_hz;
        // Two repeatable changes reset smoothing; neither supplies amplitude
        // evidence for a fresh string, and both remain near the previous note.
        for frequency in [hz * 1.025, hz * 1.025, hz, hz] {
            let pitch = PitchState::Detected(noctave_pitch::PitchEstimate {
                frequency_hz: frequency,
                confidence: 0.999,
            });
            let (reading, _) = pipeline.apply_candidate(pitch, envelope, elapsed, &mut tuner);
            assert!(reading.frequency_hz.is_none());
            assert!(!tuner.is_complete());
        }
        assert_eq!(tuner.string_states()[1], StringState::Untouched);
    }

    #[test]
    fn classical_auto_pipeline_recognizes_low_e_again_after_the_a_string() {
        let mut config = classical_config();
        config.session.auto_advance = true;
        config.tuning = Some(
            Tuning::new(
                "classical",
                "Nylon E Standard",
                [40, 45, 50, 55, 59, 64]
                    .into_iter()
                    .enumerate()
                    .map(|(index, midi)| {
                        noctave_tuner_core::TuningTarget::new(
                            (6 - index).to_string(),
                            midi,
                            config.session.reference_pitch,
                        )
                        .unwrap()
                    })
                    .collect(),
            )
            .unwrap(),
        );
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let length = frame_len(16_000, &config);
        let elapsed = Duration::from_secs_f64((length / 2) as f64 / 16_000.0);
        for index in [0, 1, 0] {
            let hz = config.tuning.as_ref().unwrap().targets[index].frequency_hz;
            let frame = tone(hz, 0.04, length);
            let mut accepted = 0;
            let mut in_tune = false;
            for _ in 0..12 {
                let (reading, _) = pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
                if let Some(measured) = reading.frequency_hz {
                    accepted += 1;
                    assert_eq!(reading.target_index, Some(index));
                    assert!((1200.0 * (measured / hz).log2()).abs() < 3.0);
                    assert!(reading.cents.unwrap().abs() < 3.0);
                }
                in_tune |= reading.status == TunerStatus::InTune;
            }
            assert!(accepted >= 3, "string {index} must be acquired again");
            assert!(in_tune, "string {index} must be recognized as in tune");
        }
        assert_eq!(tuner.locked_target_index(), None);
        assert_eq!(tuner.string_states()[2], StringState::Untouched);
    }

    #[test]
    fn actual_pipeline_accepts_quiet_clean_nylon_note_and_rejects_noise_only() {
        let config = classical_config();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let frame = tone(82.4069, 0.001, frame_len(16_000, &config));
        let elapsed = Duration::from_secs_f64((frame.len() / 2) as f64 / 16_000.0);
        let (initial, _) = pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
        assert_eq!(initial.status, TunerStatus::Unstable);
        assert!(initial.frequency_hz.is_none());
        for _ in 0..8 {
            let (reading, _) = pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
            let hz = reading
                .frequency_hz
                .expect("quiet clean note reaches the session");
            assert!((1200.0 * (hz / 82.4069).log2()).abs() < 2.0);
        }
        for amplitude in [0.0003, 0.002, 0.05] {
            pipeline.reset();
            let mut seed = 7;
            for _ in 0..14 {
                let noise: Vec<_> = (0..frame.len())
                    .map(|_| amplitude * next_noise(&mut seed))
                    .collect();
                let (reading, measurement) = pipeline.analyze(&noise, 16_000, elapsed, &mut tuner);
                assert!(
                    reading.frequency_hz.is_none(),
                    "noise amplitude {amplitude}"
                );
                assert!(reading.cents.is_none());
                assert!(measurement.is_none());
                assert_ne!(reading.status, TunerStatus::InTune);
            }
        }
    }

    #[test]
    fn nylon_decay_does_not_promote_room_tone_and_next_softer_pluck_is_responsive() {
        let config = classical_config();
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = length / 2;
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let mut seed = 17;
        let audio: Vec<_> = (0..sample_rate * 5)
            .map(|index| {
                let time = index as f32 / sample_rate as f32;
                let phase = std::f32::consts::TAU * 82.4069 * time;
                // A nylon pluck's harmonics decay at different rates. A nearby
                // weak periodic room tone becomes dominant only after it fades.
                let soft_attack = 1.0 - (-time / 0.025).exp();
                let first = soft_attack
                    * (0.14 * (-time / 0.55).exp() * phase.sin()
                        + 0.025 * (-time / 0.38).exp() * (phase * 2.0).sin()
                        + 0.012 * (-time / 0.28).exp() * (phase * 3.0).sin());
                let second_time = time - 3.0;
                let second = if second_time >= 0.0 {
                    let phase = std::f32::consts::TAU * 110.0 * second_time;
                    0.045
                        * (1.0 - (-second_time / 0.025).exp())
                        * (-second_time / 0.70).exp()
                        * (phase.sin() + 0.15 * (phase * 2.0).sin())
                } else {
                    0.0
                };
                first
                    + second
                    + 0.003 * (std::f32::consts::TAU * 87.0 * time).sin()
                    + 0.0012 * next_noise(&mut seed)
            })
            .collect();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let mut raw_room_tone_seen = false;
        let mut early_notes = 0;
        let mut rejected_tail = 0;
        let mut next_note_at = None;
        for start in (0..audio.len() - length).step_by(hop) {
            let end_time = (start + length) as f32 / sample_rate as f32;
            let frame = &audio[start..start + length];
            // Record raw YIN evidence to prove this regression exercises the
            // tempting high-confidence tail estimate, not only silence.
            if let PitchState::Detected(raw) = pipeline.detector.detect(frame, sample_rate)
                && (2.4..3.0).contains(&end_time)
                && raw.frequency_hz > 85.0
            {
                raw_room_tone_seen = true;
            }
            let (reading, measurement) = pipeline.analyze(frame, sample_rate, elapsed, &mut tuner);
            if end_time < 0.5
                && let Some(hz) = reading.frequency_hz
            {
                early_notes += 1;
                assert!(
                    (1200.0 * (hz / 82.4069).log2()).abs() < 4.0,
                    "early {hz} Hz"
                );
            }
            if (1.6..3.0).contains(&end_time) {
                assert!(
                    reading.frequency_hz.is_none(),
                    "tail at {end_time}s displayed {:?}",
                    reading.frequency_hz
                );
                assert!(reading.cents.is_none());
                assert!(measurement.is_none());
                assert_ne!(reading.status, TunerStatus::InTune);
                rejected_tail += 1;
            }
            if end_time >= 3.0
                && let Some(hz) = reading.frequency_hz
            {
                assert!(
                    (1200.0 * (hz / 110.0).log2()).abs() < 8.0,
                    "next pluck {hz} Hz"
                );
                next_note_at.get_or_insert(end_time);
            }
        }
        assert!(early_notes >= 4);
        assert!(rejected_tail >= 20);
        assert!(
            raw_room_tone_seen,
            "raw detector must encounter the drifting room-tone tail"
        );
        assert!(
            next_note_at.is_some_and(|time| time <= 3.30),
            "next acquisition: {next_note_at:?}"
        );
    }

    #[test]
    fn single_frame_outlier_clears_live_reading_and_never_updates_setup_measurement() {
        let config = classical_config();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let envelope = SignalEnvelope::from_frame(&tone(82.4069, 0.2, 1600));
        let elapsed = Duration::from_millis(40);
        let pitch = |hz| {
            PitchState::Detected(noctave_pitch::PitchEstimate {
                frequency_hz: hz,
                confidence: 0.999,
            })
        };
        for hz in [82.4069, 86.0] {
            let (reading, measurement) =
                pipeline.apply_candidate(pitch(hz), envelope, elapsed, &mut tuner);
            assert!(reading.frequency_hz.is_none());
            assert!(measurement.is_none());
        }
        for index in 0..7 {
            let (reading, _) =
                pipeline.apply_candidate(pitch(82.4069), envelope, elapsed, &mut tuner);
            assert!(reading.frequency_hz.is_some());
            if index >= 2 {
                assert_eq!(reading.status, TunerStatus::InTune);
            }
        }
        let (reading, measurement) =
            pipeline.apply_candidate(pitch(86.0), envelope, elapsed, &mut tuner);
        assert_eq!(reading.status, TunerStatus::Unstable);
        assert!(reading.frequency_hz.is_none());
        assert!(reading.cents.is_none());
        assert!(measurement.is_none());
        let (recovered, measurement) =
            pipeline.apply_candidate(pitch(82.4069), envelope, elapsed, &mut tuner);
        assert_eq!(recovered.status, TunerStatus::Unstable);
        assert!((recovered.frequency_hz.unwrap() - 82.4069).abs() < 0.001);
        assert!(
            measurement.is_none(),
            "setup must collect five new accepted readings after rejection"
        );
    }

    #[test]
    fn attack_and_noise_interruptions_never_preserve_an_in_tune_live_reading() {
        let config = classical_config();
        let length = frame_len(16_000, &config);
        let elapsed = Duration::from_secs_f64((length / 2) as f64 / 16_000.0);
        let frame = tone(110.0, 0.04, length);
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        for _ in 0..8 {
            pipeline.analyze(&frame, 16_000, elapsed, &mut tuner);
        }
        // A sudden pick/body transient increases the latter half's energy.
        let mut attack = frame.clone();
        for value in &mut attack[length / 2..] {
            *value *= 4.0;
        }
        let (reading, measurement) = pipeline.analyze(&attack, 16_000, elapsed, &mut tuner);
        assert_eq!(reading.status, TunerStatus::Unstable);
        assert!(reading.frequency_hz.is_none());
        assert!(reading.cents.is_none());
        assert!(measurement.is_none());
        let mut seed = 29;
        let noise: Vec<_> = (0..length).map(|_| 0.1 * next_noise(&mut seed)).collect();
        let (reading, measurement) = pipeline.analyze(&noise, 16_000, elapsed, &mut tuner);
        assert!(reading.frequency_hz.is_none());
        assert!(reading.cents.is_none());
        assert_ne!(reading.status, TunerStatus::InTune);
        assert!(measurement.is_none());
    }

    #[test]
    fn a_confirmed_real_note_change_starts_fresh_smoothing_and_setup_history() {
        let config = classical_config();
        let length = frame_len(16_000, &config);
        let elapsed = Duration::from_secs_f64((length / 2) as f64 / 16_000.0);
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        for _ in 0..8 {
            pipeline.analyze(&tone(82.4069, 0.04, length), 16_000, elapsed, &mut tuner);
        }
        let next = tone(110.0, 0.04, length);
        let (initial, measurement) = pipeline.analyze(&next, 16_000, elapsed, &mut tuner);
        assert!(initial.frequency_hz.is_none());
        assert!(measurement.is_none());
        let (confirmed, measurement) = pipeline.analyze(&next, 16_000, elapsed, &mut tuner);
        assert!((confirmed.frequency_hz.unwrap() - 110.0).abs() < 0.05);
        assert!(measurement.is_none());
    }

    #[test]
    fn actual_pipeline_tracks_gradual_tuning_without_target_clamping() {
        let config = classical_config();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let length = frame_len(16_000, &config);
        let elapsed = Duration::from_secs_f64((length / 2) as f64 / 16_000.0);
        for _ in 0..7 {
            pipeline.analyze(&tone(82.4069, 0.08, length), 16_000, elapsed, &mut tuner);
        }
        let mut last = 0.0;
        for cents in (0..=90).step_by(2) {
            let hz = 82.4069 * (cents as f32 / 1200.0).exp2();
            let (reading, _) =
                pipeline.analyze(&tone(hz, 0.08, length), 16_000, elapsed, &mut tuner);
            let displayed = reading
                .frequency_hz
                .expect("gradual tuning remains measurable");
            assert!(displayed >= last - 0.0001);
            assert!((1200.0 * (displayed / hz).log2()).abs() < 12.0);
            last = displayed;
        }
        assert!(1200.0 * (last / 82.4069).log2() > 78.0);
    }

    #[test]
    fn clean_long_nylon_sustain_remains_measurable_well_below_the_pluck_peak() {
        let config = classical_config();
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = length / 2;
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let mut seed = 27;
        let audio: Vec<_> = (0..sample_rate * 5)
            .map(|index| {
                let time = index as f32 / sample_rate as f32;
                let phase = std::f32::consts::TAU * 110.0 * time;
                let attack = 1.0 - (-time / 0.035).exp();
                attack
                    * (0.12 * (-time / 1.2).exp() * phase.sin()
                        + 0.025 * (-time / 0.65).exp() * (phase * 2.0).sin()
                        + 0.010 * (-time / 0.40).exp() * (phase * 3.0).sin())
                    + 0.000006 * next_noise(&mut seed)
            })
            .collect();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let mut late_readings = 0;
        for start in (0..audio.len() - length).step_by(hop) {
            let time = (start + length) as f32 / sample_rate as f32;
            let (reading, _) = pipeline.analyze(
                &audio[start..start + length],
                sample_rate,
                elapsed,
                &mut tuner,
            );
            if time >= 3.0 {
                let hz = reading
                    .frequency_hz
                    .expect("clean soft sustain still contains real pitch evidence");
                assert!((1200.0 * (hz / 110.0).log2()).abs() < 2.0);
                late_readings += 1;
            }
        }
        assert!(late_readings >= 28);
    }

    #[test]
    fn background_interrupt_requires_a_fresh_listening_request() {
        let mut requested = false;
        assert!(!capture_requested(&mut requested, true));

        requested = true;
        assert!(capture_requested(&mut requested, true));
        assert!(!capture_requested(&mut requested, false));

        // Even if the gate reopens, returning to the foreground alone must
        // not revive the listening request from the previous session.
        assert!(!capture_requested(&mut requested, true));
        requested = true;
        assert!(capture_requested(&mut requested, true));

        requested = false;
        assert!(!capture_requested(&mut requested, true));
    }

    #[test]
    fn setup_requires_repeated_settled_measurements() {
        let mut values = std::collections::VecDeque::from([(82.4, 0.96); 4]);
        assert!(stable_measurement(&values).is_none());
        values.push_back((82.405, 0.94));
        let pitch = stable_measurement(&values).unwrap();
        assert!((pitch.frequency_hz - 82.4).abs() < 0.01);
        assert!((pitch.confidence - 0.94).abs() < 0.001);
        assert!(pitch.uncertainty_cents >= 1.0);
        values[4] = (83.4, 0.94);
        assert!(stable_measurement(&values).is_none());
    }

    #[test]
    fn analysis_windows_cover_low_note_periods() {
        let config = Config {
            revision: 0,
            tuning: None,
            session: SessionConfig::default(),
            min_hz: 30.0,
            max_hz: 1400.0,
            window_ms: 96,
            smoothing: 0.4,
        };
        assert!(frame_len(48_000, &config) >= 4800);
        assert!(frame_len(192_000, &config) >= 19_200);
    }

    #[test]
    fn filtered_pipeline_preserves_low_bass_and_upper_string_pitch() {
        for input_rate in [44_100, 48_000, 96_000] {
            for hz in [30.8677, 82.4069, 440.0, 1318.51] {
                let mut filter = FirDecimator::new(input_rate, 19_200);
                let mut samples = Vec::new();
                for index in 0..input_rate / 5 {
                    let value =
                        0.5 * (std::f32::consts::TAU * hz * index as f32 / input_rate as f32).sin();
                    if let Some(sample) = filter.push(value) {
                        samples.push(sample);
                    }
                }
                let mut detector = YinDetector::new(20.0, 1600.0);
                let PitchState::Detected(pitch) =
                    detector.detect(&samples, filter.output_sample_rate())
                else {
                    panic!("No pitch for {hz} Hz at {input_rate}");
                };
                let error = 1200.0 * (pitch.frequency_hz / hz).log2();
                assert!(error.abs() < 3.0, "{hz} Hz at {input_rate}: {error} cents");
            }
        }
    }
}
