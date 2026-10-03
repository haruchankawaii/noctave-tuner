use noctave_audio::Capture;
use noctave_dsp::{FirDecimator, FrequencySmoother, ac_rms};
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
    let mut detector = YinDetector::new(config.min_hz, config.max_hz);
    detector.set_confidence_threshold(config.session.confidence_threshold);
    let mut smoother = FrequencySmoother::new(config.smoothing);
    let mut capture: Option<Capture> = None;
    let mut decimator: Option<FirDecimator> = None;
    let mut requested = false;
    let mut frame = Vec::<f32>::new();
    let mut recent = std::collections::VecDeque::<(f32, f32)>::with_capacity(5);
    let mut latest = Snapshot {
        revision: config.revision,
        measured: vec![None; tuner.string_states().len()],
        states: tuner.string_states().to_vec(),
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
                        detector = YinDetector::new(config.min_hz, config.max_hz);
                        detector.set_confidence_threshold(config.session.confidence_threshold);
                        smoother = FrequencySmoother::new(config.smoothing);
                        frame.clear();
                        recent.clear();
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
                    smoother.reset();
                    recent.clear();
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
                    smoother.reset();
                    latest.measured.fill(None);
                    recent.clear();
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
            publish(&shared, &mut latest);
        }
        let enabled = capture_requested(&mut requested, capture_gate.load(Ordering::Acquire));
        if !enabled && capture.is_some() {
            capture = None;
            decimator = None;
            frame.clear();
            smoother.reset();
            recent.clear();
            latest.measurement = None;
            latest.running = false;
            latest.source = "Microphone off".into();
            latest.reading = Some(tuner.clear_signal(TunerStatus::NoSignal));
            publish(&shared, &mut latest);
        }
        if enabled && capture.is_none() {
            match Capture::open() {
                Ok(input) => {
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
                smoother.reset();
                recent.clear();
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
                let pitch = detector.detect(&frame, analysis_rate);
                let reading = match pitch {
                    PitchState::Detected(estimate) => {
                        if recent.back().is_some_and(|(hz, _)| {
                            (1200.0 * (estimate.frequency_hz / hz).log2()).abs() > 50.0
                        }) {
                            recent.clear();
                        }
                        if recent.len() == 5 {
                            recent.pop_front();
                        }
                        recent.push_back((estimate.frequency_hz, estimate.confidence));
                        latest.measurement = stable_measurement(&recent);
                        let frequency = smoother
                            .update(estimate.frequency_hz)
                            .unwrap_or(estimate.frequency_hz);
                        tuner
                            .observe(frequency, estimate.confidence)
                            .unwrap_or_else(|_| tuner.clear_signal(TunerStatus::Unstable))
                    }
                    state => {
                        smoother.reset();
                        recent.clear();
                        latest.measurement = None;
                        let status = match state {
                            PitchState::NoSignal if ac_rms(&frame) > 0.0003 => {
                                TunerStatus::WeakSignal
                            }
                            PitchState::NoSignal => TunerStatus::NoSignal,
                            PitchState::TooNoisy => TunerStatus::TooNoisy,
                            _ => TunerStatus::Unstable,
                        };
                        tuner.clear_signal(status)
                    }
                };
                if let (Some(index), Some(cents), Some(measurement)) =
                    (reading.target_index, reading.cents, latest.measurement)
                    && cents.abs() <= 100.0
                {
                    latest.measured[index] = Some(measurement);
                }
                latest.reading = Some(reading);
                latest.states = tuner.string_states().to_vec();
                latest.updated_at = Instant::now();
                publish(&shared, &mut latest);
                // 50% overlap gives regular analysis updates with reused allocation.
                let hop = required / 2;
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
