//! Deterministic, headless visual QA and interaction fixtures for the Luthier Studio UI.
//! Run `cargo run -p noctave-app --example preview` from the workspace root.
//! Never opens a microphone or starts the background audio worker.

use noctave_app::{
    MainWindow, PresetRow, ProfileRow, TargetRow, compact_target_number, headstock_route,
    headstock_visual_id,
};
use noctave_instruments::InstrumentKind;
use noctave_presets::{Preset, built_in_presets};
use noctave_tuner_core::{NoteNaming, ReferencePitch};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, Rgb8Pixel, SharedString, VecModel,
};
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::BufWriter,
    path::Path,
    rc::Rc,
    time::Duration,
};

struct PreviewPlatform {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for PreviewPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

fn apply_preset(ui: &MainWindow, preset: &Preset) -> anyhow::Result<()> {
    ui.set_instrument_visual(headstock_visual_id(preset.instrument).into());
    ui.set_guitar_mode(matches!(
        preset.instrument,
        InstrumentKind::ElectricGuitar6
            | InstrumentKind::ElectricGuitar7
            | InstrumentKind::ElectricGuitar8
            | InstrumentKind::ElectricGuitar9
            | InstrumentKind::AcousticGuitar
            | InstrumentKind::ClassicalGuitar
            | InstrumentKind::Guitar12
    ));
    ui.set_bass_mode(matches!(
        preset.instrument,
        InstrumentKind::Bass4 | InstrumentKind::Bass5 | InstrumentKind::Bass6
    ));
    ui.set_paired_strings(!preset.tuning.courses.is_empty());
    ui.set_tuning_title(preset.name.clone().into());
    ui.set_instrument_title(
        match preset.instrument {
            InstrumentKind::ElectricGuitar6 => "Electric 6",
            InstrumentKind::ClassicalGuitar => "Classical",
            InstrumentKind::Guitar12 => "12-String",
            InstrumentKind::Bass5 => "Bass 5",
            _ => preset.instrument.name(),
        }
        .into(),
    );
    ui.set_locked_target(-1);
    ui.set_targets(model(
        preset
            .tuning
            .targets
            .iter()
            .enumerate()
            .map(|(index, target)| -> anyhow::Result<TargetRow> {
                Ok(TargetRow {
                    note: target.note()?.name(NoteNaming::Sharps).into(),
                    number: compact_target_number(&target.label).into(),
                    label: format!(
                        "{} · {}",
                        target.label,
                        target.note()?.name(NoteNaming::Sharps)
                    )
                    .into(),
                    frequency: format!("{:.2} Hz", target.frequency(ReferencePitch::default())?)
                        .into(),
                    state: if index < 2 { "✓" } else { "" }.into(),
                    active: index == 2,
                    tuned: index < 2,
                    route: headstock_route(preset.instrument, index),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
    ));
    let first = &preset.tuning.targets[0];
    ui.set_idle_target_note(first.note()?.name(NoteNaming::Sharps).into());
    ui.set_session_summary(format!("2 / {} tuned", preset.tuning.targets.len()).into());
    Ok(())
}

fn populate(ui: &MainWindow) -> anyhow::Result<()> {
    let presets = built_in_presets();
    let classical = presets
        .iter()
        .find(|p| p.instrument == InstrumentKind::ClassicalGuitar)
        .unwrap_or(&presets[0]);
    ui.set_preset_names(model(
        std::iter::once(SharedString::from("Chromatic · any instrument"))
            .chain(
                presets
                    .iter()
                    .map(|p| format!("{} · {}", p.instrument.name(), p.name).into()),
            )
            .collect(),
    ));
    ui.set_selected_preset(1);
    apply_preset(ui, classical)?;
    let rows: Vec<PresetRow> = presets
        .iter()
        .enumerate()
        .map(|(index, preset)| PresetRow {
            title: preset.name.clone().into(),
            instrument: match preset.instrument {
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
                InstrumentKind::UkuleleConcert => "Uke Concert",
                InstrumentKind::UkuleleTenor => "Uke Tenor",
                InstrumentKind::Violin => "Violin",
                _ => preset.instrument.name(),
            }
            .into(),
            subtitle: preset
                .tuning
                .targets
                .iter()
                .filter_map(|t| t.note().ok())
                .map(|n| n.name(NoteNaming::Sharps))
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
            category: "Guitar".into(),
            favorite: index == 0,
            index: (index + 1) as i32,
        })
        .collect();
    ui.set_library(model(rows.clone()));
    ui.set_drawer_library(model(rows));
    ui.set_listening(true);
    ui.set_mic_allowed(true);
    ui.set_has_pitch(true);
    ui.set_in_tune(true);
    ui.set_note("D3".into());
    ui.set_cents(0.4);
    ui.set_cents_text("+0.4¢".into());
    ui.set_frequency("146.87 Hz".into());
    ui.set_target_frequency("146.83 Hz".into());
    ui.set_status("In tune".into());
    ui.set_signal_level(0.55);
    ui.set_source("AAudio Unprocessed · 48000 Hz · audio processed locally".into());
    ui.set_reference_label("440 Hz".into());
    ui.set_capture_summary("OPEN 82.41 HZ  ·  FRET 12 165.42 HZ".into());
    ui.set_intonation_action("→ Lengthen saddle".into());
    ui.set_intonation_result("+6.4¢ ± 1.2¢ · 12th fret sharp.".into());
    ui.set_stability_result("6 · E2   -2.1¢\n5 · A2   +0.6¢\n4 · D3   -4.2¢".into());
    ui.set_tension_result("16.05 lb  ·  71.4 N".into());
    ui.set_profile_rows(model(vec![ProfileRow {
        title: "Studio Classical · editing".into(),
        details: "classical-guitar-6-e-standard · A4 440 Hz · 25.500 in\n2 setup notes · 1 stability scans".into(),
        index: 0,
    }]));
    ui.set_history_count(4);
    Ok(())
}

fn save_png(path: &Path, width: u32, height: u32, pixels: &[Rgb8Pixel]) -> anyhow::Result<()> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let bytes = pixels
        .iter()
        .flat_map(|p| [p.r, p.g, p.b])
        .collect::<Vec<_>>();
    writer.write_image_data(&bytes)?;
    writer.finish()?;
    Ok(())
}

fn render(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
    width: u32,
    height: u32,
) -> anyhow::Result<Vec<Rgb8Pixel>> {
    // Tick once to start any property animations, then advance past 220ms
    // transitions so deterministic preview snapshots capture the settled state.
    clock.set(clock.get() + Duration::from_millis(16));
    slint::platform::update_timers_and_animations();
    clock.set(clock.get() + Duration::from_millis(320));
    slint::platform::update_timers_and_animations();
    ui.window().request_redraw();
    let mut pixels = vec![Rgb8Pixel::default(); width as usize * height as usize];
    anyhow::ensure!(
        window.draw_if_needed(|r| {
            r.render(&mut pixels, width as usize);
        }),
        "Slint did not draw preview frame"
    );
    Ok(pixels)
}

fn tap(ui: &MainWindow, clock: &Cell<Duration>, pos: LogicalPosition) {
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: pos });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    clock.set(clock.get() + Duration::from_millis(30));
    slint::platform::update_timers_and_animations();
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    clock.set(clock.get() + Duration::from_millis(50));
    slint::platform::update_timers_and_animations();
}

fn main() -> anyhow::Result<()> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(PreviewPlatform {
        window: window.clone(),
        clock: clock.clone(),
    }))?;
    let ui = MainWindow::new()?;
    populate(&ui)?;
    ui.show()?;

    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-preview");
    std::fs::create_dir_all(&output)?;
    let presets = built_in_presets();

