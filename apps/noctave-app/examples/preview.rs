//! Deterministic, headless visual fixtures for the real Slint components.
//! Run `cargo run -p noctave-app --example preview` from the workspace root.
//! This example never starts the application worker or opens a microphone.

use i_slint_core::{input::TouchPhase, lengths::LogicalPoint, platform::InternalEvent};
use noctave_app::{MainWindow, PresetRow, TargetRow, headstock_route};
use noctave_instruments::InstrumentKind;
use noctave_presets::{Preset, built_in_presets};
use noctave_tuner_core::{NoteNaming, ReferencePitch};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, LogicalPosition, Model, ModelRc, PhysicalSize, Rgb8Pixel, SharedString,
    VecModel,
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
    if let Some(count) = preset.instrument.string_count() {
        anyhow::ensure!(preset.tuning.targets.len() == usize::from(count));
    }
    ui.set_instrument_visual(preset.instrument.id().into());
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
    ui.set_instrument_title(preset.instrument.name().into());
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
                    number: target.label.clone().into(),
                    label: format!(
                        "{} · {}",
                        target.label,
                        target.note()?.name(NoteNaming::Sharps)
                    )
                    .into(),
                    frequency: format!("{:.2} Hz", target.frequency(ReferencePitch::default())?)
                        .into(),
                    state: if index < 2 { "✓" } else { "—" }.into(),
                    active: index == 0,
                    tuned: index < 2,
                    route: headstock_route(preset.instrument, index),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
    ));
    let first = &preset.tuning.targets[0];
    ui.set_note(first.note()?.name(NoteNaming::Sharps).into());
    ui.set_frequency(format!("{:.2} Hz", first.frequency(ReferencePitch::default())?).into());
    ui.set_session_summary(format!("2 / {} strings tuned", preset.tuning.targets.len()).into());
    Ok(())
}

fn populate(ui: &MainWindow) -> anyhow::Result<()> {
    let weak_ui = ui.as_weak();
    ui.on_short_vertical_flick(move |delta_y, x, y, page| {
        let weak_ui = weak_ui.clone();
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak_ui.upgrade()
                && ui.get_page() == page
                && ui.get_can_scroll_gesture()
            {
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(x, y),
                    delta_x: 0.0,
                    delta_y,
                });
                ui.window().dispatch_event(WindowEvent::PointerExited);
            }
        });
    });
    let presets = built_in_presets();
    let standard = &presets[0];
    ui.set_preset_names(model(
        std::iter::once(SharedString::from("Chromatic · any instrument"))
            .chain(
                presets
                    .iter()
                    .map(|preset| format!("{} · {}", preset.instrument.name(), preset.name).into()),
            )
            .collect(),
    ));
    ui.set_selected_preset(1);
    apply_preset(ui, standard)?;
    ui.set_library(model(
        presets
            .iter()
            .enumerate()
            .map(|(index, preset)| PresetRow {
                title: format!(
                    "{}{} · {}",
                    if index == 0 { "★ " } else { "" },
                    preset.instrument.name(),
                    preset.name
                )
                .into(),
                subtitle: preset
                    .tuning
                    .targets
                    .iter()
                    .filter_map(|target| target.note().ok())
                    .map(|note| note.name(NoteNaming::Sharps))
                    .collect::<Vec<_>>()
                    .join("  ")
                    .into(),
                index: (index + 1) as i32,
            })
            .collect(),
    ));
    ui.set_listening(true);
    ui.set_guitar_mode(true);
    ui.set_tuning_title("E Standard".into());
    ui.set_instrument_title("Guitar · 6 strings".into());
    ui.set_has_pitch(true);
    ui.set_in_tune(true);
    ui.set_note("E2".into());
    ui.set_cents(1.8);
    ui.set_cents_text("✓  IN TUNE".into());
    ui.set_frequency("82.49 Hz".into());
    ui.set_status("In tune".into());
    ui.set_session_summary("2 / 6 strings tuned".into());
    ui.set_source("Microphone · 48000 Hz · audio processed locally".into());
    ui.set_reference_label("A4 · 440 Hz".into());
    ui.set_capture_summary("Open string · 82.41 Hz ± 1.0 ¢".into());
    ui.set_intonation_result("+9.0 ¢ ± 2.0 ¢\nThe 12th-fret note is sharp. On a conventional adjustable bridge, lengthen the string by moving the saddle a little away from the nut. Retune and recheck.".into());
    ui.set_stability_result("String 6: −3.2 ¢ · Flat\nString 5: +0.8 ¢ · Stable\nString 4: −1.0 ¢ · Stable\nSmall changes can have several causes. Repeat the test before adjusting hardware.".into());
    ui.set_tension_result(
        "71.40 N · 16.05 lb\nEstimate based on the unit weight you provided.".into(),
    );
    ui.set_weight_input("0.0004".into());
    ui.set_profile_summary(
        "My electric guitar · E Standard · A4 440 Hz\nStudio acoustic · DADGAD · A4 442 Hz".into(),
    );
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
        .flat_map(|pixel| [pixel.r, pixel.g, pixel.b])
        .collect::<Vec<_>>();
    writer.write_image_data(&bytes)?;
    writer.finish()?;
    Ok(())
}

fn advance_clock(clock: &Cell<Duration>, milliseconds: u64) {
    clock.set(clock.get() + Duration::from_millis(milliseconds));
    slint::platform::update_timers_and_animations();
}

fn render_frame(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
    width: u32,
    height: u32,
    elapsed_ms: u64,
) -> anyhow::Result<Vec<Rgb8Pixel>> {
    advance_clock(clock, elapsed_ms);
    ui.window().request_redraw();
    let mut pixels = vec![Rgb8Pixel::default(); width as usize * height as usize];
    anyhow::ensure!(
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width as usize);
        }),
        "Slint did not redraw a fixture frame"
    );
    Ok(pixels)
}

fn render_interaction(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
) -> anyhow::Result<Vec<Rgb8Pixel>> {
    // Evaluating the frame starts lazy animated bindings before advancing time.
    render_frame(ui, window, clock, 440, 860, 0)?;
    render_frame(ui, window, clock, 440, 860, 350)
}

fn pixel_difference(before: &[Rgb8Pixel], after: &[Rgb8Pixel]) -> usize {
    before
        .iter()
        .zip(after)
        .filter(|(before, after)| before.r != after.r || before.g != after.g || before.b != after.b)
        .count()
}

