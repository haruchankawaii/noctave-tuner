mod headstock;
mod profiles;
mod worker;

use noctave_instruments::InstrumentKind;
use noctave_presets::{built_in_presets, custom_tuning};
use noctave_pro::{
    InstrumentProfile, PitchMeasurement, SetupEntry, StabilityEntry, StringMeasurement,
    StrobeTracker, analyze_stability, calculate_tension, compare_intonation,
    scale_inches_to_metres,
};
use noctave_storage::{AppData, JsonStore, TuningHistoryEntry};
use noctave_tuner_core::{
    NoteNaming, ReferencePitch, SessionConfig, StringState, TunerStatus, Tuning,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use worker::{Command, Config, Snapshot, Worker};

slint::include_modules!();
pub use headstock::headstock_route;

#[derive(Clone)]
struct Choice {
    id: String,
    name: String,
    kind: InstrumentKind,
    tuning: Option<Tuning>,
    custom: bool,
}

struct AppState {
    data: AppData,
    store: Option<JsonStore>,
    choices: Vec<Choice>,
    selected: usize,
    locked_target: Option<usize>,
    revision: u64,
    commands: Sender<Command>,
    open: Option<PitchMeasurement>,
    baseline: Option<Vec<StringMeasurement>>,
    baseline_id: Option<String>,
    recorded_complete: bool,
    active_profile: Option<String>,
}

impl AppState {
    fn choice(&self) -> &Choice {
        &self.choices[self.selected]
    }
    fn config(&self) -> anyhow::Result<Config> {
        let reference = ReferencePitch::new(self.data.settings.reference_hz as f32)?;
        let profile = self.choice().kind.profile();
        let tuning = self
            .choice()
            .tuning
            .as_ref()
            .map(|t| t.recalibrated(reference))
            .transpose()?;
        let (mut min_hz, mut max_hz) = (profile.min_frequency_hz, profile.max_frequency_hz);
        if let Some(tuning) = &tuning {
            for target in &tuning.targets {
                min_hz = min_hz.min(target.frequency_hz * 0.8);
                max_hz = max_hz.max(target.frequency_hz * 2.2);
            }
        }
        Ok(Config {
            revision: self.revision,
            tuning,
            session: SessionConfig {
                reference_pitch: reference,
                tolerance_cents: self.data.settings.sensitivity_cents as f32,
                confidence_threshold: profile.confidence_threshold,
                auto_advance: self.data.settings.auto_advance,
                ..SessionConfig::default()
            },
            min_hz: min_hz.max(16.0),
            max_hz: max_hz.min(5000.0),
            window_ms: profile.analysis_window_ms,
            smoothing: profile.smoothing_factor,
        })
    }
    fn configure(&mut self) -> anyhow::Result<()> {
        self.locked_target = None;
        self.revision += 1;
        self.recorded_complete = false;
        self.open = None;
        self.baseline = None;
        self.baseline_id = None;
        self.active_profile = None;
        self.commands.send(Command::Configure(self.config()?))?;
        Ok(())
    }
    fn select_target(&mut self, target: Option<usize>) -> anyhow::Result<()> {
        if let Some(index) = target {
            anyhow::ensure!(
                self.choice()
                    .tuning
                    .as_ref()
                    .is_some_and(|tuning| index < tuning.targets.len()),
                "This string is unavailable in the current tuning."
            );
        }
        let revision = self.revision + 1;
        self.commands
            .send(Command::SelectTarget(target, revision))?;
        self.revision = revision;
        self.locked_target = target;
        Ok(())
    }
    fn save(&self) -> anyhow::Result<()> {
        self.store
            .as_ref()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Local storage is unavailable; changes are only kept for this session."
                )
            })?
            .save(&self.data)?;
        Ok(())
    }
}

