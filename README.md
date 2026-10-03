# Noctave Tuner

A Rust-first, offline instrument tuner with a native Slint interface.

**All tuning is free. Advanced setup is Pro.** This `0.1.0` development build includes the setup tools for validation without billing, ads, accounts, or purchase checks. It is a working implementation toward [the product plan](planning.md), with Android as the intended first release platform and a desktop application for development and testing. It is not a production `v1.0` release.

## What is implemented

- Live microphone capture, a reusable YIN pitch detector, streaming FIR filtering with adaptive analysis-rate reduction, confidence gating, frequency stabilization, note/octave mapping, Hz and cents displays, and clear no-signal/noisy/unstable states.
- Chromatic mode, guided tuning, automatic target selection with hysteresis, manual string selection, and optional automatic progression after a settled note.
- A free preset library for electric 6/7/8/9-string guitars, acoustic and classical guitar, paired 12-string guitar, 4/5/6-string bass, ukulele, violin, viola, cello, double bass, mandolin, and banjo. Instrument definitions include different detection ranges and analysis-window defaults.
- Standard, drop, open, alternate, and custom tunings. Custom notes include octaves, for example `D2 A2 D3 G3 B3 E4`. There is no limit on the number of saved custom presets.
- Local reference-pitch calibration, cents tolerance, sharp/flat naming, favorites, recent selections, completed-session summaries, and instrument profiles with save/load/edit/delete, scale length, gauge metadata, notes, and setup/stability history.
- Intonation comparison with uncertainty-aware saddle guidance, before/after tuning stability scans, a phase-like strobe visual, and a string tension calculator using explicit manufacturer unit weight.

Preset availability is not a claim that every instrument has been validated on a phone. The detector is monophonic: play one string at a time, and mute the paired string when tuning a course. See [implementation status](docs/implementation-status.md) for release gaps and validation limits.

## Run the desktop application

Install a current stable Rust toolchain with `rustup`, including `rustfmt` and `clippy`. On Windows, the MSVC toolchain also needs the C++ build tools and Windows SDK. On Linux, the CI configuration installs these native dependencies:

```sh
sudo apt-get install libasound2-dev libudev-dev libfontconfig1-dev libxkbcommon-dev pkg-config
```

Run from the repository directory:

```sh
cargo run -p noctave-app --bin noctave-tuner
```

Choose a preset, tap **Start tuning**, and play one string. A negative cents reading is flat; a positive reading is sharp. Tap a string row to hold that target, or **Auto-detect string** to return to automatic matching. **Library** contains the preset search and custom tuning editor. **Settings** contains A4 calibration, tuning tolerance, naming, and guided progression.

Use **Pause microphone** to stop listening. Capture also stops when leaving the Tuner screen, when the application closes, and on Android background lifecycle events. Permission denial, missing devices, or disconnections are displayed as actionable errors; the application does not replace a failed microphone with simulated input.

For setup tools, capture the notes using **Setup measurements** on the Tuner screen, then open **Tools** to read the results. An intonation scan needs a settled open-string reading and a reading of the same string at fret 12. A stability scan needs a baseline of every string and a later rescan. Enable the strobe visual in Settings. The tension form accepts scale length in inches, frequency in Hz, and linear mass density in kg/m; string gauge alone is insufficient.

The instrument profile editor in Tools saves the current preset and calibration together with a name, optional scale length in inches, optional gauges in inches separated by spaces, and notes. Enter one gauge per physical string, in target-row order, or leave the entire gauge list blank. **Load** restores the preset and reference with the microphone paused; **Save** updates the active profile while preserving its setup history. Start a new profile to save another instrument. Intonation and stability results captured with an active profile are associated with that profile locally. A profile whose custom preset was deleted reports the missing tuning instead of choosing a replacement silently.

## Run the pitch CLI

The CLI is useful for deterministic detector checks before using a microphone. It processes generated tones or an existing WAV file locally:

```sh
cargo run -p noctave-cli -- --tone 82.4069
cargo run -p noctave-cli -- --wav path/to/guitar.wav
cargo run -p noctave-cli -- --list-presets
cargo run -p noctave-cli -- --tone 73.4162 --preset electric-guitar-6-drop-d
cargo run -p noctave-cli -- --tone 432 --reference 432
cargo run -p noctave-cli -- --benchmark
```