fn check_animation(
    start: &[Rgb8Pixel],
    middle: &[Rgb8Pixel],
    end: &[Rgb8Pixel],
) -> anyhow::Result<()> {
    anyhow::ensure!(
        pixel_difference(start, middle) > 1_000 && pixel_difference(middle, end) > 1_000,
        "Transition did not produce distinct starting, intermediate and final frames"
    );
    Ok(())
}

fn save_fixture(path: &Path, width: u32, height: u32, pixels: &[Rgb8Pixel]) -> anyhow::Result<()> {
    save_png(path, width, height, pixels)?;
    println!("{}", path.display());
    Ok(())
}

fn pointer_tap_after(
    ui: &MainWindow,
    clock: &Cell<Duration>,
    position: LogicalPosition,
    release_delay_ms: u64,
) {
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    advance_clock(clock, 25);
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    advance_clock(clock, release_delay_ms);
}

fn pointer_tap(ui: &MainWindow, clock: &Cell<Duration>, position: LogicalPosition) {
    pointer_tap_after(ui, clock, position, 150);
}

fn pointer_drag(
    ui: &MainWindow,
    clock: &Cell<Duration>,
    start: LogicalPosition,
    end: LogicalPosition,
) {
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: start });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=12 {
        advance_clock(clock, 16);
        let progress = step as f32 / 12.0;
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(
                start.x + (end.x - start.x) * progress,
                start.y + (end.y - start.y) * progress,
            ),
        });
    }
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: end,
        button: slint::platform::PointerEventButton::Left,
    });
    advance_clock(clock, 150);
}

/// The Android backend dispatches InternalEvent::Touch, not the public mouse
/// Pointer* variants. Keep this development-only fixture on that exact path.
fn touch_drag(ui: &MainWindow, clock: &Cell<Duration>, points: &[LogicalPosition]) {
    touch_drag_with_timing(ui, clock, points, 16, 125);
}

fn touch_drag_with_timing(
    ui: &MainWindow,
    clock: &Cell<Duration>,
    points: &[LogicalPosition],
    move_interval_ms: u64,
    endpoint_pause_ms: u64,
) {
    let first = points[0];
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(first.x, first.y),
            phase: TouchPhase::Started,
        }));
    for pair in points.windows(2) {
        for step in 1..=12 {
            advance_clock(clock, move_interval_ms);
            let progress = step as f32 / 12.0;
            ui.window()
                .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
                    id: 0,
                    position: LogicalPoint::new(
                        pair[0].x + (pair[1].x - pair[0].x) * progress,
                        pair[0].y + (pair[1].y - pair[0].y) * progress,
                    ),
                    phase: TouchPhase::Moved,
                }));
        }
    }
    // Pause at the endpoint to test controlled panning without fling physics.
    advance_clock(clock, endpoint_pause_ms);
    let last = points[points.len() - 1];
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(last.x, last.y),
            phase: TouchPhase::Ended,
        }));
    advance_clock(clock, 150);
}

fn touch_tap(ui: &MainWindow, clock: &Cell<Duration>, position: LogicalPosition) {
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(position.x, position.y),
            phase: TouchPhase::Started,
        }));
    advance_clock(clock, 25);
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(position.x, position.y),
            phase: TouchPhase::Ended,
        }));
    advance_clock(clock, 150);
}

/// Match bright content features under vertical translation. Zero is the
/// unchanged frame; a positive offset means the content actually moved up.
fn content_scroll_translation(before: &[Rgb8Pixel], after: &[Rgb8Pixel]) -> (i32, usize) {
    const WIDTH: usize = 360;
    let mut features = Vec::new();
    for y in (78..600).step_by(2) {
        for x in (24..336).step_by(2) {
            let pixel = before[y * WIDTH + x];
            if pixel.r.max(pixel.g).max(pixel.b) > 140 {
                features.push((x, y as i32, pixel));
            }
        }
    }
    let mut best = (0, 0);
    for offset in -400..=400 {
        let matches = features
            .iter()
            .filter(|(x, y, pixel)| {
                let shifted_y = y - offset;
                if !(78..600).contains(&shifted_y) {
                    return false;
                }
                let shifted = after[shifted_y as usize * WIDTH + x];
                pixel.r.abs_diff(shifted.r) <= 6
                    && pixel.g.abs_diff(shifted.g) <= 6
                    && pixel.b.abs_diff(shifted.b) <= 6
            })
            .count();
        if matches > best.1 {
            best = (offset, matches);
        }
    }
    best
}

