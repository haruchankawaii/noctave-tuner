mod headstock;
mod profiles;
mod worker;

use noctave_instruments::InstrumentKind;
use noctave_presets::{built_in_presets, custom_tuning};
use noctave_pro::{
    InstrumentProfile, IntonationAction, PitchMeasurement, SetupEntry, StabilityEntry,
    StringMeasurement, StrobeTracker, analyze_stability, calculate_tension, compare_intonation,
    scale_inches_to_metres, unit_weight_lb_per_in_to_kg_per_m,
};
use noctave_storage::{AppData, JsonStore, StorageError, TuningHistoryEntry};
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
pub use headstock::{headstock_route, headstock_visual_id};

const PRIVACY_POLICY_URL: &str =
    "https://github.com/haruchankawaii/noctave-tuner/blob/main/PRIVACY.md";

#[derive(Clone)]
struct Choice {
    id: String,
    name: String,
    kind: InstrumentKind,
    tuning: Option<Tuning>,
    custom: bool,
}

#[derive(Default)]
struct RenderCache {
    initialized: bool,
    locked_target: i32,
    listening: bool,
    signal_level: f32,
    source: String,
    idle_note: String,
    note: String,
    has_pitch: bool,
    in_tune: bool,
    cents: f32,
    cents_text: String,
    frequency: String,
    target_frequency: String,
    deviation_warning: String,
    status: &'static str,
    // Target model cache key: skip all per-string String formatting at 60 Hz when unchanged
    target_choice_id: String,
    target_reference_bits: u64,
    target_prefer_flats: bool,
    target_locked: Option<usize>,
    target_active: Option<usize>,
    target_states: Vec<StringState>,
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
    last_snapshot: Snapshot,
    render_cache: RefCell<RenderCache>,
    user_paused: bool,
    permission_attempts: u8,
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
        self.last_snapshot = Snapshot::default();
        self.commands.send(Command::Configure(self.config()?))?;
        Ok(())
    }

    /// Re-apply settings without detaching the currently loaded instrument profile.
    fn reconfigure_settings(&mut self) -> anyhow::Result<()> {
        self.revision += 1;
        self.recorded_complete = false;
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

    fn save_async_history(&self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let snapshot = self.data.clone();
        std::thread::spawn(move || {
            if let Err(error) = store.save(&snapshot) {
                tracing::warn!(%error, "Background history save failed");
            }
        });
    }
}

fn kind_from_id(id: &str) -> Option<InstrumentKind> {
    InstrumentKind::ALL
        .iter()
        .copied()
        .find(|kind| kind.id() == id)
}

fn infer_custom_kind(tuning: &Tuning) -> InstrumentKind {
    if let Some(id) = tuning.instrument_id.as_deref()
        && let Some(kind) = kind_from_id(id)
    {
        return kind;
    }
    let lowest = tuning
        .targets
        .iter()
        .map(|t| t.midi_note)
        .min()
        .unwrap_or(40);
    match tuning.targets.len() {
        6 => InstrumentKind::ElectricGuitar6,
        7 => InstrumentKind::ElectricGuitar7,
        8 => InstrumentKind::ElectricGuitar8,
        9 => InstrumentKind::ElectricGuitar9,
        4 if lowest <= 36 => InstrumentKind::Bass4,
        5 if lowest <= 36 => InstrumentKind::Bass5,
        4 if lowest >= 52 => InstrumentKind::UkuleleConcert,
        _ => InstrumentKind::Chromatic,
    }
}

fn category_for(choice: &Choice) -> &'static str {
    if choice.custom {
        return "Custom";
    }
    match choice.kind {
        InstrumentKind::ElectricGuitar6
        | InstrumentKind::ElectricGuitar7
        | InstrumentKind::ElectricGuitar8
        | InstrumentKind::ElectricGuitar9
        | InstrumentKind::AcousticGuitar
        | InstrumentKind::ClassicalGuitar
        | InstrumentKind::Guitar12 => "Guitar",
        InstrumentKind::Bass4 | InstrumentKind::Bass5 | InstrumentKind::Bass6 => "Bass",
        InstrumentKind::UkuleleSoprano
        | InstrumentKind::UkuleleConcert
        | InstrumentKind::UkuleleTenor
        | InstrumentKind::UkuleleBaritone => "Ukulele",
        InstrumentKind::Violin
        | InstrumentKind::Viola
        | InstrumentKind::Cello
        | InstrumentKind::DoubleBass => "Strings",
        InstrumentKind::Mandolin | InstrumentKind::Banjo => "Folk",
        InstrumentKind::Chromatic => "Other",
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
        kind: infer_custom_kind(tuning),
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

fn short_instrument_name(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::ElectricGuitar6 => "Electric 6",
        InstrumentKind::ElectricGuitar7 => "Electric 7",
        InstrumentKind::ElectricGuitar8 => "Electric 8",
        InstrumentKind::ElectricGuitar9 => "Electric 9",
        InstrumentKind::AcousticGuitar => "Acoustic",
        InstrumentKind::ClassicalGuitar => "Classical",
        InstrumentKind::Guitar12 => "12-String",
        InstrumentKind::Bass4 => "Bass 4",
        InstrumentKind::Bass5 => "Bass 5",
        InstrumentKind::Bass6 => "Bass 6",
        InstrumentKind::UkuleleSoprano => "Uke Soprano",
        InstrumentKind::UkuleleConcert => "Uke Concert",
        InstrumentKind::UkuleleTenor => "Uke Tenor",
        InstrumentKind::UkuleleBaritone => "Uke Baritone",
        InstrumentKind::Violin => "Violin",
        InstrumentKind::Viola => "Viola",
        InstrumentKind::Cello => "Cello",
        InstrumentKind::DoubleBass => "Double Bass",
        InstrumentKind::Mandolin => "Mandolin",
        InstrumentKind::Banjo => "Banjo",
        InstrumentKind::Chromatic => "Chromatic",
    }
}