Use `--list-presets` for the actual preset IDs in this checkout. Synthetic tones and benchmarks validate software behavior; they do not establish microphone latency, power consumption, or performance on a particular phone.

## Build Android

Untuk mencoba APK yang sudah dibangun di HP, ikuti [panduan instalasi dan tes pertama](docs/android.md#tes-langsung-di-hp). File lokalnya adalah `artifacts/noctave-tuner-0.1.0-arm64-debug.apk`; diperlukan Android 8.0+ dengan dukungan ARM64.

The shared application exports an Android activity entry point, declares microphone permission, and targets an ARM64 APK. On Windows, the project includes a prerequisite-checking packaging script:

```powershell
./scripts/build-android.ps1 -ValidateOnly
./scripts/build-android.ps1
```

See [Android setup and packaging](docs/android.md) for the SDK, NDK, Java, Rust target, `cargo-apk`, APK installation, and device-validation workflow. The debug package is for development. Release signing and store publication require a separately managed signing identity; no signing secret belongs in the repository.

## Architecture

Most application behavior lives in platform-independent Rust crates:

- `noctave-audio`: microphone input, sample conversion, and a bounded ring buffer.
- `noctave-dsp`: RMS/DC handling, streaming FIR decimation, and reusable smoothing utilities.
- `noctave-pitch`: YIN detection and pitch confidence, independent of instruments and UI.
- `noctave-tuner-core`: notes, calibration, cents, matching, and guided-session state.
- `noctave-instruments`: instrument definitions and detection profiles.
- `noctave-presets`: built-in presets, paired courses, and custom tuning construction.
- `noctave-storage`: versioned local JSON, settings, presets, favorites, and profile/history data.
- `noctave-pro`: validated intonation, stability, strobe, and tension calculations.
- `noctave-platform`: microphone permissions and private application-data paths.

`apps/noctave-app` connects these crates to the Slint interface. The audio callback only converts and queues samples; a worker performs detection and session updates. A streaming FIR filter suppresses aliasing before reducing the sample rate when the selected detection range permits it, and analysis buffers are reused. The UI reads snapshots without performing YIN work. `apps/noctave-cli` provides file/synthetic analysis without the GUI.

## Local data and privacy

Microphone audio is processed on the device and is never uploaded or retained as a recording. The runtime has no required account, cloud dependency, advertising SDK, or analytics service. Only user settings, saved tuning/profile metadata, and tuning-session summaries are persisted.

Default settings files are:

- Windows: `%LOCALAPPDATA%\NoctaveTuner\settings.json`.
- Android: `settings.json` in the application's private files directory.
- Other desktop platforms: `$XDG_DATA_HOME/NoctaveTuner/settings.json`, falling back to `$HOME/.local/share/NoctaveTuner/settings.json`.

For desktop testing, `NOCTAVE_DATA_DIR` can select another **absolute** directory. Writes validate the data, synchronize a temporary file, and replace the destination atomically. Corrupt, invalid, or newer-schema files are preserved and reported. If a process terminates while writing, a stale companion lock may require recovery after ensuring the application is closed; it is never silently bypassed.

See [PRIVACY.md](PRIVACY.md) for the development build's data handling.

## Check the project

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
```

The completed local checks passed **60 tests**, whole-workspace Clippy with all targets and `-D warnings`, and formatting. Eight headless screen renders at `440 × 860` and `360 × 740` were inspected and their layouts corrected. An ARM64 Android debug APK of approximately **61 MiB** was built and its signature, manifest, startup symbols, and 16 KiB native-library alignment verified. On 4 October 2026, the updated APK was installed over USB and opened successfully on an iQOO Z10R 5G running Android 16. Generated binaries and the development tools under `.tools` are excluded from Git.

Tests cover note/calibration math, preset/course validity, guided selection, stereo PCM WAV input, synthetic pitch detection, FIR filtering, confidence and smoothing, setup calculations, and persistence safeguards. GitHub Actions is configured for Windows/Linux Rust checks and an ARM64 Android debug APK build; a remote CI run has not yet been verified. Microphone permission and capture startup were verified on the iQOO test phone; real-instrument accuracy, physical lifecycle, latency, and battery testing remain unperformed. See [implementation status](docs/implementation-status.md) for the measured synthetic benchmark and its limits.

See [implementation status](docs/implementation-status.md) and [planning.md](planning.md) before treating the development build as release-ready. A repository license has not been selected yet.