fn verify_native_touch_scrolling(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
) -> anyhow::Result<()> {
    let short_flicks = Rc::new(RefCell::new(Vec::new()));
    let callback_flicks = short_flicks.clone();
    let weak_ui = ui.as_weak();
    ui.on_short_vertical_flick(move |delta_y, x, y, page| {
        callback_flicks.borrow_mut().push((page, delta_y));
        let weak_ui = weak_ui.clone();
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak_ui.upgrade()
                && ui.get_page() == page
                && ui.get_can_scroll_gesture()
            {
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(x, y),
                    delta_x: 0.0,
                    delta_y,
                });
                ui.window().dispatch_event(WindowEvent::PointerExited);
            }
        });
    });
    let navigations = Rc::new(RefCell::new(Vec::new()));
    let callback_navigations = navigations.clone();
    let weak_ui = ui.as_weak();
    ui.on_navigate(move |page| {
        callback_navigations.borrow_mut().push(page);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_page(page);
        }
    });
    let selections = Rc::new(RefCell::new(Vec::new()));
    let callback_selections = selections.clone();
    ui.on_select_target(move |target| callback_selections.borrow_mut().push(target));
    let presets = built_in_presets();
    let paired = presets
        .iter()
        .find(|preset| preset.instrument == InstrumentKind::Guitar12)
        .ok_or_else(|| anyhow::anyhow!("Missing twelve-string preset"))?;
    apply_preset(ui, paired)?;
    window.set_size(PhysicalSize::new(360, 740));
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    ui.set_drawer_open(false);
    ui.set_locked_target(-1);
    ui.window().dispatch_event(WindowEvent::PointerExited);
    // Control case: the same native touch path should pan the sidebar's
    // independent ScrollView, which users reported already worked smoothly.
    ui.set_drawer_open(true);
    render_frame(ui, window, clock, 360, 740, 0)?;
    let drawer_before = render_frame(ui, window, clock, 360, 740, 350)?;
    touch_drag(
        ui,
        clock,
        &[
            LogicalPosition::new(180.0, 550.0),
            LogicalPosition::new(184.0, 220.0),
        ],
    );
    let drawer_after = render_frame(ui, window, clock, 360, 740, 500)?;
    let (drawer_offset, drawer_features) =
        content_scroll_translation(&drawer_before, &drawer_after);
    anyhow::ensure!(
        ui.get_drawer_open() && drawer_offset > 20 && drawer_features > 100,
        "Native touch control did not pan the open sidebar (offset={drawer_offset}, matching features={drawer_features})"
    );
    println!(
        "Native touch sidebar control passed: offset {drawer_offset}px/{drawer_features} matches, {} changed pixels",
        pixel_difference(&drawer_before, &drawer_after)
    );
    ui.set_drawer_open(false);
    render_frame(ui, window, clock, 360, 740, 0)?;
    render_frame(ui, window, clock, 360, 740, 350)?;
    for (page, name, start, end) in [
        (0, "Tuner image diagonal", (180.0, 540.0), (320.0, 320.0)),
        (
            0,
            "Tuner string key diagonal",
            (275.0, 455.0),
            (125.0, 230.0),
        ),
        (0, "Tuner background", (310.0, 365.0), (306.0, 140.0)),
        (1, "Library content", (310.0, 380.0), (306.0, 140.0)),
        (2, "Tools background", (330.0, 500.0), (334.0, 210.0)),
        (3, "Settings background", (330.0, 470.0), (326.0, 170.0)),
    ] {
        ui.set_page(page);
        render_frame(ui, window, clock, 360, 740, 0)?;
        render_frame(ui, window, clock, 360, 740, 350)?;
        // Setup only: each retained page starts at its top. Coverage below uses
        // touch Started/Moved/Ended in both directions, never a wheel event.
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(180.0, 350.0),
            delta_x: 0.0,
            delta_y: 10_000.0,
        });
        ui.window().dispatch_event(WindowEvent::PointerExited);
        let before = render_frame(ui, window, clock, 360, 740, 500)?;
        touch_drag(
            ui,
            clock,
            &[
                LogicalPosition::new(start.0, start.1),
                LogicalPosition::new(end.0, end.1),
            ],
        );
        let up = render_frame(ui, window, clock, 360, 740, 500)?;
        let (up_offset, up_features) = content_scroll_translation(&before, &up);
        anyhow::ensure!(
            ui.get_page() == page && navigations.borrow().is_empty(),
            "{name}: native vertical touch navigated pages"
        );
        anyhow::ensure!(
            up_offset > 20 && up_features > 100,
            "{name}: native touch did not pan upward (offset={up_offset}, matching features={up_features}, changed pixels={})",
            pixel_difference(&before, &up)
        );
        anyhow::ensure!(
            pixel_difference(&before[665 * 360..], &up[665 * 360..]) == 0,
            "{name}: upward panning moved the fixed bottom navigation"
        );
        touch_drag(
            ui,
            clock,
            &[
                LogicalPosition::new(180.0, 180.0),
                LogicalPosition::new(184.0, 550.0),
            ],
        );
        let down = render_frame(ui, window, clock, 360, 740, 500)?;
        let (down_offset, down_features) = content_scroll_translation(&up, &down);
        anyhow::ensure!(
            ui.get_page() == page && navigations.borrow().is_empty(),
            "{name}: reverse native vertical touch navigated pages"
        );
        anyhow::ensure!(
            down_offset < -20 && down_features > 100,
            "{name}: native touch did not pan downward (offset={down_offset}, matching features={down_features}, changed pixels={})",
            pixel_difference(&up, &down)
        );
        anyhow::ensure!(
            pixel_difference(&up[665 * 360..], &down[665 * 360..]) == 0,
            "{name}: downward panning moved the fixed bottom navigation"
        );
        anyhow::ensure!(
            selections.borrow().is_empty(),
            "{name}: vertical panning clicked a string key"
        );
        println!(
            "Native touch scroll passed: {name}, up {up_offset}px/{up_features} feature matches, down {down_offset}px/{down_features} feature matches; fixed navigation unchanged"
        );
    }

    ui.set_page(1);
    render_frame(ui, window, clock, 360, 740, 0)?;
    render_frame(ui, window, clock, 360, 740, 350)?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(180.0, 350.0),
        delta_x: 0.0,
        delta_y: 10_000.0,
    });
    let before_drift = render_frame(ui, window, clock, 360, 740, 500)?;
    touch_drag(
        ui,
        clock,
        &[
            LogicalPosition::new(310.0, 500.0),
            LogicalPosition::new(307.0, 460.0),
            LogicalPosition::new(100.0, 445.0),
        ],
    );
    let after_drift = render_frame(ui, window, clock, 360, 740, 500)?;
    let (drift_offset, drift_features) = content_scroll_translation(&before_drift, &after_drift);
    anyhow::ensure!(
        ui.get_page() == 1
            && navigations.borrow().is_empty()
            && drift_offset > 20
            && drift_features > 100
            && pixel_difference(&before_drift[665 * 360..], &after_drift[665 * 360..]) == 0,
        "A vertical touch that became sideways lost scroll ownership (page={}, offset={drift_offset}, matching features={drift_features}, navigations={:?})",
        ui.get_page(),
        navigations.borrow()
    );
    for (start, end, expected_page) in [
        ((310.0, 110.0), (60.0, 134.0), 2),
        ((60.0, 110.0), (310.0, 134.0), 1),
    ] {
        touch_drag(
            ui,
            clock,
            &[
                LogicalPosition::new(start.0, start.1),
                LogicalPosition::new(end.0, end.1),
            ],
        );
        render_frame(ui, window, clock, 360, 740, 0)?;
        render_frame(ui, window, clock, 360, 740, 350)?;
        anyhow::ensure!(
            ui.get_page() == expected_page,
            "Native horizontal touch did not navigate to page{expected_page}"
        );
    }
    anyhow::ensure!(navigations.borrow().as_slice() == [2, 1]);
    println!(
        "Native touch ownership checks passed: diagonal vertical pans, sideways drift after scroll onset stays in the page, subsequent left/right page swipes work"
    );
    anyhow::ensure!(
        short_flicks.borrow().is_empty(),
        "Normal native pans or horizontal swipes emitted extra scrolling: {:?}",
        short_flicks.borrow()
    );
    for (page, name, start, end) in [
        (0, "Tuner image", (180.0, 540.0), (184.0, 240.0)),
        (0, "Tuner string key", (275.0, 455.0), (279.0, 200.0)),
        (1, "Library preset row", (180.0, 380.0), (184.0, 140.0)),
        (2, "Tools content", (330.0, 500.0), (334.0, 210.0)),
        (3, "Settings content", (330.0, 470.0), (326.0, 170.0)),
    ] {
        ui.set_page(page);
        render_frame(ui, window, clock, 360, 740, 0)?;
        render_frame(ui, window, clock, 360, 740, 350)?;
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(180.0, 350.0),
            delta_x: 0.0,
            delta_y: 10_000.0,
        });
        ui.window().dispatch_event(WindowEvent::PointerExited);
        let before_fast = render_frame(ui, window, clock, 360, 740, 500)?;
        let requests_before = short_flicks.borrow().len();
        touch_drag_with_timing(
            ui,
            clock,
            &[
                LogicalPosition::new(start.0, start.1),
                LogicalPosition::new(end.0, end.1),
            ],
            4,
            0,
        );
        let after_fast = render_frame(ui, window, clock, 360, 740, 500)?;
        let (fast_offset, fast_features) = content_scroll_translation(&before_fast, &after_fast);
        anyhow::ensure!(
            ui.get_page() == page
                && fast_offset > 20
                && fast_features > 100
                && short_flicks.borrow().len() == requests_before + 1
                && pixel_difference(&before_fast[665 * 360..], &after_fast[665 * 360..]) == 0,
            "Fast native {name} flick did not scroll exactly once (offset={fast_offset}, matching features={fast_features}, requests={:?})",
            short_flicks.borrow()
        );
        touch_drag_with_timing(
            ui,
            clock,
            &[
                LogicalPosition::new(180.0, 180.0),
                LogicalPosition::new(184.0, 550.0),
            ],
            4,
            0,
        );
        let after_reverse = render_frame(ui, window, clock, 360, 740, 500)?;
        let (reverse_offset, reverse_features) =
            content_scroll_translation(&after_fast, &after_reverse);
        anyhow::ensure!(
            ui.get_page() == page
                && reverse_offset < -20
                && reverse_features > 100
                && short_flicks.borrow().len() == requests_before + 2
                && selections.borrow().is_empty()
                && navigations.borrow().as_slice() == [2, 1]
                && pixel_difference(&after_fast[665 * 360..], &after_reverse[665 * 360..]) == 0,
            "Fast native {name} reverse flick did not scroll exactly once (offset={reverse_offset}, matching features={reverse_features}, requests={:?}, selections={:?})",
            short_flicks.borrow(),
            selections.borrow()
        );
        println!(
            "Fast native {name} flicks passed: up {fast_offset}px/{fast_features} matches, down {reverse_offset}px/{reverse_features} matches; no clicked controls or moved footer"
        );
    }
    // Repeat the same coordinates without resetting hover or scroll between
    // native touches. The deferred wheel must leave the next touch fresh.
    ui.set_page(1);
    render_frame(ui, window, clock, 360, 740, 350)?;
    let mut repeated_before = render_frame(ui, window, clock, 360, 740, 0)?;
    let repeated_requests = short_flicks.borrow().len();
    for iteration in 0..2 {
        touch_drag_with_timing(
            ui,
            clock,
            &[
                LogicalPosition::new(180.0, 380.0),
                LogicalPosition::new(184.0, 140.0),
            ],
            4,
            0,
        );
        let repeated_after = render_frame(ui, window, clock, 360, 740, 500)?;
        let (offset, features) = content_scroll_translation(&repeated_before, &repeated_after);
        anyhow::ensure!(
            ui.get_page() == 1
                && offset > 20
                && features > 100
                && short_flicks.borrow().len() == repeated_requests + iteration + 1,
            "Consecutive same-coordinate native flick lost its fresh start (iteration={iteration}, offset={offset}, matches={features})"
        );
        repeated_before = repeated_after;
    }

    // Releasing above the viewport must still scroll at the original page's
    // interior anchor, instead of sending the wheel event to the header.
    let outside_requests = short_flicks.borrow().len();
    let outside_scroll_before = ui.get_active_scroll_position();
    touch_drag_with_timing(
        ui,
        clock,
        &[
            LogicalPosition::new(280.0, 100.0),
            LogicalPosition::new(284.0, 50.0),
        ],
        4,
        0,
    );
    let outside_after = render_frame(ui, window, clock, 360, 740, 500)?;
    let (outside_offset, outside_features) =
        content_scroll_translation(&repeated_before, &outside_after);
    anyhow::ensure!(
        ui.get_page() == 1
            && ui.get_active_scroll_position() < outside_scroll_before - 20.0
            && pixel_difference(&repeated_before, &outside_after) > 1_000
            && short_flicks.borrow().len() == outside_requests + 1
            && pixel_difference(&repeated_before[665 * 360..], &outside_after[665 * 360..]) == 0,
        "Native flick ending outside the viewport did not use its page anchor (offset={outside_offset}, matches={outside_features}, requests={:?})",
        short_flicks.borrow()
    );

    // The endpoint remains inside a round string key. A deferred press must
    // still distinguish this 20 px scroll from a tap and never lock the string.
    apply_preset(ui, paired)?;
    ui.set_page(0);
    render_frame(ui, window, clock, 360, 740, 350)?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(180.0, 350.0),
        delta_x: 0.0,
        delta_y: 10_000.0,
    });
    ui.window().dispatch_event(WindowEvent::PointerExited);
    render_frame(ui, window, clock, 360, 740, 500)?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(180.0, 350.0),
        delta_x: 0.0,
        delta_y: -100.0,
    });
    ui.window().dispatch_event(WindowEvent::PointerExited);
    let key_before = render_frame(ui, window, clock, 360, 740, 500)?;
    let key_requests = short_flicks.borrow().len();
    touch_drag_with_timing(
        ui,
        clock,
        &[
            LogicalPosition::new(275.0, 498.0),
            LogicalPosition::new(275.0, 518.0),
        ],
        4,
        0,
    );
    let key_after = render_frame(ui, window, clock, 360, 740, 500)?;
    let (key_offset, key_features) = content_scroll_translation(&key_before, &key_after);
    anyhow::ensure!(
        ui.get_page() == 0
            && (-21..=-19).contains(&key_offset)
            && key_features > 100
            && selections.borrow().is_empty()
            && short_flicks.borrow().len() == key_requests + 1
            && pixel_difference(&key_before[665 * 360..], &key_after[665 * 360..]) == 0,
        "Short native drag inside a string key clicked or lost scroll (offset={key_offset}, matches={key_features}, selections={:?}, requests={:?})",
        selections.borrow(),
        short_flicks.borrow()
    );
    println!(
        "Native fast-flick edge checks passed: consecutive same-coordinate touches, release outside viewport, 20 px drag ending inside round string key without locking it"
    );
    ui.window().dispatch_event(WindowEvent::PointerExited);
    Ok(())
}