fn choices(data: &AppData) -> Vec<Choice> {
    let mut items = vec![Choice {
        id: "chromatic".into(),
        name: "Chromatic · any instrument".into(),
        kind: InstrumentKind::Chromatic,
        tuning: None,
        custom: false,
    }];
    items.extend(built_in_presets().into_iter().map(|preset| Choice {
        id: preset.id,
        name: format!("{} · {}", preset.instrument.name(), preset.name),
        kind: preset.instrument,
        tuning: Some(preset.tuning),
        custom: false,
    }));
    items.extend(data.custom_tunings.iter().map(|tuning| Choice {
        id: tuning.id.clone(),
        name: format!("Custom · {}", tuning.name),
        kind: InstrumentKind::Chromatic,
        tuning: Some(tuning.clone()),
        custom: true,
    }));
    items
}

fn strings_model(values: Vec<SharedString>) -> ModelRc<SharedString> {
    Rc::new(VecModel::from(values)).into()
}
fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn refresh_library(ui: &MainWindow, state: &AppState) {
    ui.set_paired_strings(state.choice().kind.uses_courses());
    ui.set_guitar_mode(matches!(
        state.choice().kind,
        InstrumentKind::ElectricGuitar6
            | InstrumentKind::ElectricGuitar7
            | InstrumentKind::ElectricGuitar8
            | InstrumentKind::ElectricGuitar9
            | InstrumentKind::AcousticGuitar
            | InstrumentKind::ClassicalGuitar
            | InstrumentKind::Guitar12
    ));
    ui.set_bass_mode(matches!(
        state.choice().kind,
        InstrumentKind::Bass4 | InstrumentKind::Bass5 | InstrumentKind::Bass6
    ));
    ui.set_instrument_visual(state.choice().kind.id().into());
    ui.set_instrument_title(state.choice().kind.name().into());
    ui.set_tuning_title(
        state
            .choice()
            .tuning
            .as_ref()
            .map_or("Chromatic", |tuning| tuning.name.as_str())
            .into(),
    );
    ui.set_preset_names(strings_model(
        state
            .choices
            .iter()
            .map(|choice| choice.name.clone().into())
            .collect(),
    ));
    ui.set_selected_preset(state.selected as i32);
    let query = ui.get_search().to_lowercase();
    let mut rows = state
        .choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| choice.name.to_lowercase().contains(&query))
        .map(|(index, choice)| {
            let favorite = state.data.favorites.contains(&choice.id);
            let recent = state.data.recent_instruments.contains(&choice.id);
            let notes = choice.tuning.as_ref().map_or("All notes".into(), |tuning| {
                tuning
                    .targets
                    .iter()
                    .filter_map(|t| t.note().ok())
                    .map(|note| note.name(NoteNaming::Sharps))
                    .collect::<Vec<_>>()
                    .join("  ")
            });
            (
                favorite,
                recent,
                PresetRow {
                    title: format!("{}{}", if favorite { "★ " } else { "" }, choice.name).into(),
                    subtitle: notes.into(),
                    index: index as i32,
                },
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(favorite, recent, _)| (!favorite, !recent));
    ui.set_library(
        Rc::new(VecModel::from(
            rows.into_iter().map(|(_, _, row)| row).collect::<Vec<_>>(),
        ))
        .into(),
    );
    profiles::refresh(ui, state);
}

fn render(ui: &MainWindow, state: &AppState, snapshot: &Snapshot) {
    ui.set_locked_target(state.locked_target.map_or(-1, |index| index as i32));
    let naming = if state.data.settings.prefer_flats {
        NoteNaming::Flats
    } else {
        NoteNaming::Sharps
    };
    let reading = snapshot.reading;
    ui.set_listening(snapshot.running);
    ui.set_source(snapshot.source.clone().into());
    ui.set_note(
        reading
            .and_then(|r| r.note)
            .map_or("—".into(), |note| note.name(naming).into()),
    );
    ui.set_has_pitch(reading.is_some_and(|r| r.frequency_hz.is_some()));
    ui.set_in_tune(reading.is_some_and(|r| r.status == TunerStatus::InTune));
    ui.set_cents(reading.and_then(|r| r.cents).unwrap_or(0.0));
    ui.set_cents_text(
        reading
            .and_then(|r| r.cents)
            .map_or("READY TO TUNE".into(), |cents| {
                if reading.is_some_and(|r| r.status == TunerStatus::InTune) {
                    "✓  IN TUNE".into()
                } else {
                    format!("{cents:+.1} ¢").into()
                }
            }),
    );
    ui.set_frequency(
        reading
            .and_then(|r| r.frequency_hz)
            .map_or("— Hz".into(), |hz| format!("{hz:.2} Hz").into()),
    );
    ui.set_status(
        reading
            .map_or("Play one string and let it ring", |r| r.status.message())
            .into(),
    );
    let reference =
        ReferencePitch::new(state.data.settings.reference_hz as f32).unwrap_or_default();
    let rows = state.choice().tuning.as_ref().map_or(Vec::new(), |tuning| {
        tuning
            .targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                let string_state = snapshot
                    .states
                    .get(index)
                    .copied()
                    .unwrap_or(StringState::Untouched);
                let active = state.locked_target == Some(index)
                    || reading.is_some_and(|r| r.target_index == Some(index));
                TargetRow {
                    note: target
                        .note()
                        .map_or("?".into(), |note| note.name(naming))
                        .into(),
                    number: target.label.clone().into(),
                    label: format!(
                        "{} · {}",
                        target.label,
                        target.note().map_or("?".into(), |note| note.name(naming))
                    )
                    .into(),
                    frequency: format!(
                        "{:.2} Hz",
                        target.frequency(reference).unwrap_or(target.frequency_hz)
                    )
                    .into(),
                    state: match string_state {
                        StringState::Tuned => "✓",
                        StringState::Flat => "Tune up",
                        StringState::Sharp => "Tune down",
                        StringState::Active => "Listening",
                        StringState::Untouched => "—",
                    }
                    .into(),
                    active,
                    tuned: string_state == StringState::Tuned,
                    route: headstock_route(state.choice().kind, index),
                }
            })
            .collect::<Vec<_>>()
    });
    let tuned = rows.iter().filter(|r| r.tuned).count();
    ui.set_session_summary(if rows.is_empty() {
        "Chromatic mode".into()
    } else {
        format!("{} / {} strings tuned", tuned, rows.len()).into()
    });
    // Keep the repeated string controls alive while microphone snapshots arrive.
    // Replacing the model during a held touch cancels its eventual tap callback.
    let current = ui.get_targets();
    if let Some(existing) = current.as_any().downcast_ref::<VecModel<TargetRow>>()
        && existing.row_count() == rows.len()
    {
        for (index, row) in rows.into_iter().enumerate() {
            if existing.row_data(index).as_ref() != Some(&row) {
                existing.set_row_data(index, row);
            }
        }
    } else {
        ui.set_targets(Rc::new(VecModel::from(rows)).into());
    }
}