    let (w, h) = (393u32, 852u32);
    window.set_size(PhysicalSize::new(w, h));
    ui.set_safe_top(28.0);
    ui.set_safe_bottom(24.0);

    // 1. Tuner — In Tune (Classical 6)
    ui.set_page(0);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("01-tuner-in-tune.png"), w, h, &px)?;

    // 2. Tuner — Idle Listening (quiet breathing state, no giant em-dash)
    ui.set_has_pitch(false);
    ui.set_in_tune(false);
    ui.set_note("".into());
    ui.set_cents(0.0);
    ui.set_cents_text("".into());
    ui.set_frequency("".into());
    ui.set_target_frequency("".into());
    ui.set_status("Pluck a string".into());
    ui.set_signal_level(0.32);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("02-tuner-idle.png"), w, h, &px)?;

    // 3. Tuner — Flat + Electric 6-inline strip dock
    let elec6 = presets
        .iter()
        .find(|p| p.instrument == InstrumentKind::ElectricGuitar6)
        .unwrap();
    apply_preset(&ui, elec6)?;
    ui.set_has_pitch(true);
    ui.set_in_tune(false);
    ui.set_note("E2".into());
    ui.set_cents(-7.4);
    ui.set_cents_text("-7.4¢".into());
    ui.set_frequency("82.06 Hz".into());
    ui.set_target_frequency("82.41 Hz".into());
    ui.set_locked_target(0);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("03-tuner-electric6-flat.png"), w, h, &px)?;

    // 4. Tuner — Sharp + Bass 5 + Strobe
    let bass5 = presets
        .iter()
        .find(|p| p.instrument == InstrumentKind::Bass5)
        .unwrap();
    apply_preset(&ui, bass5)?;
    ui.set_strobe(true);
    ui.set_strobe_phase(0.35);
    ui.set_note("B0".into());
    ui.set_cents(14.8);
    ui.set_cents_text("+14.8¢".into());
    ui.set_frequency("31.13 Hz".into());
    ui.set_target_frequency("30.87 Hz".into());
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("04-tuner-bass5-sharp-strobe.png"), w, h, &px)?;
    ui.set_strobe(false);

    // 5. Tuner — 12-string acoustic
    let g12 = presets
        .iter()
        .find(|p| p.instrument == InstrumentKind::Guitar12)
        .unwrap();
    apply_preset(&ui, g12)?;
    ui.set_note("E3".into());
    ui.set_cents(0.2);
    ui.set_cents_text("+0.2¢".into());
    ui.set_frequency("164.83 Hz".into());
    ui.set_target_frequency("164.81 Hz".into());
    ui.set_in_tune(true);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("05-tuner-12string.png"), w, h, &px)?;

    // 6. Quick A4 Calibration Popover
    ui.set_calibration_open(true);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("06-calibration-popover.png"), w, h, &px)?;
    ui.set_calibration_open(false);

    // 7. Library / Tunings screen
    ui.set_page(1);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("07-tunings-library.png"), w, h, &px)?;

    // 8. Setup Workbench screen
    ui.set_page(2);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("08-setup-workbench.png"), w, h, &px)?;

    // 9. Settings screen (top) + 12. Settings bottom (AboutSlint)
    ui.set_page(3);
    ui.set_settings_scroll_y(0.0);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("09-settings.png"), w, h, &px)?;
    ui.set_settings_scroll_y(-280.0);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("12-settings-bottom.png"), w, h, &px)?;
    ui.set_settings_scroll_y(0.0);

    // 10. Onboarding overlay
    ui.set_page(0);
    ui.set_onboarding_open(true);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("10-onboarding.png"), w, h, &px)?;
    ui.set_onboarding_open(false);

    // 13. Instrument selector drawer
    ui.set_drawer_open(true);
    let px = render(&ui, &window, &clock, w, h)?;
    save_png(&output.join("13-instrument-drawer.png"), w, h, &px)?;
    ui.set_drawer_open(false);

    // 11. Tablet / Landscape adaptive layout (Android 16 resizability)
    let classical = presets
        .iter()
        .find(|p| p.instrument == InstrumentKind::ClassicalGuitar)
        .unwrap();
    apply_preset(&ui, classical)?;
    ui.set_note("D3".into());
    ui.set_cents(0.4);
    ui.set_cents_text("+0.4¢".into());
    ui.set_frequency("146.87 Hz".into());
    ui.set_target_frequency("146.83 Hz".into());
    ui.set_in_tune(true);
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    window.set_size(PhysicalSize::new(820, 520));
    let px = render(&ui, &window, &clock, 820, 520)?;
    save_png(&output.join("11-tablet-landscape.png"), 820, 520, &px)?;

    // Interactive click-through verification: tap calibration button, verify popover opens
    window.set_size(PhysicalSize::new(w, h));
    ui.set_safe_top(28.0);
    ui.set_safe_bottom(24.0);
    ui.set_page(0);
    render(&ui, &window, &clock, w, h)?;
    let nav_calls = Rc::new(RefCell::new(Vec::new()));
    let nav_ref = nav_calls.clone();
    let weak = ui.as_weak();
    ui.on_navigate(move |p| {
        nav_ref.borrow_mut().push(p);
        if let Some(u) = weak.upgrade() {
            u.set_page(p);
        }
    });
    // Tap A4 button in header (~x=295, y=60)
    tap(&ui, &clock, LogicalPosition::new(295.0, 60.0));
    anyhow::ensure!(
        ui.get_calibration_open(),
        "A4 header button must open quick calibration popover"
    );
    ui.set_calibration_open(false);
    // Tap Tunings bottom tab (~x=150, y=800)
    tap(&ui, &clock, LogicalPosition::new(150.0, 800.0));
    anyhow::ensure!(
        ui.get_page() == 1 && nav_calls.borrow().as_slice() == [1],
        "Bottom nav tab click failed"
    );

    println!(
        "All 13 Swiss International preview renders and interactive checks passed -> {}",
        output.display()
    );
    ui.hide()?;
    Ok(())
}