fn verify_native_target_taps(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
) -> anyhow::Result<()> {
    let selections = Rc::new(RefCell::new(Vec::new()));
    let callback_selections = selections.clone();
    let weak_ui = ui.as_weak();
    ui.on_select_target(move |index| {
        callback_selections.borrow_mut().push(index);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_locked_target(index);
        }
    });
    let presets = built_in_presets();
    apply_preset(ui, &presets[0])?;
    window.set_size(PhysicalSize::new(360, 740));
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    ui.set_page(0);
    ui.set_drawer_open(false);
    ui.set_locked_target(-1);
    render_frame(ui, window, clock, 360, 740, 0)?;
    render_frame(ui, window, clock, 360, 740, 350)?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(180.0, 350.0),
        delta_x: 0.0,
        delta_y: 10_000.0,
    });
    render_frame(ui, window, clock, 360, 740, 500)?;
    let position = LogicalPosition::new(275.0, 455.0);
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(position.x, position.y),
            phase: TouchPhase::Started,
        }));
    for step in 0..5 {
        advance_clock(clock, 40);
        let rows = ui
            .get_targets()
            .iter()
            .enumerate()
            .map(|(index, mut row)| {
                row.active = index == step;
                row.tuned = (index + step) % 2 == 0;
                row.state = if row.tuned { "✓" } else { "—" }.into();
                row
            })
            .collect::<Vec<_>>();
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
            ui.set_targets(model(rows));
        }
        render_frame(ui, window, clock, 360, 740, 0)?;
    }
    ui.window()
        .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: LogicalPoint::new(position.x, position.y),
            phase: TouchPhase::Ended,
        }));
    advance_clock(clock, 150);
    anyhow::ensure!(
        selections.borrow().as_slice() == [3] && ui.get_locked_target() == 3,
        "Native held G3 tap was lost across changing 25 Hz target rows: {:?}",
        selections.borrow()
    );
    touch_tap(ui, clock, LogicalPosition::new(300.0, 388.0));
    anyhow::ensure!(
        selections.borrow().as_slice() == [3, -1] && ui.get_locked_target() == -1,
        "Native AUTO tap did not release the selected string"
    );
    // The compact electric drawing can fit shorter screens. Use the taller
    // twelve-string content when checking that a closed drawer allows panning.
    let paired = presets
        .iter()
        .find(|preset| preset.instrument == InstrumentKind::Guitar12)
        .ok_or_else(|| anyhow::anyhow!("Missing twelve-string preset"))?;
    apply_preset(ui, paired)?;
    render_frame(ui, window, clock, 360, 740, 350)?;
    touch_tap(ui, clock, LogicalPosition::new(35.0, 35.0));
    anyhow::ensure!(
        ui.get_drawer_open(),
        "Native header tap did not open sidebar"
    );
    render_frame(ui, window, clock, 360, 740, 0)?;
    render_frame(ui, window, clock, 360, 740, 350)?;
    touch_tap(ui, clock, LogicalPosition::new(278.0, 38.0));
    anyhow::ensure!(
        !ui.get_drawer_open(),
        "Native close tap did not close sidebar"
    );
    render_frame(ui, window, clock, 360, 740, 0)?;
    let before = render_frame(ui, window, clock, 360, 740, 350)?;
    touch_drag(
        ui,
        clock,
        &[
            LogicalPosition::new(180.0, 540.0),
            LogicalPosition::new(184.0, 240.0),
        ],
    );
    let after = render_frame(ui, window, clock, 360, 740, 500)?;
    let (offset, matching_features) = content_scroll_translation(&before, &after);
    anyhow::ensure!(
        ui.get_page() == 0
            && offset > 20
            && matching_features > 100
            && pixel_difference(&before[665 * 360..], &after[665 * 360..]) == 0
            && selections.borrow().as_slice() == [3, -1],
        "Closed sidebar intercepted native Tuner scroll (offset={offset}, matching features={matching_features})"
    );
    ui.window().dispatch_event(WindowEvent::PointerExited);
    println!(
        "Native target checks passed: held G3 tap survives changing 25 Hz rows, AUTO unlocks, sidebar opens/closes, Tuner scroll resumes after close with fixed navigation"
    );
    Ok(())
}