fn latest_measurement(
    shared: &std::sync::Mutex<Snapshot>,
    revision: u64,
) -> anyhow::Result<PitchMeasurement> {
    let snapshot = shared
        .lock()
        .map_err(|_| anyhow::anyhow!("Audio worker unavailable"))?;
    anyhow::ensure!(
        snapshot.revision == revision
            && snapshot.running
            && snapshot.updated_at.elapsed() < Duration::from_millis(500),
        "Play the note and wait for a fresh stable reading."
    );
    snapshot
        .measurement
        .ok_or_else(|| anyhow::anyhow!("Hold the note until five stable readings are available."))
}

fn scan(
    state: &AppState,
    shared: &std::sync::Mutex<Snapshot>,
) -> anyhow::Result<Vec<StringMeasurement>> {
    let snapshot = shared
        .lock()
        .map_err(|_| anyhow::anyhow!("Audio worker unavailable"))?;
    anyhow::ensure!(
        snapshot.revision == state.revision,
        "Wait for the current tuning session."
    );
    let tuning = state
        .choice()
        .tuning
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Select an instrument preset first."))?;
    tuning
        .targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let pitch = snapshot
                .measured
                .get(index)
                .and_then(|m| *m)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Play every string until its reading is stable before saving the scan."
                    )
                })?;
            Ok(StringMeasurement {
                label: format!("{} · {}", index + 1, target.label),
                pitch,
            })
        })
        .collect()
}

