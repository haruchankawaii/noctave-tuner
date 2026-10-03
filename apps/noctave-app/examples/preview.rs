//! Deterministic, headless visual fixtures for the real Slint components.
//! Run `cargo run -p noctave-app --example preview` from the workspace root.
//! This example never starts the application worker or opens a microphone.

use noctave_app::{MainWindow, PresetRow, TargetRow};
use noctave_presets::built_in_presets;
use noctave_tuner_core::{NoteNaming, ReferencePitch};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, Rgb8Pixel, SharedString, VecModel};
use std::{cell::Cell, fs::File, io::BufWriter, path::Path, rc::Rc, time::Duration};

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

fn populate(ui: &MainWindow) -> anyhow::Result<()> {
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
    ui.set_targets(model(
        standard
            .tuning
            .targets
            .iter()
            .enumerate()
            .map(|(index, target)| -> anyhow::Result<TargetRow> {
                Ok(TargetRow {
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
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
    ));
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
    for (width, height) in [(440, 860), (360, 740)] {
        window.set_size(PhysicalSize::new(width, height));
        for (page, name) in ["tuner", "library", "tools", "settings"].iter().enumerate() {
            ui.set_page(page as i32);
            clock.set(clock.get() + Duration::from_millis(500));
            slint::platform::update_timers_and_animations();
            ui.window().request_redraw();
            let mut pixels = vec![Rgb8Pixel::default(); width as usize * height as usize];
            let rendered = window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, width as usize);
            });
            anyhow::ensure!(rendered, "Slint did not redraw page {name}");
            let path = output.join(format!("{name}-{width}x{height}.png"));
            save_png(&path, width, height, &pixels)?;
            println!("{}", path.display());
        }
    }
    ui.hide()?;
    Ok(())
}