/// Exercises the production row-update pattern while a string button is held.
/// This also runs independently with `--check-live-updates`.
fn verify_live_target_updates(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
) -> anyhow::Result<()> {
    let selections = Rc::new(RefCell::new(Vec::new()));
    let callback_selections = selections.clone();
    let weak_ui = ui.as_weak();
    ui.on_select_target(move |index| {
        callback_selections.borrow_mut().push(index);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_locked_target(index);
        }
    });
    let presets = built_in_presets();
    apply_preset(ui, &presets[0])?;
    window.set_size(PhysicalSize::new(440, 860));
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    ui.set_page(0);
    ui.set_drawer_open(false);
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    render_interaction(ui, window, clock)?;
    let position = LogicalPosition::new(355.0, 460.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    // 25 Hz updates straddle delayed press forwarding and change the held
    // button's own data after its TouchArea has received the press.
    for step in 0..5 {
        advance_clock(clock, 40);
        let rows = ui
            .get_targets()
            .iter()
            .enumerate()
            .map(|(index, mut row)| {
                row.active = index == step;
                row.tuned = (index + step) % 2 == 0;
                row.state = if row.tuned { "✓" } else { "—" }.into();
                row
            })
            .collect::<Vec<_>>();
        // Same pattern as render(): keep delegates alive for same-count rows,
        // and reserve model replacement for structural count changes.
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
            ui.set_targets(model(rows));
        }
        render_frame(ui, window, clock, 440, 860, 0)?;
    }
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    advance_clock(clock, 150);
    anyhow::ensure!(
        selections.borrow().as_slice() == [3] && ui.get_locked_target() == 3,
        "Live target row updates cancelled a held G3 tap: {:?}",
        selections.borrow()
    );
    pointer_tap(ui, clock, LogicalPosition::new(380.0, 388.0));
    anyhow::ensure!(
        selections.borrow().as_slice() == [3, -1] && ui.get_locked_target() == -1,
        "AUTO tap did not release the selected string"
    );
    for (kind, selected, position) in [
        (
            InstrumentKind::ElectricGuitar8,
            0,
            LogicalPosition::new(75.0, 613.0),
        ),
        (
            InstrumentKind::ElectricGuitar9,
            8,
            LogicalPosition::new(355.0, 613.0),
        ),
        (InstrumentKind::Bass5, 4, LogicalPosition::new(355.0, 511.0)),
        (InstrumentKind::Bass6, 5, LogicalPosition::new(355.0, 562.0)),
        (
            InstrumentKind::Guitar12,
            9,
            LogicalPosition::new(355.0, 613.0),
        ),
    ] {
        let preset = presets
            .iter()
            .find(|preset| preset.instrument == kind)
            .ok_or_else(|| anyhow::anyhow!("Missing built-in {}", kind.id()))?;
        apply_preset(ui, preset)?;
        render_interaction(ui, window, clock)?;
        pointer_tap(ui, clock, position);
        anyhow::ensure!(
            selections.borrow().last() == Some(&selected) && ui.get_locked_target() == selected,
            "{} string tap did not select target {selected}: {:?}",
            kind.id(),
            selections.borrow()
        );
    }
    anyhow::ensure!(selections.borrow().as_slice() == [3, -1, 0, 8, 4, 5, 9]);
    println!(
        "Live target update checks passed: held G3 tap survives five changing 25 Hz snapshots; AUTO unlock, electric8/9, bass5/6 and twelve-string key taps reach their callbacks"
    );
    Ok(())
}