fn report(ui: &MainWindow, action: impl FnOnce() -> anyhow::Result<&'static str>) {
    ui.set_message(match action() {
        Ok(message) => message.into(),
        Err(error) => error.to_string().into(),
    });
}

pub fn run() -> anyhow::Result<()> {
    run_with_capture_gate(Arc::new(AtomicBool::new(true)))
}

fn run_with_capture_gate(capture_gate: Arc<AtomicBool>) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    let ui = MainWindow::new()?;
    let (store, data, load_message) = match noctave_platform::data_path().and_then(|path| {
        JsonStore::new(path).map_err(|_| noctave_platform::PlatformError::NoDataDirectory)
    }) {
        Ok(store) => match store.load() {
            Ok(data) => (Some(store), data, String::new()),
            Err(error) => (Some(store), AppData::default(), error.to_string()),
        },
        Err(error) => (None, AppData::default(), error.to_string()),
    };
    let all = choices(&data);
    let selected = data
        .recent_instruments
        .first()
        .and_then(|id| all.iter().position(|c| &c.id == id))
        .unwrap_or(1);
    let (dummy, _) = std::sync::mpsc::channel();
    let mut initial = AppState {
        data,
        store,
        choices: all,
        selected,
        locked_target: None,
        revision: 1,
        commands: dummy,
        open: None,
        baseline: None,
        baseline_id: None,
        recorded_complete: false,
        active_profile: None,
    };
    let worker = Worker::start(initial.config()?, capture_gate.clone());
    initial.commands = worker.commands.clone();
    let state = Rc::new(RefCell::new(initial));
    let shared = worker.snapshot.clone();
    ui.set_message(load_message.into());
    {
        let state = state.borrow();
        ui.set_reference_input(state.data.settings.reference_hz.to_string().into());
        ui.set_reference_label(format!("A4 · {} Hz", state.data.settings.reference_hz).into());
        ui.set_tolerance_input(state.data.settings.sensitivity_cents.to_string().into());
        ui.set_prefer_flats(state.data.settings.prefer_flats);
        ui.set_auto_advance(state.data.settings.auto_advance);
        refresh_library(&ui, &state);
        render(&ui, &state, &Snapshot::default());
    }

    {
        let weak = ui.as_weak();
        let commands = worker.commands.clone();
        let capture_gate = capture_gate.clone();
        ui.on_toggle_listening(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    if !ui.get_listening() && !noctave_platform::microphone_allowed()? {
                        noctave_platform::request_microphone()?;
                        return Ok("Allow microphone access, then tap Start tuning.");
                    }
                    let listen = !ui.get_listening();
                    if listen {
                        capture_gate.store(true, Ordering::Release);
                    }
                    commands.send(Command::Listen(listen))?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let commands = worker.commands.clone();
        ui.on_navigate(move |page| {
            if let Some(ui) = weak.upgrade() {
                ui.set_page(page);
                if page != 0 {
                    let _ = commands.send(Command::Listen(false));
                    ui.set_listening(false);
                    ui.set_has_pitch(false);
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_short_vertical_flick(move |delta_y, x, y, page| {
            let weak = weak.clone();
            Timer::single_shot(Duration::ZERO, move || {
                if let Some(ui) = weak.upgrade()
                    && ui.get_page() == page
                    && ui.get_can_scroll_gesture()
                {
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                            position: slint::LogicalPosition::new(x, y),
                            delta_x: 0.0,
                            delta_y,
                        });
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::PointerExited);
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_preset(move |index| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    anyhow::ensure!(
                        index >= 0 && (index as usize) < state.choices.len(),
                        "Unknown tuning preset"
                    );
                    state.selected = index as usize;
                    state.open = None;
                    state.baseline = None;
                    let id = state.choice().id.clone();
                    state.data.mark_recent(&id)?;
                    state.configure()?;
                    refresh_library(&ui, &state);
                    render(&ui, &state, &Snapshot::default());
                    state.save()?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_target(move |index| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    state.select_target(if index < 0 {
                        None
                    } else {
                        Some(index as usize)
                    })?;
                    render(
                        &ui,
                        &state,
                        &Snapshot {
                            running: ui.get_listening(),
                            source: ui.get_source().to_string(),
                            ..Snapshot::default()
                        },
                    );
                    Ok("")
                });
            }
        });
    }
    {
        let commands = worker.commands.clone();
        let state = state.clone();
        ui.on_reset_session(move || {
            let mut state = state.borrow_mut();
            state.recorded_complete = false;
            state.revision += 1;
            let _ = commands.send(Command::Reset(state.revision));
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_search_presets(move |_| {
            if let Some(ui) = weak.upgrade() {
                refresh_library(&ui, &state.borrow());
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_custom(move |name, notes| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let id = format!("custom-{}-{}", timestamp(), state.data.custom_tunings.len());
                    let notes = notes.split_whitespace().collect::<Vec<_>>();
                    let tuning = custom_tuning(
                        &id,
                        name.trim(),
                        &notes,
                        ReferencePitch::new(state.data.settings.reference_hz as f32)?,
                    )?;
                    anyhow::ensure!(
                        tuning
                            .targets
                            .iter()
                            .all(|t| (16.0..=5000.0).contains(&t.frequency_hz)),
                        "Custom targets must be in the supported 16–5000 Hz range."
                    );
                    state.data.upsert_custom_tuning(tuning)?;
                    state.choices = choices(&state.data);
                    state.selected = state.choices.len() - 1;
                    state.configure()?;
                    refresh_library(&ui, &state);
                    ui.set_custom_name("".into());
                    ui.set_custom_notes("".into());
                    state.save()?;
                    Ok("Custom tuning saved locally.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_delete_custom(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    anyhow::ensure!(
                        state.choice().custom,
                        "Select a custom tuning to delete it."
                    );
                    let id = state.choice().id.clone();
                    state.data.custom_tunings.retain(|t| t.id != id);
                    state.data.favorites.retain(|item| item != &id);
                    state.data.recent_instruments.retain(|item| item != &id);
                    state.choices = choices(&state.data);
                    state.selected = 1;
                    state.configure()?;
                    refresh_library(&ui, &state);
                    state.save()?;
                    Ok("Custom tuning deleted.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_favorite(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let id = state.choice().id.clone();
                    let added = state.data.toggle_favorite(&id)?;
                    refresh_library(&ui, &state);
                    state.save()?;
                    Ok(if added {
                        "Added to favorites."
                    } else {
                        "Removed from favorites."
                    })
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_settings(move |reference, tolerance, flats, advance| { if let Some(ui) = weak.upgrade() { report(&ui, || {
        let mut state = state.borrow_mut(); let mut settings = state.data.settings.clone();
        settings.reference_hz = reference.trim().parse()?; settings.sensitivity_cents = tolerance.trim().parse()?; settings.prefer_flats = flats; settings.auto_advance = advance; settings.validate()?;
        // Keep the selected tuning inside the practical detector range.
        if let Some(tuning) = &state.choice().tuning { anyhow::ensure!(tuning.recalibrated(ReferencePitch::new(settings.reference_hz as f32)?)?.targets.iter().all(|t| (16.0..=5000.0).contains(&t.frequency_hz)), "This reference puts your selected strings outside the supported frequency range."); }
        state.data.settings = settings; state.configure()?;
        ui.set_reference_label(format!("A4 · {} Hz", state.data.settings.reference_hz).into()); state.save()?; Ok("Settings saved locally.")
      }); }});
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let shared = shared.clone();
        ui.on_capture_open(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let pitch = latest_measurement(&shared, state.revision)?;
                    state.open = Some(pitch);
                    ui.set_capture_summary(
                        format!(
                            "Open string · {:.2} Hz ± {:.1} ¢",
                            pitch.frequency_hz, pitch.uncertainty_cents
                        )
                        .into(),
                    );
                    state.select_target(None)?;
                    ui.set_locked_target(-1);
                    Ok("Now play the same string at the 12th fret.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let shared = shared.clone();
        ui.on_capture_fretted(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let open = state
                        .open
                        .ok_or_else(|| anyhow::anyhow!("Capture the open string first."))?;
                    let fretted = latest_measurement(&shared, state.revision)?;
                    let result =
                        compare_intonation(open, fretted, state.data.settings.sensitivity_cents)?;
                    ui.set_intonation_result(
                        format!(
                            "{:+.1} ¢ ± {:.1} ¢\n{}",
                            result.deviation_cents,
                            result.uncertainty_cents,
                            result.guidance()
                        )
                        .into(),
                    );
                    ui.set_capture_summary(
                        format!(
                            "Open {:.2} Hz · fret 12 {:.2} Hz",
                            open.frequency_hz, fretted.frequency_hz
                        )
                        .into(),
                    );
                    if let Some(id) = state.active_profile.clone() {
                        if let Some(profile) = state.data.profiles.iter_mut().find(|p| p.id == id) {
                            profile.setup_history.push(SetupEntry {
                                timestamp_unix_ms: timestamp(),
                                description: format!(
                                    "Intonation {:+.1} cents ± {:.1}: {}",
                                    result.deviation_cents,
                                    result.uncertainty_cents,
                                    result.guidance()
                                ),
                            });
                        }
                        state.save()?;
                        profiles::refresh(&ui, &state);
                    }
                    Ok("Intonation result is ready in Tools.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let shared = shared.clone();
        ui.on_capture_baseline(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let baseline = scan(&state, &shared)?;
                    state.baseline_id = Some(state.choice().id.clone());
                    state.baseline = Some(baseline);
                    state.revision += 1;
                    state.commands.send(Command::Reset(state.revision))?;
                    ui.set_capture_summary(
                        "Baseline saved. Play your instrument, then rescan all strings.".into(),
                    );
                    Ok("Baseline saved for this session.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let shared = shared.clone();
        ui.on_compare_stability(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    anyhow::ensure!(
                        state.baseline_id.as_deref() == Some(&state.choice().id),
                        "Save a baseline for this preset first."
                    );
                    let before = state
                        .baseline
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Save a baseline first."))?;
                    let result = analyze_stability(
                        before,
                        &scan(&state, &shared)?,
                        state.data.settings.sensitivity_cents,
                    )?;
                    let rows = result
                        .strings
                        .iter()
                        .map(|s| {
                            format!(
                                "String {}: {:+.1} ¢ · {:?}",
                                s.label, s.drift_cents, s.state
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.set_stability_result(format!("{rows}\n{}", result.guidance()).into());
                    if let Some(id) = state.active_profile.clone() {
                        if let Some(profile) = state.data.profiles.iter_mut().find(|p| p.id == id) {
                            profile.stability_history.push(StabilityEntry {
                                timestamp_unix_ms: timestamp(),
                                report: result,
                            });
                        }
                        state.save()?;
                        profiles::refresh(&ui, &state);
                    }
                    Ok("Stability result is ready in Tools.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_calculate_tension(move |scale, hz, weight| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let result = calculate_tension(
                        scale_inches_to_metres(scale.trim().parse()?)?,
                        hz.trim().parse()?,
                        weight.trim().parse()?,
                    )?;
                    ui.set_tension_result(
                        format!(
                            "{:.2} N · {:.2} lb\nEstimate based on the unit weight you provided.",
                            result.newtons, result.pounds_force
                        )
                        .into(),
                    );
                    Ok("")
                });
            }
        });
    }
    profiles::bind(&ui, state.clone());

    let timer = Timer::default();
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let shared = shared.clone();
        let mut generation = u64::MAX;
        let mut strobe = StrobeTracker::default();
        let mut previous = Instant::now();
        let mut inset_checked = Instant::now() - Duration::from_secs(1);
        let mut inset_error_reported = false;
        timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Some(error) = noctave_platform::take_async_error() {
                ui.set_message(error.into());
            }
            if inset_checked.elapsed() >= Duration::from_millis(500) {
                inset_checked = Instant::now();
                match noctave_platform::navigation_bar_inset_logical() {
                    Ok(Some(bottom)) => {
                        ui.set_platform_bottom_inset(bottom);
                        inset_error_reported = false;
                    }
                    Ok(None) => {}
                    Err(error) if !inset_error_reported => {
                        tracing::warn!(%error, "Could not read Android navigation inset");
                        inset_error_reported = true;
                    }
                    Err(_) => {}
                }
            }
            let Ok(snapshot) = shared.try_lock().map(|s| s.clone()) else {
                return;
            };
            let mut state = state.borrow_mut();
            if snapshot.revision != state.revision {
                return;
            }
            if snapshot.generation != generation {
                generation = snapshot.generation;
                render(&ui, &state, &snapshot);
                if let Some(error) = &snapshot.error {
                    ui.set_message(error.clone().into());
                }
                if snapshot.reading.is_some_and(|r| r.is_complete) && !state.recorded_complete {
                    let choice = state.choice().clone();
                    let total = snapshot.states.len() as u16;
                    let reference_hz = state.data.settings.reference_hz;
                    state.data.history.push(TuningHistoryEntry {
                        timestamp_unix_ms: timestamp(),
                        instrument_id: choice.kind.id().into(),
                        tuning_id: choice.id,
                        reference_hz,
                        tuned_targets: total,
                        total_targets: total,
                        notes: String::new(),
                    });
                    state.recorded_complete = true;
                    if let Err(error) = state.save() {
                        ui.set_message(error.to_string().into());
                    }
                }
            }
            let elapsed = previous.elapsed().as_secs_f64();
            previous = Instant::now();
            if ui.get_strobe()
                && snapshot.running
                && snapshot.updated_at.elapsed() < Duration::from_millis(500)
            {
                if let Some(reading) = snapshot.reading
                    && let (Some(pitch), Some(target)) =
                        (snapshot.measurement, reading.target_frequency_hz)
                    && let Ok(result) = strobe.update(pitch, target as f64, elapsed)
                {
                    ui.set_strobe_phase(result.phase_cycles as f32);
                }
            } else {
                strobe.reset();
            }
        });
    }

    ui.run()?;
    timer.stop();
    capture_gate.store(false, Ordering::Release);
    drop(worker);
    Ok(())
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: slint::android::AndroidApp) {
    use slint::android::android_activity::{MainEvent, PollEvent};
    let capture_gate = Arc::new(AtomicBool::new(true));
    noctave_platform::initialize(app.clone());
    let lifecycle = capture_gate.clone();
    if let Err(error) = slint::android::init_with_event_listener(app, move |event| match event {
        PollEvent::Main(MainEvent::Pause | MainEvent::Stop | MainEvent::Destroy) => {
            lifecycle.store(false, Ordering::Release);
        }
        // Resume keeps this gate closed until the user presses Start again.
        // Latching the stop also protects against a rapid Pause/Resume pair
        // between two audio-worker iterations.
        _ => {}
    })
    .map_err(anyhow::Error::from)
    .and_then(|_| run_with_capture_gate(capture_gate))
    {
        tracing::error!(%error, "Noctave failed to start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibrated_session_renders_pitch_and_string_progress() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = MainWindow::new().unwrap();
        let mut data = AppData::default();
        data.settings.reference_hz = 432.0;
        // This fixture checks calibrated pitch rendering; guided progression
        // has separate tests and would move on after the third in-tune frame.
        data.settings.auto_advance = false;
        let (commands, _) = std::sync::mpsc::channel();
        let state = AppState {
            choices: choices(&data),
            data,
            store: None,
            selected: 1,
            locked_target: None,
            revision: 1,
            commands,
            open: None,
            baseline: None,
            baseline_id: None,
            recorded_complete: false,
            active_profile: None,
        };
        let config = state.config().unwrap();
        let tuning = config.tuning.unwrap();
        let hz = tuning.targets[0].frequency_hz;
        let mut session = noctave_tuner_core::TunerSession::new(tuning, config.session).unwrap();
        let mut reading = session.observe(hz, 0.99).unwrap();
        for _ in 0..3 {
            reading = session.observe(hz, 0.99).unwrap();
        }
        let snapshot = Snapshot {
            revision: 1,
            reading: Some(reading),
            states: session.string_states().to_vec(),
            running: true,
            ..Snapshot::default()
        };
        render(&ui, &state, &snapshot);
        assert_eq!(ui.get_note(), "E2");
        assert!(ui.get_in_tune());
        assert!(ui.get_cents().abs() < 0.01);
        assert!(ui.get_session_summary().starts_with("1 / 6"));
        use slint::Model;
        let target = ui.get_targets().row_data(0).unwrap();
        assert!(target.tuned);
        assert_eq!(target.number, "6");
        assert_eq!(target.note, "E2");
        assert!(target.frequency.starts_with("80.91"));
    }

    #[test]
    fn guitar_third_string_lock_is_visible_without_a_live_pitch() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = MainWindow::new().unwrap();
        let data = AppData::default();
        let (commands, receiver) = std::sync::mpsc::channel();
        let mut state = AppState {
            choices: choices(&data),
            data,
            store: None,
            selected: 1,
            locked_target: None,
            revision: 1,
            commands,
            open: None,
            baseline: None,
            baseline_id: None,
            recorded_complete: false,
            active_profile: None,
        };
        state.select_target(Some(3)).unwrap();
        assert!(matches!(
            receiver.recv().unwrap(),
            Command::SelectTarget(Some(3), 2)
        ));
        refresh_library(&ui, &state);
        render(&ui, &state, &Snapshot::default());
        use slint::Model;
        let target = ui.get_targets().row_data(3).unwrap();
        assert_eq!(target.number, "3");
        assert_eq!(target.note, "G3");
        assert!(target.active);
        assert_eq!(ui.get_locked_target(), 3);
        assert!(ui.get_guitar_mode());
        assert!(!ui.get_has_pitch());
        assert!(!ui.get_in_tune());
        assert_eq!(ui.get_frequency(), "— Hz");
        assert!(state.select_target(Some(6)).is_err());
        assert_eq!(state.locked_target, Some(3));
        assert_eq!(state.revision, 2);
        state.select_target(None).unwrap();
        render(&ui, &state, &Snapshot::default());
        assert_eq!(ui.get_locked_target(), -1);
        state.select_target(Some(3)).unwrap();
        state.configure().unwrap();
        assert_eq!(state.locked_target, None);
    }

    #[test]
    fn setup_capture_rejects_previous_session_and_paused_microphone() {
        let pitch = PitchMeasurement::new(82.4, 0.95, 1.0).unwrap();
        let shared = std::sync::Mutex::new(Snapshot {
            revision: 2,
            measurement: Some(pitch),
            running: true,
            ..Snapshot::default()
        });
        assert!(latest_measurement(&shared, 1).is_err());
        assert!(latest_measurement(&shared, 2).is_ok());
        shared.lock().unwrap().running = false;
        assert!(latest_measurement(&shared, 2).is_err());
    }
}