fn build_preset_rows(state: &AppState, query: &str, category: Option<&str>) -> ModelRc<PresetRow> {
    let query = query.to_lowercase();
    let naming = if state.data.settings.prefer_flats {
        NoteNaming::Flats
    } else {
        NoteNaming::Sharps
    };
    let mut rows = state
        .choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| {
            let matches_query = query.is_empty() || choice.name.to_lowercase().contains(&query);
            if !matches_query {
                return false;
            }
            match category {
                None | Some("All") => true,
                Some("Favorites") => state.data.favorites.contains(&choice.id),
                Some("Custom") => choice.custom,
                Some("Other") => {
                    matches!(category_for(choice), "Strings" | "Folk" | "Other") || choice.custom
                }
                Some(cat) => category_for(choice) == cat,
            }
        })
        .map(|(index, choice)| {
            let favorite = state.data.favorites.contains(&choice.id);
            let recent = state.data.recent_instruments.contains(&choice.id);
            let notes = choice.tuning.as_ref().map_or("All notes".into(), |tuning| {
                tuning
                    .targets
                    .iter()
                    .filter_map(|t| t.note().ok())
                    .map(|note| note.name(naming))
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            let tuning_title = choice
                .tuning
                .as_ref()
                .map_or("Chromatic", |t| t.name.as_str());
            let instrument = if choice.custom {
                "Custom"
            } else {
                short_instrument_name(choice.kind)
            };
            (
                favorite,
                recent,
                PresetRow {
                    title: tuning_title.into(),
                    instrument: instrument.into(),
                    subtitle: notes.into(),
                    category: category_for(choice).into(),
                    favorite,
                    index: index as i32,
                },
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(favorite, recent, _)| (!favorite, !recent));
    Rc::new(VecModel::from(
        rows.into_iter().map(|(_, _, row)| row).collect::<Vec<_>>(),
    ))
    .into()
}

fn refresh_library(ui: &MainWindow, state: &AppState) {
    let choice = state.choice();
    ui.set_paired_strings(choice.kind.uses_courses());
    ui.set_guitar_mode(matches!(
        choice.kind,
        InstrumentKind::ElectricGuitar6
            | InstrumentKind::ElectricGuitar7
            | InstrumentKind::ElectricGuitar8
            | InstrumentKind::ElectricGuitar9
            | InstrumentKind::AcousticGuitar
            | InstrumentKind::ClassicalGuitar
            | InstrumentKind::Guitar12
    ));
    ui.set_bass_mode(matches!(
        choice.kind,
        InstrumentKind::Bass4 | InstrumentKind::Bass5 | InstrumentKind::Bass6
    ));
    ui.set_instrument_visual(headstock_visual_id(choice.kind).into());
    ui.set_instrument_title(short_instrument_name(choice.kind).into());
    ui.set_tuning_title(
        choice
            .tuning
            .as_ref()
            .map_or("Chromatic", |tuning| tuning.name.as_str())
            .into(),
    );
    ui.set_current_is_favorite(state.data.favorites.contains(&choice.id));
    ui.set_current_is_custom(choice.custom);
    ui.set_preset_names(strings_model(
        state
            .choices
            .iter()
            .map(|item| item.name.clone().into())
            .collect(),
    ));
    ui.set_selected_preset(state.selected as i32);
    ui.set_history_count(state.data.history.len() as i32);

    let lib_query = ui.get_search().to_string();
    let category = ui.get_library_category().to_string();
    ui.set_library(build_preset_rows(state, &lib_query, Some(&category)));

    let drawer_query = ui.get_drawer_search().to_string();
    ui.set_drawer_library(build_preset_rows(state, &drawer_query, None));

    profiles::refresh(ui, state);
}

fn sync_settings_ui(ui: &MainWindow, data: &AppData) {
    let s = &data.settings;
    ui.set_reference_input(s.reference_hz.to_string().into());
    ui.set_reference_label(format!("{} Hz", s.reference_hz).into());
    ui.set_tolerance_input(s.sensitivity_cents.to_string().into());
    ui.set_prefer_flats(s.prefer_flats);
    ui.set_auto_advance(s.auto_advance);
    ui.set_strobe(s.strobe_enabled);
    ui.set_keep_screen_awake(s.keep_screen_awake);
    ui.set_haptic_feedback(s.haptic_feedback);
    ui.set_sound_feedback(s.sound_feedback);
    ui.set_reduced_motion(s.reduced_motion);
    ui.set_large_text(s.large_text);
    ui.set_history_count(data.history.len() as i32);
}

fn render(ui: &MainWindow, state: &AppState, snapshot: &Snapshot) {
    let mut cache = state.render_cache.borrow_mut();
    let force = !cache.initialized;
    let locked_i32 = state.locked_target.map_or(-1, |index| index as i32);
    if force || cache.locked_target != locked_i32 {
        ui.set_locked_target(locked_i32);
        cache.locked_target = locked_i32;
    }
    let naming = if state.data.settings.prefer_flats {
        NoteNaming::Flats
    } else {
        NoteNaming::Sharps
    };
    let reading = snapshot.reading;
    if force || cache.listening != snapshot.running {
        ui.set_listening(snapshot.running);
        cache.listening = snapshot.running;
    }
    if force
        || (snapshot.signal_level - cache.signal_level).abs() >= 0.004
        || (snapshot.signal_level == 0.0 && cache.signal_level != 0.0)
    {
        ui.set_signal_level(snapshot.signal_level);
        cache.signal_level = snapshot.signal_level;
    }
    if force || cache.source != snapshot.source {
        ui.set_source(snapshot.source.clone().into());
        cache.source.clone_from(&snapshot.source);
    }

    let reference =
        ReferencePitch::new(state.data.settings.reference_hz as f32).unwrap_or_default();

    // Idle target hint: locked string -> active target -> first string -> A4
    let idle_note = state
        .choice()
        .tuning
        .as_ref()
        .and_then(|tuning| {
            let index = state
                .locked_target
                .or_else(|| reading.and_then(|r| r.target_index))
                .unwrap_or(0);
            tuning.targets.get(index).and_then(|t| t.note().ok())
        })
        .map_or_else(|| "A4".to_owned(), |note| note.name(naming));
    if force || cache.idle_note != idle_note {
        ui.set_idle_target_note(idle_note.as_str().into());
        cache.idle_note = idle_note;
    }

    let has_pitch = reading.is_some_and(|r| r.frequency_hz.is_some());
    let in_tune = reading.is_some_and(|r| r.status == TunerStatus::InTune);
    let cents = reading.and_then(|r| r.cents).unwrap_or(0.0);

    let note_str = reading
        .and_then(|r| r.note)
        .map_or_else(String::new, |note| note.name(naming));
    if force || cache.note != note_str {
        ui.set_note(note_str.as_str().into());
        cache.note = note_str;
    }
    let pitch_toggled = force || cache.has_pitch != has_pitch;
    if pitch_toggled {
        ui.set_has_pitch(has_pitch);
        cache.has_pitch = has_pitch;
    }
    if force || cache.in_tune != in_tune {
        ui.set_in_tune(in_tune);
        cache.in_tune = in_tune;
    }
    if pitch_toggled || (cents - cache.cents).abs() >= 0.03 {
        ui.set_cents(cents);
        cache.cents = cents;
    }
    let cents_text = reading
        .and_then(|r| r.cents)
        .map_or_else(String::new, |c| format!("{c:+.1}¢"));
    if force || cache.cents_text != cents_text {
        ui.set_cents_text(cents_text.as_str().into());
        cache.cents_text = cents_text;
    }
    let freq_text = reading
        .and_then(|r| r.frequency_hz)
        .map_or_else(String::new, |hz| format!("{hz:.2} Hz"));
    if force || cache.frequency != freq_text {
        ui.set_frequency(freq_text.as_str().into());
        cache.frequency = freq_text;
    }
    let target_freq_text = reading
        .and_then(|r| r.target_frequency_hz)
        .map_or_else(String::new, |hz| format!("{hz:.2} Hz"));
    if force || cache.target_frequency != target_freq_text {
        ui.set_target_frequency(target_freq_text.as_str().into());
        cache.target_frequency = target_freq_text;
    }
    let deviation_warning = if has_pitch && cents > 100.0 {
        let semis = (cents / 100.0).round() as i32;
        format!("+{semis} semitone(s) sharp · loosen string to avoid snapping")
    } else if has_pitch && cents < -100.0 {
        let semis = (-cents / 100.0).round() as i32;
        format!("-{semis} semitone(s) flat · tighten string")
    } else {
        String::new()
    };
    if force || cache.deviation_warning != deviation_warning {
        ui.set_deviation_warning(deviation_warning.as_str().into());
        cache.deviation_warning = deviation_warning;
    }
    let status = reading.map_or("Pluck a string", |r| r.status.message());
    if force || cache.status != status {
        ui.set_status(status.into());
        cache.status = status;
    }

    // Only rebuild string TargetRows when preset, reference, active string, or states change.
    let active_target = reading.and_then(|r| r.target_index);
    let ref_bits = state.data.settings.reference_hz.to_bits();
    let targets_changed = force
        || cache.target_choice_id != state.choice().id
        || cache.target_reference_bits != ref_bits
        || cache.target_prefer_flats != state.data.settings.prefer_flats
        || cache.target_locked != state.locked_target
        || cache.target_active != active_target
        || cache.target_states != snapshot.states;
    if targets_changed {
        cache.target_choice_id.clone_from(&state.choice().id);
        cache.target_reference_bits = ref_bits;
        cache.target_prefer_flats = state.data.settings.prefer_flats;
        cache.target_locked = state.locked_target;
        cache.target_active = active_target;
        cache.target_states.clone_from(&snapshot.states);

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
                    let active = state.locked_target == Some(index) || active_target == Some(index);
                    TargetRow {
                        note: target
                            .note()
                            .map_or("?".into(), |note| note.name(naming))
                            .into(),
                        number: compact_target_number(&target.label).into(),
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
                            StringState::Untouched => "",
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
            "Chromatic".into()
        } else {
            format!("{tuned} / {} tuned", rows.len()).into()
        });

        // Update target rows in-place so live 60 Hz refreshes never cancel a held touch.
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
    cache.initialized = true;
}

/// Formats paired-course labels (e.g. `"6 · oct"`, `"6 · main"`, `"2 · 1"`)
/// into crisp 2-character button keys (`"6o"`, `"6m"`, `"2a"`) so dense 12-string
/// layouts stay legible without clipping while full labels remain accessible.
pub fn compact_target_number(label: &str) -> String {
    if let Some((course, suffix)) = label.split_once(" · ") {
        let short = match suffix {
            "oct" => "o",
            "main" => "m",
            "1" => "a",
            "2" => "b",
            other => other,
        };
        return format!("{course}{short}");
    }
    label.to_string()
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

fn active_reference_frequency(state: &AppState) -> f32 {
    let reference =
        ReferencePitch::new(state.data.settings.reference_hz as f32).unwrap_or_default();
    if let Some(tuning) = &state.choice().tuning {
        let index = state
            .locked_target
            .or_else(|| state.last_snapshot.reading.and_then(|r| r.target_index))
            .unwrap_or(0);
        if let Some(target) = tuning.targets.get(index)
            && let Ok(hz) = target.frequency(reference)
        {
            return hz;
        }
    }
    reference.hz()
}

pub fn run() -> anyhow::Result<()> {
    run_with_capture_gate(Arc::new(AtomicBool::new(true)))
}

fn run_with_capture_gate(capture_gate: Arc<AtomicBool>) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    let ui = MainWindow::new()?;
    let (store, data, load_message, storage_corrupt) =
        match noctave_platform::data_path().and_then(|path| {
            JsonStore::new(path).map_err(|_| noctave_platform::PlatformError::NoDataDirectory)
        }) {
            Ok(store) => match store.load() {
                Ok(data) => (Some(store), data, String::new(), false),
                Err(error) => {
                    let corrupt = matches!(
                        error,
                        StorageError::Corrupt { .. }
                            | StorageError::InvalidData(_)
                            | StorageError::UnsupportedSchema { .. }
                    );
                    (Some(store), AppData::default(), error.to_string(), corrupt)
                }
            },
            Err(error) => (None, AppData::default(), error.to_string(), false),
        };
    let all = choices(&data);
    let selected = data
        .recent_instruments
        .first()
        .and_then(|id| all.iter().position(|c| &c.id == id))
        .unwrap_or(1);
    let onboarding_needed = !data.settings.onboarding_completed && !storage_corrupt;
    let mic_allowed = noctave_platform::microphone_allowed().unwrap_or(false);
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
        last_snapshot: Snapshot::default(),
        render_cache: RefCell::new(RenderCache::default()),
        user_paused: false,
        permission_attempts: 0,
    };
    let worker = Worker::start(initial.config()?, capture_gate.clone());
    initial.commands = worker.commands.clone();

    // Auto-start listening when returning to Tuner with permission already granted.
    if !onboarding_needed && mic_allowed {
        capture_gate.store(true, Ordering::Release);
        let _ = initial.commands.send(Command::Listen(true));
        noctave_platform::set_keep_screen_awake(initial.data.settings.keep_screen_awake);
    }

    let state = Rc::new(RefCell::new(initial));
    let shared = worker.snapshot.clone();
    let pending_permission = Rc::new(RefCell::new(None::<Instant>));

    ui.set_message(load_message.into());
    ui.set_storage_corrupt(storage_corrupt);
    ui.set_mic_allowed(mic_allowed);
    ui.set_onboarding_open(onboarding_needed);
    {
        let state = state.borrow();
        sync_settings_ui(&ui, &state.data);
        refresh_library(&ui, &state);
        render(&ui, &state, &Snapshot::default());
    }

    {
        let weak = ui.as_weak();
        let state = state.clone();
        let commands = worker.commands.clone();
        let capture_gate = capture_gate.clone();
        let pending_permission = pending_permission.clone();
        ui.on_toggle_listening(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let allowed = noctave_platform::microphone_allowed()?;
                    ui.set_mic_allowed(allowed);
                    if !ui.get_listening() && !allowed {
                        let mut state = state.borrow_mut();
                        state.permission_attempts = state.permission_attempts.saturating_add(1);
                        if state.permission_attempts >= 2 {
                            ui.set_mic_permanently_denied(true);
                        }
                        noctave_platform::request_microphone()?;
                        *pending_permission.borrow_mut() = Some(Instant::now());
                        return Ok("Allow microphone access to begin tuning automatically.");
                    }
                    let listen = !ui.get_listening();
                    let mut state = state.borrow_mut();
                    state.user_paused = !listen;
                    if listen {
                        capture_gate.store(true, Ordering::Release);
                        noctave_platform::set_keep_screen_awake(
                            state.data.settings.keep_screen_awake,
                        );
                    } else {
                        noctave_platform::set_keep_screen_awake(false);
                    }
                    commands.send(Command::Listen(listen))?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_open_app_settings(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    noctave_platform::open_app_settings()?;
                    Ok("Enable Microphone permission in Android Settings, then return.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_open_privacy_url(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    noctave_platform::open_url(PRIVACY_POLICY_URL)?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let commands = worker.commands.clone();
        let capture_gate = capture_gate.clone();
        ui.on_navigate(move |page| {
            if let Some(ui) = weak.upgrade() {
                ui.set_page(page);
                ui.set_calibration_open(false);
                let state = state.borrow();
                if page == 0 {
                    let allowed = noctave_platform::microphone_allowed().unwrap_or(false);
                    ui.set_mic_allowed(allowed);
                    if allowed && !state.user_paused {
                        capture_gate.store(true, Ordering::Release);
                        let _ = commands.send(Command::Listen(true));
                        noctave_platform::set_keep_screen_awake(
                            state.data.settings.keep_screen_awake,
                        );
                    }
                } else if page != 2 {
                    // Stop capture when browsing Tunings or Settings; Setup allows explicit capture.
                    let _ = commands.send(Command::Listen(false));
                    noctave_platform::set_keep_screen_awake(false);
                    ui.set_listening(false);
                    ui.set_has_pitch(false);
                }
            }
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
                    let target = if index < 0 {
                        None
                    } else {
                        Some(index as usize)
                    };
                    state.select_target(target)?;
                    // Play the real open-source guitar reference pluck when a string key is tapped.
                    if target.is_some() {
                        let hz = active_reference_frequency(&state);
                        if let Ok(duration) = noctave_audio::play_reference_tone_async(hz) {
                            let _ = state.commands.send(Command::MuteUntil(
                                Instant::now() + duration.min(Duration::from_millis(850)),
                            ));
                        }
                    }
                    let mut preserved = state.last_snapshot.clone();
                    preserved.running = ui.get_listening();
                    preserved.reading = None;
                    render(&ui, &state, &preserved);
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_play_reference_tone(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let state = state.borrow();
                    let hz = active_reference_frequency(&state);
                    let duration = noctave_audio::play_reference_tone_async(hz)?;
                    let _ = state.commands.send(Command::MuteUntil(
                        Instant::now() + duration + Duration::from_millis(160),
                    ));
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
            state.last_snapshot.states.fill(StringState::Untouched);
            let _ = commands.send(Command::Reset(state.revision));
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_select_category(move |category| {
            if let Some(ui) = weak.upgrade() {
                ui.set_library_category(category);
                refresh_library(&ui, &state.borrow());
            }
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
        ui.on_search_drawer(move |_| {
            if let Some(ui) = weak.upgrade() {
                refresh_library(&ui, &state.borrow());
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_edit_current_custom(move || {
            if let Some(ui) = weak.upgrade() {
                let state = state.borrow();
                let choice = state.choice();
                if choice.custom
                    && let Some(tuning) = &choice.tuning
                {
                    let naming = if state.data.settings.prefer_flats {
                        NoteNaming::Flats
                    } else {
                        NoteNaming::Sharps
                    };
                    ui.set_custom_name(tuning.name.clone().into());
                    ui.set_custom_notes(
                        tuning
                            .targets
                            .iter()
                            .filter_map(|t| t.note().ok())
                            .map(|n| n.name(naming))
                            .collect::<Vec<_>>()
                            .join(" ")
                            .into(),
                    );
                    ui.set_custom_instrument(choice.kind.id().into());
                    ui.set_custom_editing_existing(true);
                    ui.set_custom_editor_open(true);
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_custom(move |name, notes, instrument_id| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let editing_id = if ui.get_custom_editing_existing() && state.choice().custom {
                        Some(state.choice().id.clone())
                    } else {
                        None
                    };
                    let id = editing_id.unwrap_or_else(|| {
                        format!("custom-{}-{}", timestamp(), state.data.custom_tunings.len())
                    });
                    let notes = notes.split_whitespace().collect::<Vec<_>>();
                    let mut tuning = custom_tuning(
                        &id,
                        name.trim(),
                        &notes,
                        ReferencePitch::new(state.data.settings.reference_hz as f32)?,
                    )?;
                    if kind_from_id(instrument_id.trim()).is_some() {
                        tuning = tuning.with_instrument(instrument_id.trim())?;
                    }
                    anyhow::ensure!(
                        tuning
                            .targets
                            .iter()
                            .all(|t| (16.0..=5000.0).contains(&t.frequency_hz)),
                        "Custom targets must be in the supported 16-5000 Hz range."
                    );
                    state.data.upsert_custom_tuning(tuning)?;
                    state.choices = choices(&state.data);
                    state.selected = state
                        .choices
                        .iter()
                        .position(|c| c.id == id)
                        .unwrap_or(state.choices.len().saturating_sub(1));
                    state.configure()?;
                    refresh_library(&ui, &state);
                    ui.set_custom_name("".into());
                    ui.set_custom_notes("".into());
                    ui.set_custom_editor_open(false);
                    ui.set_custom_editing_existing(false);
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
                    ui.set_custom_editor_open(false);
                    ui.set_custom_editing_existing(false);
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
        ui.on_set_quick_reference(move |hz_text| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let mut settings = state.data.settings.clone();
                    settings.reference_hz = hz_text.trim().parse()?;
                    settings.validate()?;
                    if let Some(tuning) = &state.choice().tuning {
                        anyhow::ensure!(
                            tuning
                                .recalibrated(ReferencePitch::new(settings.reference_hz as f32)?)?
                                .targets
                                .iter()
                                .all(|t| (16.0..=5000.0).contains(&t.frequency_hz)),
                            "This reference puts your selected strings outside 16-5000 Hz."
                        );
                    }
                    state.data.settings = settings;
                    state.reconfigure_settings()?;
                    sync_settings_ui(&ui, &state.data);
                    render(&ui, &state, &state.last_snapshot);
                    state.save()?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_step_reference(move |delta| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let mut settings = state.data.settings.clone();
                    let next = (settings.reference_hz + f64::from(delta)).clamp(380.0, 500.0);
                    settings.reference_hz = (next * 10.0).round() / 10.0;
                    settings.validate()?;
                    if let Some(tuning) = &state.choice().tuning {
                        anyhow::ensure!(
                            tuning
                                .recalibrated(ReferencePitch::new(settings.reference_hz as f32)?)?
                                .targets
                                .iter()
                                .all(|t| (16.0..=5000.0).contains(&t.frequency_hz)),
                            "Reference outside 16-5000 Hz range."
                        );
                    }
                    state.data.settings = settings;
                    state.reconfigure_settings()?;
                    sync_settings_ui(&ui, &state.data);
                    render(&ui, &state, &state.last_snapshot);
                    state.save()?;
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_settings(
            move |reference,
                  tolerance,
                  flats,
                  advance,
                  strobe,
                  awake,
                  haptic,
                  sound,
                  reduced_motion,
                  large_text| {
                if let Some(ui) = weak.upgrade() {
                    report(&ui, || {
                        let mut state = state.borrow_mut();
                        let mut settings = state.data.settings.clone();
                        settings.reference_hz = reference.trim().parse()?;
                        settings.sensitivity_cents = tolerance.trim().parse()?;
                        settings.prefer_flats = flats;
                        settings.auto_advance = advance;
                        settings.strobe_enabled = strobe;
                        settings.keep_screen_awake = awake;
                        settings.haptic_feedback = haptic;
                        settings.sound_feedback = sound;
                        settings.reduced_motion = reduced_motion;
                        settings.large_text = large_text;
                        settings.validate()?;
                        if let Some(tuning) = &state.choice().tuning {
                            anyhow::ensure!(
                                tuning
                                    .recalibrated(ReferencePitch::new(
                                        settings.reference_hz as f32
                                    )?)?
                                    .targets
                                    .iter()
                                    .all(|t| (16.0..=5000.0).contains(&t.frequency_hz)),
                                "This reference puts your selected strings outside 16-5000 Hz."
                            );
                        }
                        state.data.settings = settings;
                        state.reconfigure_settings()?;
                        noctave_platform::set_keep_screen_awake(
                            ui.get_listening() && state.data.settings.keep_screen_awake,
                        );
                        sync_settings_ui(&ui, &state.data);
                        refresh_library(&ui, &state);
                        render(&ui, &state, &state.last_snapshot);
                        state.save()?;
                        Ok("")
                    });
                }
            },
        );
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_clear_history(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    state.data.history.clear();
                    state.save()?;
                    ui.set_history_count(0);
                    Ok("Local tuning history cleared.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_recover_storage(move || {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let store = state
                        .store
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Local storage path unavailable."))?;
                    store.backup_and_reset(timestamp())?;
                    state.data = AppData::default();
                    state.save()?;
                    state.choices = choices(&state.data);
                    state.selected = 1;
                    state.configure()?;
                    ui.set_storage_corrupt(false);
                    sync_settings_ui(&ui, &state.data);
                    refresh_library(&ui, &state);
                    render(&ui, &state, &Snapshot::default());
                    Ok("Previous file backed up and fresh local storage initialized.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let commands = worker.commands.clone();
        let capture_gate = capture_gate.clone();
        let pending_permission = pending_permission.clone();
        ui.on_complete_onboarding(move |instrument_id, enable_mic| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    if let Some(index) = state
                        .choices
                        .iter()
                        .position(|c| c.kind.id() == instrument_id.as_str())
                    {
                        state.selected = index;
                        let id = state.choice().id.clone();
                        let _ = state.data.mark_recent(&id);
                    }
                    state.data.settings.onboarding_completed = true;
                    state.configure()?;
                    refresh_library(&ui, &state);
                    render(&ui, &state, &Snapshot::default());
                    let _ = state.save();
                    if enable_mic {
                        let allowed = noctave_platform::microphone_allowed().unwrap_or(false);
                        ui.set_mic_allowed(allowed);
                        if allowed {
                            capture_gate.store(true, Ordering::Release);
                            let _ = commands.send(Command::Listen(true));
                            noctave_platform::set_keep_screen_awake(
                                state.data.settings.keep_screen_awake,
                            );
                        } else {
                            let _ = noctave_platform::request_microphone();
                            *pending_permission.borrow_mut() = Some(Instant::now());
                            return Ok("Allow microphone access to start tuning automatically.");
                        }
                    }
                    Ok("")
                });
            }
        });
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
                            "Open captured · {:.2} Hz ± {:.1} ¢",
                            pitch.frequency_hz, pitch.uncertainty_cents
                        )
                        .into(),
                    );
                    state.select_target(None)?;
                    ui.set_locked_target(-1);
                    Ok("Open string captured. Now play fret 12 and tap Capture fret 12.")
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
                    ui.set_intonation_action(
                        match result.action {
                            IntonationAction::InTune => "✓ Intonation within tolerance",
                            IntonationAction::LengthenString => {
                                "Saddle → Move away from nut (lengthen)"
                            }
                            IntonationAction::ShortenString => {
                                "← Saddle: Move toward nut (shorten)"
                            }
                            IntonationAction::MeasureAgain => "Uncertain reading · measure again",
                        }
                        .into(),
                    );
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
                            "Open {:.2} Hz · Fret 12 {:.2} Hz",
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
                    Ok("")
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
                        "Baseline saved. Play normally, then rescan all strings.".into(),
                    );
                    Ok("Baseline saved.")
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
                    Ok("")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_calculate_tension(move |scale, hz, weight, imperial| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let scale_m = scale_inches_to_metres(scale.trim().parse()?)?;
                    let freq: f64 = hz.trim().parse()?;
                    let raw_weight: f64 = weight.trim().parse()?;
                    let density = if imperial {
                        unit_weight_lb_per_in_to_kg_per_m(raw_weight)?
                    } else {
                        raw_weight
                    };
                    let result = calculate_tension(scale_m, freq, density)?;
                    ui.set_tension_result(
                        format!(
                            "{:.2} lb  ({:.2} N)\nEstimated from provided linear mass density.",
                            result.pounds_force, result.newtons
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
        let commands = worker.commands.clone();
        let capture_gate = capture_gate.clone();
        let pending_permission = pending_permission.clone();
        let mut generation = u64::MAX;
        let mut strobe = StrobeTracker::default();
        let mut previous = Instant::now();
        let mut inset_attempts: u8 = 0;
        let mut inset_resolved = false;
        let mut inset_checked = Instant::now() - Duration::from_secs(1);
        let mut last_in_tune_key: Option<Option<usize>> = None;

        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Some(error) = noctave_platform::take_async_error() {
                ui.set_message(error.into());
            }

            // Auto-start listening immediately after Android microphone permission dialog is granted.
            let check_perm = pending_permission.borrow().is_some();
            if check_perm {
                let expired = pending_permission
                    .borrow()
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(20));
                if noctave_platform::microphone_allowed().unwrap_or(false) {
                    *pending_permission.borrow_mut() = None;
                    ui.set_mic_allowed(true);
                    ui.set_mic_permanently_denied(false);
                    ui.set_message("".into());
                    capture_gate.store(true, Ordering::Release);
                    let _ = commands.send(Command::Listen(true));
                    let awake = state.borrow().data.settings.keep_screen_awake;
                    noctave_platform::set_keep_screen_awake(awake);
                } else if expired {
                    *pending_permission.borrow_mut() = None;
                }
            }

            // Read Android system navigation inset only until resolved (capped attempts, no endless JNI spam).
            if !inset_resolved
                && inset_attempts < 6
                && inset_checked.elapsed() >= Duration::from_millis(400)
            {
                inset_checked = Instant::now();
                inset_attempts += 1;
                if let Ok(Some(bottom)) = noctave_platform::navigation_bar_inset_logical() {
                    ui.set_platform_bottom_inset(bottom);
                    inset_resolved = true;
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
                state.last_snapshot = snapshot.clone();
                render(&ui, &state, &snapshot);
                if let Some(error) = &snapshot.error {
                    ui.set_message(error.clone().into());
                }

                // Trigger subtle haptic / chime once per in-tune lock edge.
                let current_in_tune = snapshot
                    .reading
                    .filter(|r| r.status == TunerStatus::InTune)
                    .map(|r| r.target_index);
                if current_in_tune.is_some() && current_in_tune != last_in_tune_key {
                    if state.data.settings.haptic_feedback {
                        noctave_platform::trigger_in_tune_haptic();
                    }
                    if state.data.settings.sound_feedback
                        && let Ok(dur) = noctave_audio::play_in_tune_chime_async()
                    {
                        let _ = commands.send(Command::MuteUntil(
                            Instant::now() + dur + Duration::from_millis(120),
                        ));
                    }
                }
                last_in_tune_key = current_in_tune;

                if snapshot.reading.is_some_and(|r| r.is_complete) && !state.recorded_complete {
                    let choice = state.choice().clone();
                    let total = snapshot.states.len() as u16;
                    let reference_hz = state.data.settings.reference_hz;
                    if state
                        .data
                        .record_history(TuningHistoryEntry {
                            timestamp_unix_ms: timestamp(),
                            instrument_id: choice.kind.id().into(),
                            tuning_id: choice.id,
                            reference_hz,
                            tuned_targets: total,
                            total_targets: total,
                            notes: String::new(),
                        })
                        .is_ok()
                    {
                        state.recorded_complete = true;
                        ui.set_history_count(state.data.history.len() as i32);
                        state.save_async_history();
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
    noctave_platform::set_keep_screen_awake(false);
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
            noctave_platform::set_keep_screen_awake(false);
        }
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

    fn test_state(data: AppData) -> (AppState, std::sync::mpsc::Receiver<Command>) {
        let (commands, receiver) = std::sync::mpsc::channel();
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
            last_snapshot: Snapshot::default(),
            render_cache: RefCell::new(RenderCache::default()),
            user_paused: false,
            permission_attempts: 0,
        };
        (state, receiver)
    }

    #[test]
    fn calibrated_session_renders_pitch_and_string_progress() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = MainWindow::new().unwrap();
        let mut data = AppData::default();
        data.settings.reference_hz = 432.0;
        data.settings.auto_advance = false;
        let (state, _rx) = test_state(data);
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
        let (mut state, receiver) = test_state(AppData::default());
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
        assert_eq!(ui.get_frequency(), "");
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
    fn reconfigure_settings_preserves_active_profile() {
        let (mut state, _rx) = test_state(AppData::default());
        state.active_profile = Some("profile-1".into());
        state.reconfigure_settings().unwrap();
        assert_eq!(state.active_profile.as_deref(), Some("profile-1"));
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