/// Dispatches real Slint events through the real page and child controls.
/// Callbacks only update this fixture's UI; they never start the application worker.
fn verify_interactions(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
    output: &Path,
) -> anyhow::Result<()> {
    let navigations = Rc::new(RefCell::new(Vec::new()));
    let callback_navigations = navigations.clone();
    let weak_ui = ui.as_weak();
    ui.on_navigate(move |page| {
        callback_navigations.borrow_mut().push(page);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_page(page);
        }
    });
    let selections = Rc::new(RefCell::new(Vec::new()));
    let callback_selections = selections.clone();
    let weak_ui = ui.as_weak();
    ui.on_select_target(move |index| {
        callback_selections.borrow_mut().push(index);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_locked_target(index);
        }
    });
    window.set_size(PhysicalSize::new(440, 860));
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    ui.set_page(0);
    ui.set_drawer_open(false);
    ui.set_locked_target(-1);
    render_interaction(ui, window, clock)?;

    // A tap on the G3 string passes through the gesture recognizer to StringKey.
    pointer_tap(ui, clock, LogicalPosition::new(355.0, 460.0));
    anyhow::ensure!(
        selections.borrow().as_slice() == [3] && ui.get_locked_target() == 3,
        "String tap was swallowed by the page gesture handler: {:?}",
        selections.borrow()
    );
    anyhow::ensure!(navigations.borrow().is_empty(), "String tap navigated");

    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 220.0),
        LogicalPosition::new(80.0, 220.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().as_slice() == [1],
        "Left swipe did not navigate Tuner to Library: {:?}",
        navigations.borrow()
    );
    render_interaction(ui, window, clock)?;
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(80.0, 110.0),
        LogicalPosition::new(350.0, 110.0),
    );
    anyhow::ensure!(
        ui.get_page() == 0 && navigations.borrow().as_slice() == [1, 0],
        "Right swipe did not navigate Library to Tuner: {:?}",
        navigations.borrow()
    );
    render_interaction(ui, window, clock)?;

    // Short horizontal drags do not count as page changes.
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 220.0),
        LogicalPosition::new(320.0, 220.0),
    );
    anyhow::ensure!(ui.get_page() == 0 && navigations.borrow().len() == 2);

    // Bottom navigation remains a normal clickable control.
    let page_start = render_interaction(ui, window, clock)?;
    pointer_tap_after(ui, clock, LogicalPosition::new(170.0, 820.0), 0);
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().as_slice() == [1, 0, 1],
        "Library navigation tap did not reach its callback"
    );
    render_frame(ui, window, clock, 440, 860, 0)?;
    let page_middle = render_frame(ui, window, clock, 440, 860, 100)?;
    let page_end = render_interaction(ui, window, clock)?;
    check_animation(&page_start, &page_middle, &page_end)?;
    save_fixture(
        &output.join("page-0-to-1-mid-440x860.png"),
        440,
        860,
        &page_middle,
    )?;
    save_fixture(
        &output.join("page-0-to-1-end-440x860.png"),
        440,
        860,
        &page_end,
    )?;
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(220.0, 105.0),
        LogicalPosition::new(220.0, 610.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().len() == 3,
        "Vertical drag changed pages"
    );

    // ScrollView intentionally disables mouse-drag panning. Wheel scrolling is
    // its public desktop input path; changed pixels prove the content moved.
    let before_scroll = render_interaction(ui, window, clock)?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(220.0, 420.0),
        delta_x: 0.0,
        delta_y: -300.0,
    });
    let after_scroll = render_interaction(ui, window, clock)?;
    let changed_pixels = pixel_difference(&before_scroll, &after_scroll);
    anyhow::ensure!(
        changed_pixels > 1_000 && ui.get_page() == 1 && navigations.borrow().len() == 3,
        "Wheel scrolling did not move Library content without navigation"
    );

    // Retained pages preserve scroll position, so scroll back before focusing Search.
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(220.0, 420.0),
        delta_x: 0.0,
        delta_y: 10_000.0,
    });
    ui.set_search("".into());
    render_interaction(ui, window, clock)?;
    pointer_tap(ui, clock, LogicalPosition::new(160.0, 184.0));
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "g".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "g".into() });
    advance_clock(clock, 50);
    anyhow::ensure!(
        ui.get_search() == "g",
        "Search field did not receive focus and keyboard input"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 110.0),
        LogicalPosition::new(80.0, 110.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().len() == 3,
        "Page swiped while a text entry had focus"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 184.0),
        LogicalPosition::new(80.0, 184.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().len() == 3,
        "Text-selection drag changed pages"
    );

    // Real navigation must blur the retained, now off-screen text input.
    let search_before_navigation = ui.get_search();
    pointer_tap(ui, clock, LogicalPosition::new(68.0, 820.0));
    anyhow::ensure!(ui.get_page() == 0 && navigations.borrow().len() == 4);
    render_interaction(ui, window, clock)?;
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "x".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "x".into() });
    anyhow::ensure!(
        ui.get_search() == search_before_navigation,
        "Hidden Search field kept keyboard focus after navigation"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 220.0),
        LogicalPosition::new(80.0, 220.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().len() == 5,
        "Navigation did not restore page gestures after text editing"
    );

    ui.set_page(0);
    let drawer_closed = render_interaction(ui, window, clock)?;
    pointer_tap_after(ui, clock, LogicalPosition::new(35.0, 35.0), 0);
    anyhow::ensure!(ui.get_drawer_open(), "Header tap did not open drawer");
    render_frame(ui, window, clock, 440, 860, 0)?;
    let drawer_opening = render_frame(ui, window, clock, 440, 860, 100)?;
    let drawer_open = render_interaction(ui, window, clock)?;
    check_animation(&drawer_closed, &drawer_opening, &drawer_open)?;
    save_fixture(
        &output.join("drawer-opening-mid-440x860.png"),
        440,
        860,
        &drawer_opening,
    )?;
    save_fixture(
        &output.join("drawer-opening-end-440x860.png"),
        440,
        860,
        &drawer_open,
    )?;
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(260.0, 90.0),
        LogicalPosition::new(60.0, 90.0),
    );
    anyhow::ensure!(
        ui.get_page() == 0 && ui.get_drawer_open() && navigations.borrow().len() == 5,
        "Open drawer allowed a page swipe"
    );
    pointer_tap_after(ui, clock, LogicalPosition::new(278.0, 38.0), 0);
    anyhow::ensure!(!ui.get_drawer_open(), "Close button did not close drawer");
    render_frame(ui, window, clock, 440, 860, 0)?;
    let drawer_closing = render_frame(ui, window, clock, 440, 860, 100)?;
    let drawer_end = render_interaction(ui, window, clock)?;
    check_animation(&drawer_open, &drawer_closing, &drawer_end)?;
    save_fixture(
        &output.join("drawer-closing-mid-440x860.png"),
        440,
        860,
        &drawer_closing,
    )?;
    save_fixture(
        &output.join("drawer-closing-end-440x860.png"),
        440,
        860,
        &drawer_end,
    )?;
    pointer_tap(ui, clock, LogicalPosition::new(355.0, 460.0));
    anyhow::ensure!(
        selections.borrow().as_slice() == [3, 3] && ui.get_locked_target() == 3,
        "Retained closed drawer intercepted an underlying string tap"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(350.0, 220.0),
        LogicalPosition::new(80.0, 220.0),
    );
    anyhow::ensure!(
        ui.get_page() == 1 && navigations.borrow().as_slice() == [1, 0, 1, 0, 1, 1],
        "Retained closed drawer intercepted an underlying page swipe"
    );
    ui.set_search("".into());
    ui.window().dispatch_event(WindowEvent::PointerExited);
    println!(
        "UI interaction checks passed: string tap, left/right swipe, short drag, animated page navigation, vertical drag, wheel scroll ({changed_pixels} changed pixels), focused entry, text selection, navigation blur, animated drawer open/close, closed drawer pass-through"
    );
    Ok(())
}

