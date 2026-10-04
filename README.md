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

Open the menu beside **noctave** to choose an instrument and tuning from the sidebar, tap **Start tuning**, and play one string. A negative cents reading is flat; a positive reading is sharp. Guitar, bass, violin, and concert/tenor ukulele show detailed headstocks with circular numbered note controls; standard guitar string 3 is G3. Electric 6/7/8/9-string drawings share an original curved maple design family with inline pegs, compact centered illustrations, and controls split between the left and right. Bass 4/5/6 share an asymmetrical wood/cap silhouette with the correct peg counts. Tuning keys and shafts sit behind the wood face, with separate winding posts on the front. Acoustic, classical, 12-string, violin, and ukulele drawings use original instrument-specific contours and ornaments inspired by the supplied references. The active or locked string and peg light up using the same physical coordinates as the drawing, including paired courses and reentrant high-G ukulele. The selected string stays locked through silence, in-tune confirmation, progress reset, and microphone pause. Tap **AUTO** to release it. Guided progression applies when unlocked. **Library** contains favorites and custom tuning management. **Settings** contains A4 calibration, tuning tolerance, naming, and guided progression.

Use **Pause listening** to stop listening. Capture also stops when leaving the Tuner screen, when the application closes, and on Android background lifecycle events; returning requires a fresh Start action. Swipe left or right across the page content to move through Tuner, Library, Tools, and Settings, or use the labeled navigation icons. Pages follow horizontal swipes and settle with an animated transition; the instrument sidebar animates open and closed. Horizontal page swipes are disabled while entering text or using the instrument drawer. Tuner, Tools, and Settings keep vertical scrolling with hidden scroll indicators. The Android layout combines native safe-area insets with the actual system navigation inset reported by Android. Permission denial, missing devices, or disconnections are displayed as actionable errors; the application does not replace a failed microphone with simulated input.

Microphone estimates pass an adaptive signal-quality gate before smoothing and session updates. New notes need agreement over multiple analysis windows. Noisy or shifted fading tails clear the live Hz/cents display; a quiet, still-clean nylon sustain can continue when it agrees with the earlier measured note. Rejected input never produces a fabricated in-tune value. For a classical nylon guitar heard directly by the phone, select **Classical / nylon guitar · E Standard** and pluck again when the signal becomes too weak.

In **AUTO**, the next suggested string does not override a clearly closer newly played note. A clean sustain keeps its live reading after in-tune confirmation; only indistinguishable unison partners wait for a new pluck or muted interval. Selecting a numbered string explicitly locks it; playing a different string against that lock can legitimately show a large cents difference. In **Settings**, tapping outside an input dismisses its caret and keyboard without discarding the entered text; **Save preferences** applies the values and also leaves editing mode.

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
- `noctave-platform`: microphone permissions, private application-data paths, and Android system navigation insets.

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
cargo run --locked -p noctave-app --example preview
```

The local checks passed **90 tests**, Clippy with all targets and `-D warnings`, and formatting. The preview runner produces 66 screen, instrument, and animation renders at three sizes; representative layouts were inspected. Mouse and native-touch event checks cover taps during changing live rows, AUTO unlocking, extended 8/9-string guitar and 6-string bass controls, horizontal navigation, vertical scrolling including short flicks, keyboard focus, and opening/closing the sidebar. An ARM64 Android debug APK of approximately **63 MiB** was built and its signature, manifest, startup symbols, and 16 KiB native-library alignment verified. On 4 October 2026, the updated APK was installed over USB and opened successfully on an iQOO Z10R 5G running Android 16; a foreground screenshot confirmed circular string controls, a headstock-only illustration, and safe spacing above Android navigation and below its status bar. Generated binaries and the development tools under `.tools` are excluded from Git.

Tests cover note/calibration math, preset/course validity, guided selection, stereo PCM WAV input, synthetic pitch detection, FIR filtering, adaptive signal quality and smoothing, setup calculations, and persistence safeguards. GitHub Actions is configured for Windows/Linux Rust checks and an ARM64 Android debug APK build; a remote CI run has not yet been verified. Microphone permission and capture startup were verified on the iQOO test phone; formal real-instrument accuracy, physical lifecycle, latency, and battery validation remain pending. See [implementation status](docs/implementation-status.md) for the measured synthetic benchmark and its limits.

See [implementation status](docs/implementation-status.md) and [planning.md](planning.md) before treating the development build as release-ready. A repository license has not been selected yet.
