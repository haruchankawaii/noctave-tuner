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
    /// Temporarily suppress detection while playing a reference tone or chime.
    MuteUntil(Instant),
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
    pub signal_level: f32,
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
            signal_level: 0.0,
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

#[allow(clippy::too_many_arguments)]
fn handle_command(
    command: Command,
    config: &mut Config,
    tuner: &mut TunerSession,
    pipeline: &mut PitchPipeline,
    capture: &mut Option<Capture>,
    decimator: &mut Option<FirDecimator>,
    requested: &mut bool,
    frame: &mut Vec<f32>,
    latest: &mut Snapshot,
    mute_until: &mut Option<Instant>,
    shared: &Mutex<Snapshot>,
) -> bool {
    match command {
        Command::Shutdown => return true,
        Command::Listen(value) => {
            *requested = value;
            latest.error = None;
        }
        Command::MuteUntil(until) => {
            *mute_until = Some(until);
            pipeline.reset();
            frame.clear();
            latest.measurement = None;
        }
        Command::Configure(next) => match session(&next) {
            Ok(new_session) => {
                *tuner = new_session;
                *config = next;
                latest.revision = config.revision;
                *pipeline = PitchPipeline::new(config);
                frame.clear();
                latest.measurement = None;
                if let Some(capture) = capture {
                    *decimator = Some(FirDecimator::new(
                        capture.sample_rate,
                        minimum_analysis_rate(config),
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
            if let Some(input) = capture {
                while input.samples.pop().is_ok() {}
            }
            if let Some(filter) = decimator {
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
            if let Some(input) = capture {
                while input.samples.pop().is_ok() {}
            }
            if let Some(filter) = decimator {
                filter.reset();
            }
        }
    }
    latest.states = tuner.string_states().to_vec();
    latest.locked_target = tuner.locked_target_index();
    publish(shared, latest);
    false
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
    let mut mute_until: Option<Instant> = None;
    let mut stream_samples: usize = 0;
    let mut stream_peak: f32 = 0.0;
    let mut logged_health = false;
    let mut fallback_tried = false;
    loop {
        // When the microphone is off and not requested, block on the command
        // channel (0% CPU, zero wakeups) instead of polling at 250 Hz.
        if capture.is_none() && !requested {
            match receiver.recv() {
                Ok(command) => {
                    if handle_command(
                        command,
                        &mut config,
                        &mut tuner,
                        &mut pipeline,
                        &mut capture,
                        &mut decimator,
                        &mut requested,
                        &mut frame,
                        &mut latest,
                        &mut mute_until,
                        &shared,
                    ) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
        while let Ok(command) = receiver.try_recv() {
            if handle_command(
                command,
                &mut config,
                &mut tuner,
                &mut pipeline,
                &mut capture,
                &mut decimator,
                &mut requested,
                &mut frame,
                &mut latest,
                &mut mute_until,
                &shared,
            ) {
                return;
            }
        }
        let enabled = capture_requested(&mut requested, capture_gate.load(Ordering::Acquire));
        if !enabled && capture.is_some() {
            capture = None;
            decimator = None;
            frame.clear();
            pipeline.reset();
            latest.measurement = None;
            latest.signal_level = 0.0;
            latest.running = false;
            latest.source = "Microphone off".into();
            latest.reading = Some(tuner.clear_signal(TunerStatus::NoSignal));
            stream_samples = 0;
            stream_peak = 0.0;
            logged_health = false;
            fallback_tried = false;
            publish(&shared, &mut latest);
        }
        if enabled && capture.is_none() {
            match Capture::open() {
                Ok(input) => {
                    pipeline.reset();
                    noctave_platform::log_info(&format!(
                        "capture open: {} @ {} Hz",
                        input.device_name, input.sample_rate
                    ));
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
                    stream_samples = 0;
                    stream_peak = 0.0;
                    logged_health = false;
                    fallback_tried = false;
                    capture = Some(input);
                }
                Err(error) => {
                    noctave_platform::log_info(&format!("capture open failed: {error}"));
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
            if mute_until.is_some_and(|until| Instant::now() < until) {
                while input.samples.pop().is_ok() {
                    last_audio = Instant::now();
                }
                frame.clear();
                pipeline.reset();
                filter.reset();
                latest.signal_level = 0.0;
                thread::sleep(Duration::from_millis(8));
                continue;
            }
            mute_until = None;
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
            let mut need_fallback = false;
            while frame.len() < required {
                match input.samples.pop() {
                    Ok(sample) => {
                        stream_samples = stream_samples.saturating_add(1);
                        let abs = sample.abs();
                        if abs > stream_peak {
                            stream_peak = abs;
                        }
                        if let Some(sample) = filter.push(sample) {
                            frame.push(sample);
                        }
                        last_audio = Instant::now();
                    }
                    Err(_) => break,
                }
            }
            // Log one-shot capture health after ~0.5s so live mic amplitude is
            // verifiable on real hardware; auto-switch if an OEM preset streams pure zeros.
            if !logged_health && stream_samples >= (input.sample_rate as usize / 2) {
                logged_health = true;
                let peak_db = if stream_peak > 1e-6 {
                    20.0 * stream_peak.log10()
                } else {
                    -120.0
                };
                noctave_platform::log_info(&format!(
                    "capture health (0.5s): {} samples={}, peak={:.5} ({:.1} dBFS)",
                    input.device_name, stream_samples, stream_peak, peak_db
                ));
            }
            if !fallback_tried
                && stream_samples >= (input.sample_rate as usize * 3 / 2)
                && stream_peak == 0.0
            {
                need_fallback = true;
            }
            if need_fallback {
                fallback_tried = true;
                noctave_platform::log_info(&format!(
                    "capture silent watchdog triggered on {}; switching to fallback",
                    input.device_name
                ));
                capture = None;
                decimator = None;
                frame.clear();
                pipeline.reset();
                if let Ok(fallback) = Capture::open_fallback() {
                    noctave_platform::log_info(&format!(
                        "capture fallback open: {} @ {} Hz",
                        fallback.device_name, fallback.sample_rate
                    ));
                    latest.source = format!(
                        "{} · {} Hz · audio processed locally",
                        fallback.device_name, fallback.sample_rate
                    );
                    let filter =
                        FirDecimator::new(fallback.sample_rate, minimum_analysis_rate(&config));
                    let required = frame_len(filter.output_sample_rate(), &config);
                    decimator = Some(filter);
                    frame.reserve(required);
                    last_audio = Instant::now();
                    stream_samples = 0;
                    stream_peak = 0.0;
                    logged_health = false;
                    capture = Some(fallback);
                    publish(&shared, &mut latest);
                }
                continue;
            }
            if frame.len() == required {
                // High-rate sliding hop (~16 ms / 60 Hz) while keeping the full
                // analysis window for sub-cent low-frequency precision.
                let hop = (analysis_rate as usize / 60).clamp(128, required / 2);
                let elapsed = Duration::from_secs_f64(hop as f64 / analysis_rate as f64);
                let envelope_rms = noctave_dsp::ac_rms(&frame);
                // Map -66..0 dBFS onto 0.0..=1.0 so even soft acoustic plucks give immediate visual feedback.
                latest.signal_level = if envelope_rms > 5e-5 {
                    ((20.0 * envelope_rms.log10() + 66.0) / 60.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };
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
                // Slide window forward by hop with zero heap allocation.
                frame.copy_within(hop.., 0);
                frame.truncate(required - hop);
            } else if last_audio.elapsed() > Duration::from_secs(2) {
                latest.error =
                    Some("Microphone stopped sending audio. Start tuning to reconnect.".into());
                requested = false;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// No rejected raw estimate can enter display smoothing, hold-time progress or
/// setup measurements. Short gaps retain an agreement anchor, never a live Hz.
struct PitchPipeline {
    detector: YinDetector,
    quality: SignalQualityGate,
    smoother: FrequencySmoother,
    recent: std::collections::VecDeque<(f32, f32)>,
    interrupted_for: Duration,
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
            interrupted_for: Duration::ZERO,
        }
    }

    fn reset(&mut self) {
        self.detector.reset();
        self.quality.reset();
        self.smoother.reset();
        self.recent.clear();
        self.interrupted_for = Duration::ZERO;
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
            self.interrupted_for = Duration::ZERO;
            if reset_history {
                self.smoother.reset();
                self.recent.clear();
            }
            if new_pluck && reset_history {
                tuner.begin_confirmed_note_change();
            } else if new_pluck {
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
            return (
                reading,
                measurement.filter(|_| reading.frequency_hz.is_some()),
            );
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
        self.interrupted_for += elapsed;
        let reading = if status == TunerStatus::Unstable
            && self.interrupted_for <= Duration::from_millis(180)
        {
            // A brief pick transient must not move AUTO to the next guide or
            // restart a confirmed same-string sustain. It still has no live
            // frequency/cents and cannot enter setup measurements. Longer
            // uncertainty or real quiet/noisy input resets confirmation.
            tuner.interrupt_signal(status)
        } else {
            tuner.clear_signal(status)
        };
        (reading, None)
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

    fn standard_classical_config() -> Config {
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
        config
    }

    #[test]
    fn same_string_replucks_keep_confirmation_and_never_flash_the_next_guide() {
        let config = standard_classical_config();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let hz = config.tuning.as_ref().unwrap().targets[0].frequency_hz;
        let elapsed = Duration::from_millis(40);
        let pitch = |frequency| {
            PitchState::Detected(noctave_pitch::PitchEstimate {
                frequency_hz: frequency,
                confidence: 0.999,
            })
        };
        let envelope = |amplitude| SignalEnvelope::from_frame(&tone(hz, amplitude, 1600));
        for _ in 0..10 {
            pipeline.apply_candidate(pitch(hz), envelope(0.025), elapsed, &mut tuner);
        }
        assert_eq!(tuner.string_states()[0], StringState::Tuned);
        for pluck in 0..12 {
            let current = hz * (((pluck % 3) as f32 - 1.0) / 1200.0).exp2();
            let attack = SignalEnvelope {
                rms: 0.06,
                head_rms: 0.018,
                tail_rms: 0.07,
                clipping_ratio: 0.0,
                valid: true,
            };
            let (reading, measurement) =
                pipeline.apply_candidate(pitch(current), attack, elapsed, &mut tuner);
            assert_eq!(reading.target_index, Some(0));
            assert!(reading.frequency_hz.is_none());
            assert!(measurement.is_none());
            let mut first_live = None;
            for _ in 0..8 {
                let (reading, _) =
                    pipeline.apply_candidate(pitch(current), envelope(0.12), elapsed, &mut tuner);
                assert_eq!(reading.target_index, Some(0));
                if reading.frequency_hz.is_some() {
                    first_live.get_or_insert(reading.status);
                }
            }
            assert_eq!(first_live, Some(TunerStatus::InTune));
            for _ in 0..5 {
                pipeline.apply_candidate(pitch(current), envelope(0.025), elapsed, &mut tuner);
            }
            assert_eq!(tuner.string_states()[0], StringState::Tuned);
            assert_eq!(tuner.string_states()[1], StringState::Untouched);
        }
    }

    #[test]
    fn long_uncertainty_still_requires_fresh_in_tune_confirmation() {
        let config = standard_classical_config();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let hz = config.tuning.as_ref().unwrap().targets[0].frequency_hz;
        let elapsed = Duration::from_millis(40);
        let envelope = SignalEnvelope::from_frame(&tone(hz, 0.04, 1600));
        let pitch = |frequency| {
            PitchState::Detected(noctave_pitch::PitchEstimate {
                frequency_hz: frequency,
                confidence: 0.999,
            })
        };
        for _ in 0..10 {
            pipeline.apply_candidate(pitch(hz), envelope, elapsed, &mut tuner);
        }
        // Alternating rejected estimates cannot preserve old confirmation forever.
        for frequency in [160.0, 210.0, 160.0, 210.0, 160.0, 210.0, 160.0, 210.0] {
            let (reading, measurement) =
                pipeline.apply_candidate(pitch(frequency), envelope, elapsed, &mut tuner);
            assert!(reading.frequency_hz.is_none());
            assert!(measurement.is_none());
            assert_ne!(reading.status, TunerStatus::InTune);
            assert_eq!(reading.target_index, Some(0));
        }
        let mut first_live = None;
        for _ in 0..6 {
            let (reading, _) = pipeline.apply_candidate(pitch(hz), envelope, elapsed, &mut tuner);
            if reading.frequency_hz.is_some() {
                first_live.get_or_insert(reading.status);
            }
        }
        assert_eq!(first_live, Some(TunerStatus::Unstable));
    }

    #[test]
    fn real_repeated_nylon_plucks_follow_peg_motion_without_switching_strings() {
        let config = standard_classical_config();
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = length / 2;
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let base = config.tuning.as_ref().unwrap().targets[0].frequency_hz;
        let mut phase = 0.0_f32;
        let audio: Vec<_> = (0..sample_rate * 5)
            .map(|index| {
                let time = index as f32 / sample_rate as f32;
                let hz = base * ((-30.0 + 12.0 * time) / 1200.0).exp2();
                phase += std::f32::consts::TAU * hz / sample_rate as f32;
                let pluck_time = time % 0.38;
                let level =
                    0.008 + 0.08 * (1.0 - (-pluck_time / 0.015).exp()) * (-pluck_time / 0.23).exp();
                level * (phase.sin() + 0.20 * (phase * 2.0).sin() + 0.08 * (phase * 3.0).sin())
            })
            .collect();
        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let mut live = 0;
        let mut total = 0;
        let mut last = None;
        for start in (0..audio.len() - length).step_by(hop) {
            let time = (start + length) as f32 / sample_rate as f32;
            let (reading, measurement) = pipeline.analyze(
                &audio[start..start + length],
                sample_rate,
                elapsed,
                &mut tuner,
            );
            if time > 0.3 {
                total += 1;
                assert_eq!(reading.target_index, Some(0));
                if let Some(hz) = reading.frequency_hz {
                    live += 1;
                    let expected = base * ((-30.0 + 12.0 * time) / 1200.0).exp2();
                    assert!((1200.0 * (hz / expected).log2()).abs() < 14.0);
                    last = Some(hz);
                } else {
                    assert!(measurement.is_none());
                }
            }
        }
        assert!(live * 100 / total >= 75, "live {live}/{total}");
        assert!(1200.0 * (last.unwrap() / base).log2() > 14.0);
        assert!(
            tuner.string_states()[1..]
                .iter()
                .all(|state| *state == StringState::Untouched)
        );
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
        // The current good estimate resumes same-string confirmation after a
        // bounded interruption, while setup still needs five new good frames.
        assert_eq!(recovered.status, TunerStatus::InTune);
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

    /// Physical Karplus-Strong + weak-fundamental + loud-pluck tension-sharpening
    /// guitar model with broadband pick scrape and room noise.
    fn realistic_guitar_pluck(
        target_hz: f32,
        sample_rate: u32,
        duration_s: f32,
        initial_sharp_cents: f32,
        room_noise_amp: f32,
        seed: &mut u32,
    ) -> Vec<f32> {
        let total = (sample_rate as f32 * duration_s) as usize;
        let delay = (sample_rate as f32 / target_hz).round().max(8.0) as usize;
        let mut ring = vec![0.0_f32; delay];
        for sample in &mut ring {
            *sample = next_noise(seed);
        }
        let mut ks = Vec::with_capacity(total);
        let mut pos = 0usize;
        for _ in 0..total {
            let next_pos = (pos + 1) % delay;
            let val = 0.996 * 0.5 * (ring[pos] + ring[next_pos]);
            ring[pos] = val;
            pos = next_pos;
            ks.push(val);
        }
        let mut phase = 0.0_f32;
        (0..total)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                let sharp_cents = initial_sharp_cents * (-t / 0.14).exp();
                let inst_hz = target_hz * (sharp_cents / 1200.0).exp2();
                phase += std::f32::consts::TAU * inst_hz / sample_rate as f32;
                let env = (1.0 - (-t / 0.008).exp()) * (-t / 1.1).exp();
                // Acoustic low-E often has 2nd harmonic >2x stronger than fundamental + slight inharmonicity.
                let body = env
                    * (0.14 * phase.sin()
                        + 0.30 * (phase * 2.0004).sin()
                        + 0.16 * (phase * 3.0012).sin()
                        + 0.07 * (phase * 4.0025).sin());
                let pick_burst = if t < 0.014 {
                    0.35 * (1.0 - t / 0.014) * next_noise(seed)
                } else {
                    0.0
                };
                let noise = room_noise_amp * next_noise(seed);
                (body + 0.14 * ks[i] + pick_burst + noise).clamp(-0.98, 0.98)
            })
            .collect()
    }

    #[test]
    fn realistic_loud_guitar_pluck_locks_fast_without_octave_errors() {
        let profile = noctave_instruments::InstrumentKind::AcousticGuitar.detection_profile();
        let config = Config {
            revision: 0,
            tuning: Some(
                noctave_presets::built_in_presets()
                    .into_iter()
                    .find(|p| p.instrument == noctave_instruments::InstrumentKind::AcousticGuitar)
                    .unwrap()
                    .tuning,
            ),
            session: SessionConfig {
                confidence_threshold: profile.confidence_threshold,
                ..SessionConfig::default()
            },
            min_hz: profile.min_frequency_hz,
            max_hz: profile.max_frequency_hz,
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        };
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = (sample_rate as usize / 60).clamp(128, length / 2);
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let mut seed = 0x1357_9BDF;

        for (expected_idx, target) in config.tuning.as_ref().unwrap().targets.iter().enumerate() {
            let mut pipeline = PitchPipeline::new(&config);
            let mut tuner = session(&config).unwrap();
            let audio = realistic_guitar_pluck(
                target.frequency_hz,
                sample_rate,
                1.2,
                28.0,
                0.004,
                &mut seed,
            );
            let mut first_lock_ms: Option<f32> = None;
            let mut live_frames = 0usize;
            let mut total_after_lock = 0usize;
            let mut last_cents = 999.0_f32;
            for start in (0..audio.len() - length).step_by(hop) {
                let end_ms = (start + length) as f32 * 1000.0 / sample_rate as f32;
                let (reading, _) = pipeline.analyze(
                    &audio[start..start + length],
                    sample_rate,
                    elapsed,
                    &mut tuner,
                );
                if let Some(hz) = reading.frequency_hz {
                    if first_lock_ms.is_none() {
                        first_lock_ms = Some(end_ms);
                    }
                    assert_eq!(
                        reading.target_index,
                        Some(expected_idx),
                        "string {} ({:.2} Hz) mis-locked to {:?} at {:.2} Hz",
                        target.label,
                        target.frequency_hz,
                        reading.target_index,
                        hz
                    );
                    live_frames += 1;
                    last_cents = reading.cents.unwrap_or(999.0);
                }
                if first_lock_ms.is_some() {
                    total_after_lock += 1;
                }
            }
            let lock_ms = first_lock_ms.expect("loud guitar pluck must lock onto pitch");
            assert!(
                lock_ms < 145.0,
                "string {} locked too slowly: {lock_ms:.1} ms",
                target.label
            );
            let coverage = live_frames * 100 / total_after_lock.max(1);
            assert!(
                coverage >= 80,
                "string {} dropped too many frames: {coverage}% ({live_frames}/{total_after_lock})",
                target.label
            );
            assert!(
                last_cents.abs() < 6.0,
                "string {} settled error too large: {last_cents:+.2} cents",
                target.label
            );
        }
    }

    #[test]
    fn realistic_guitar_in_noisy_room_and_soft_pluck_locks_cleanly() {
        let profile = noctave_instruments::InstrumentKind::AcousticGuitar.detection_profile();
        let config = Config {
            revision: 0,
            tuning: Some(
                noctave_presets::built_in_presets()
                    .into_iter()
                    .find(|p| p.instrument == noctave_instruments::InstrumentKind::AcousticGuitar)
                    .unwrap()
                    .tuning,
            ),
            session: SessionConfig {
                confidence_threshold: profile.confidence_threshold,
                ..SessionConfig::default()
            },
            min_hz: profile.min_frequency_hz,
            max_hz: profile.max_frequency_hz,
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        };
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = (sample_rate as usize / 60).clamp(128, length / 2);
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let mut seed = 0x2468_ACE1;

        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        // 0.6s of realistic bedroom fan/AC ambient noise (~ -42 dBFS) before pluck
        let mut audio: Vec<f32> = (0..(sample_rate * 6 / 10))
            .map(|_| 0.012 * next_noise(&mut seed))
            .collect();
        // Then a moderate acoustic A2 pluck (~ -18 dBFS) in the same noisy room
        let pluck: Vec<f32> = realistic_guitar_pluck(110.0, sample_rate, 1.2, 22.0, 0.0, &mut seed)
            .into_iter()
            .map(|s| s * 0.28 + 0.012 * next_noise(&mut seed))
            .collect();
        audio.extend(pluck);

        let mut noise_false_positives = 0usize;
        let mut locked_after_pluck_ms: Option<f32> = None;
        let mut live = 0usize;
        for start in (0..audio.len() - length).step_by(hop) {
            let end_ms = (start + length) as f32 * 1000.0 / sample_rate as f32;
            let (reading, _) = pipeline.analyze(
                &audio[start..start + length],
                sample_rate,
                elapsed,
                &mut tuner,
            );
            if end_ms < 580.0 {
                if reading.frequency_hz.is_some() {
                    noise_false_positives += 1;
                }
            } else if end_ms >= 620.0
                && let Some(hz) = reading.frequency_hz
            {
                locked_after_pluck_ms.get_or_insert(end_ms - 600.0);
                assert_eq!(reading.target_index, Some(1), "expected A2, got {hz} Hz");
                live += 1;
            }
        }
        assert_eq!(
            noise_false_positives, 0,
            "room noise must not trigger false notes"
        );
        let lock_ms = locked_after_pluck_ms.expect("soft pluck in noisy room must lock");
        assert!(
            lock_ms < 180.0,
            "noisy-room lock took too long: {lock_ms:.1} ms"
        );
        assert!(live >= 45, "too few live frames in noisy room: {live}");
    }

    #[test]
    fn realistic_guitar_peg_turn_tracks_realtime_at_60hz() {
        let profile = noctave_instruments::InstrumentKind::ElectricGuitar6.detection_profile();
        let config = Config {
            revision: 0,
            tuning: Some(
                noctave_presets::built_in_presets()
                    .into_iter()
                    .find(|p| p.instrument == noctave_instruments::InstrumentKind::ElectricGuitar6)
                    .unwrap()
                    .tuning,
            ),
            session: SessionConfig {
                confidence_threshold: profile.confidence_threshold,
                ..SessionConfig::default()
            },
            min_hz: profile.min_frequency_hz,
            max_hz: profile.max_frequency_hz,
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        };
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = (sample_rate as usize / 60).clamp(128, length / 2);
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);
        let base_hz = 146.8324_f32; // D3 string
        let mut seed = 0x55AA_33CC;
        let mut phase = 0.0_f32;
        // Turn tuning peg smoothly from -45c to +15c over 1.2s while string rings
        let audio: Vec<f32> = (0..(sample_rate * 12 / 10))
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                let sweep_cents = -45.0 + 50.0 * t;
                let hz = base_hz * (sweep_cents / 1200.0).exp2();
                phase += std::f32::consts::TAU * hz / sample_rate as f32;
                let env = (1.0 - (-t / 0.01).exp()) * (-t / 1.4).exp();
                let sig = env
                    * (0.28 * phase.sin()
                        + 0.24 * (phase * 2.0003).sin()
                        + 0.12 * (phase * 3.0009).sin());
                sig + 0.003 * next_noise(&mut seed)
            })
            .collect();

        let mut pipeline = PitchPipeline::new(&config);
        let mut tuner = session(&config).unwrap();
        let mut live = 0usize;
        let mut total = 0usize;
        let mut max_err_cents = 0.0_f32;
        let mut last_cents = -999.0_f32;
        for start in (0..audio.len() - length).step_by(hop) {
            let mid_t = (start + length / 2) as f32 / sample_rate as f32;
            let (reading, _) = pipeline.analyze(
                &audio[start..start + length],
                sample_rate,
                elapsed,
                &mut tuner,
            );
            if mid_t > 0.15 {
                total += 1;
                if let Some(cents) = reading.cents {
                    live += 1;
                    let expected = -45.0 + 50.0 * mid_t;
                    max_err_cents = max_err_cents.max((cents - expected).abs());
                    last_cents = cents;
                }
            }
        }
        let coverage = live * 100 / total.max(1);
        assert!(coverage >= 90, "peg turn coverage too low: {coverage}%");
        assert!(
            max_err_cents < 12.0,
            "peg turn lag/error too high: {max_err_cents:.2} cents"
        );
        assert!(
            last_cents > 8.0,
            "meter must reach +15c end of sweep: {last_cents:+.2} cents"
        );
    }

    #[test]
    fn real_cc0_guitar_samples_lock_accurately_and_sustain_steadily() {
        let profile = noctave_instruments::InstrumentKind::ElectricGuitar6.detection_profile();
        let config = Config {
            revision: 0,
            tuning: Some(
                noctave_presets::built_in_presets()
                    .into_iter()
                    .find(|p| p.instrument == noctave_instruments::InstrumentKind::ElectricGuitar6)
                    .unwrap()
                    .tuning,
            ),
            session: SessionConfig {
                confidence_threshold: profile.confidence_threshold,
                ..SessionConfig::default()
            },
            min_hz: profile.min_frequency_hz,
            max_hz: profile.max_frequency_hz,
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        };
        let sample_rate = 16_000;
        let length = frame_len(sample_rate, &config);
        let hop = (sample_rate as usize / 60).clamp(128, length / 2);
        let elapsed = Duration::from_secs_f64(hop as f64 / sample_rate as f64);

        for (expected_idx, target) in config.tuning.as_ref().unwrap().targets.iter().enumerate() {
            let audio =
                noctave_audio::synthesize_reference_tone(target.frequency_hz, sample_rate, 1.15);
            let mut pipeline = PitchPipeline::new(&config);
            let mut tuner = session(&config).unwrap();
            let mut sustain_cents = Vec::new();
            for start in (0..audio.len() - length).step_by(hop) {
                let end_s = (start + length) as f32 / sample_rate as f32;
                let (reading, _) = pipeline.analyze(
                    &audio[start..start + length],
                    sample_rate,
                    elapsed,
                    &mut tuner,
                );
                if let Some(cents) = reading.cents {
                    assert_eq!(
                        reading.target_index,
                        Some(expected_idx),
                        "real CC0 {} mis-locked to {:?} (hz={:?}, cents={:+.1}) at {end_s:.3}s",
                        target.label,
                        reading.target_index,
                        reading.frequency_hz,
                        cents
                    );
                    assert!(
                        cents.abs() < 25.0,
                        "real CC0 {} jumped to {cents:+.1} cents at {end_s:.2}s",
                        target.label
                    );
                    if (0.25..=0.95).contains(&end_s) {
                        sustain_cents.push(cents);
                    }
                }
            }
            assert!(
                sustain_cents.len() >= 30,
                "real CC0 {} had too few sustain frames: {}",
                target.label,
                sustain_cents.len()
            );
            let min_c = sustain_cents.iter().copied().fold(f32::INFINITY, f32::min);
            let max_c = sustain_cents
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            let median = {
                sustain_cents.sort_by(f32::total_cmp);
                sustain_cents[sustain_cents.len() / 2]
            };
            assert!(
                median.abs() < 4.0,
                "real CC0 {} calibration off: median {median:+.2}c",
                target.label
            );
            assert!(
                (max_c - min_c) < 6.0,
                "real CC0 {} sustain drifted too much: [{min_c:+.2}c .. {max_c:+.2}c]",
                target.label
            );
        }
    }
}