/// Settings editing keeps native entry interaction, then releases focus only
/// when the user taps the surrounding page rather than another entry.
fn verify_settings_outside_tap(
    ui: &MainWindow,
    window: &MinimalSoftwareWindow,
    clock: &Cell<Duration>,
) -> anyhow::Result<()> {
    let navigations = Rc::new(RefCell::new(Vec::new()));
    let callback_navigations = navigations.clone();
    let weak_ui = ui.as_weak();
    ui.on_navigate(move |page| {
        callback_navigations.borrow_mut().push(page);
        if let Some(ui) = weak_ui.upgrade() {
            ui.set_page(page);
        }
    });
    window.set_size(PhysicalSize::new(440, 860));
    ui.set_safe_top(0.0);
    ui.set_safe_bottom(0.0);
    ui.set_page(3);
    ui.set_drawer_open(false);
    ui.set_reference_input("".into());
    render_interaction(ui, window, clock)?;

    pointer_tap(ui, clock, LogicalPosition::new(160.0, 260.0));
    for text in ["4", "4", "2"] {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    }
    anyhow::ensure!(
        ui.get_reference_input() == "442",
        "Reference Pitch entry did not accept keyboard input"
    );

    // A second tap inside the entry must keep its focus and accept more input.
    pointer_tap(ui, clock, LogicalPosition::new(180.0, 260.0));
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "9".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "9".into() });
    anyhow::ensure!(ui.get_reference_input() == "4429");

    // Drag selection stays within the entry instead of swiping to Tools.
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(32.0, 260.0),
        LogicalPosition::new(180.0, 260.0),
    );
    anyhow::ensure!(ui.get_page() == 3 && navigations.borrow().is_empty());
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "3".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "3".into() });
    let edited_reference = ui.get_reference_input();
    anyhow::ensure!(
        edited_reference.contains('3') && edited_reference.len() < 5,
        "Reference Pitch drag did not select editable text: {edited_reference}"
    );

    pointer_tap(ui, clock, LogicalPosition::new(390.0, 205.0));
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "x".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "x".into() });
    anyhow::ensure!(
        ui.get_reference_input() == edited_reference,
        "Outside Settings tap kept the Reference Pitch entry focused"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(80.0, 110.0),
        LogicalPosition::new(350.0, 110.0),
    );
    anyhow::ensure!(
        ui.get_page() == 2
            && navigations.borrow().as_slice() == [2]
            && ui.get_reference_input() == edited_reference,
        "Outside tap did not restore page swiping while preserving the reference edit"
    );

    // Moving between entries keeps the new field focused; a Save button tap
    // dismisses that field and passes its edits to the existing save callback.
    let saved_settings = Rc::new(RefCell::new(Vec::new()));
    let callback_saved_settings = saved_settings.clone();
    ui.on_save_settings(move |reference, tolerance, _, _| {
        callback_saved_settings
            .borrow_mut()
            .push((reference.to_string(), tolerance.to_string()));
    });
    ui.set_page(3);
    ui.set_reference_input("".into());
    ui.set_tolerance_input("".into());
    render_interaction(ui, window, clock)?;
    pointer_tap(ui, clock, LogicalPosition::new(160.0, 260.0));
    for text in ["4", "4", "5"] {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    }
    pointer_tap(ui, clock, LogicalPosition::new(160.0, 362.0));
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "4".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "4".into() });
    anyhow::ensure!(
        ui.get_reference_input() == "445" && ui.get_tolerance_input() == "4",
        "Tapping the second Settings entry did not transfer focus"
    );
    pointer_tap(ui, clock, LogicalPosition::new(220.0, 550.0));
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "y".into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "y".into() });
    anyhow::ensure!(
        ui.get_reference_input() == "445"
            && ui.get_tolerance_input() == "4"
            && saved_settings.borrow().as_slice() == [("445".to_owned(), "4".to_owned())],
        "Save preferences tap failed to blur and pass the edited settings"
    );
    pointer_drag(
        ui,
        clock,
        LogicalPosition::new(80.0, 110.0),
        LogicalPosition::new(350.0, 110.0),
    );
    anyhow::ensure!(
        ui.get_page() == 2 && navigations.borrow().as_slice() == [2, 2],
        "Save preferences did not restore page gestures"
    );
    ui.set_reference_input("440".into());
    ui.set_tolerance_input("3".into());
    ui.window().dispatch_event(WindowEvent::PointerExited);
    println!(
        "Settings focus checks passed: Reference Pitch taps and text selection work; outside tap preserves edits and restores swiping; focus transfers between entries; Save passes edits and dismisses focus"
    );
    Ok(())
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

    if std::env::args().any(|argument| argument == "--check-live-updates") {
        verify_live_target_updates(&ui, &window, &clock)?;
        ui.hide()?;
        return Ok(());
    }
    if std::env::args().any(|argument| argument == "--check-touch-scroll") {
        verify_native_target_taps(&ui, &window, &clock)?;
        verify_native_touch_scrolling(&ui, &window, &clock)?;
        ui.hide()?;
        return Ok(());
    }

    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-preview");
    std::fs::create_dir_all(&output)?;
    let presets = built_in_presets();
    for (width, height, top, bottom) in [
        (440, 860, 0.0, 0.0),
        (360, 740, 0.0, 0.0),
        (393, 870, 40.0, 43.0),
    ] {
        window.set_size(PhysicalSize::new(width, height));
        ui.set_safe_top(top);
        ui.set_safe_bottom(bottom);
        apply_preset(&ui, &presets[0])?;
        for (page, name) in ["tuner", "library", "tools", "settings"].iter().enumerate() {
            ui.set_page(page as i32);
            ui.set_drawer_open(false);
            ui.set_locked_target(-1);
            ui.set_note("E2".into());
            ui.set_frequency("82.49 Hz".into());
            render_frame(&ui, &window, &clock, width, height, 0)?;
            let pixels = render_frame(&ui, &window, &clock, width, height, 500)?;
            let path = output.join(format!("{name}-{width}x{height}.png"));
            save_fixture(&path, width, height, &pixels)?;
        }
        for (name, drawer) in [("guitar-locked", false), ("drawer", true)] {
            ui.set_page(0);
            ui.set_drawer_open(drawer);
            ui.set_locked_target(3);
            ui.set_note("G3".into());
            ui.set_frequency("196.00 Hz".into());
            render_frame(&ui, &window, &clock, width, height, 0)?;
            let pixels = render_frame(&ui, &window, &clock, width, height, 500)?;
            let path = output.join(format!("{name}-{width}x{height}.png"));
            save_fixture(&path, width, height, &pixels)?;
        }
        for kind in [
            InstrumentKind::ElectricGuitar6,
            InstrumentKind::AcousticGuitar,
            InstrumentKind::ClassicalGuitar,
            InstrumentKind::ElectricGuitar7,
            InstrumentKind::ElectricGuitar8,
            InstrumentKind::ElectricGuitar9,
            InstrumentKind::Guitar12,
            InstrumentKind::Bass4,
            InstrumentKind::Bass5,
            InstrumentKind::Bass6,
            InstrumentKind::Violin,
            InstrumentKind::UkuleleConcert,
            InstrumentKind::UkuleleTenor,
        ] {
            let (index, preset) = presets
                .iter()
                .enumerate()
                .find(|(_, preset)| preset.instrument == kind)
                .ok_or_else(|| anyhow::anyhow!("Missing built-in preset for {}", kind.id()))?;
            apply_preset(&ui, preset)?;
            ui.set_selected_preset(index as i32 + 1);
            ui.set_page(0);
            ui.set_drawer_open(false);
            render_frame(&ui, &window, &clock, width, height, 0)?;
            let pixels = render_frame(&ui, &window, &clock, width, height, 500)?;
            let path = output.join(format!("instrument-{}-{width}x{height}.png", kind.id()));
            save_fixture(&path, width, height, &pixels)?;
            if kind == InstrumentKind::Guitar12 {
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(width as f32 / 2.0, height as f32 / 2.0),
                    delta_x: 0.0,
                    delta_y: -350.0,
                });
                let scrolled = render_frame(&ui, &window, &clock, width, height, 350)?;
                anyhow::ensure!(
                    pixel_difference(&pixels, &scrolled) > 1_000,
                    "Headstock did not scroll to reveal remaining keys: {}",
                    kind.id()
                );
                save_fixture(
                    &output.join(format!(
                        "instrument-{}-scrolled-{width}x{height}.png",
                        kind.id()
                    )),
                    width,
                    height,
                    &scrolled,
                )?;
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(width as f32 / 2.0, height as f32 / 2.0),
                    delta_x: 0.0,
                    delta_y: 10_000.0,
                });
                render_frame(&ui, &window, &clock, width, height, 350)?;
            }
        }
    }
    apply_preset(&ui, &presets[0])?;
    verify_live_target_updates(&ui, &window, &clock)?;
    apply_preset(&ui, &presets[0])?;
    verify_interactions(&ui, &window, &clock, &output)?;
    verify_settings_outside_tap(&ui, &window, &clock)?;
    verify_native_target_taps(&ui, &window, &clock)?;
    verify_native_touch_scrolling(&ui, &window, &clock)?;
    ui.hide()?;
    Ok(())
}
