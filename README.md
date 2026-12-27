# Noctave Tuner

A Rust-first, 100% offline instrument tuner with a native Slint interface (*Swiss International* precision design).

**All tuning is free.** Version `0.1.0` ships with every instrument preset, unlimited custom tunings, reference tone playback, and the Setup Workbench (intonation, tuning stability, string tension, and instrument profiles) free and offline with no accounts, ads, analytics, or `INTERNET` permission.

## Highlights

- **Fast, allocation-free FFT-YIN pitch engine (`noctave-pitch`, `noctave-dsp`):** Streaming FIR anti-aliasing + adaptive decimation, $O(N \log N)$ FFT cross-correlation YIN (**~267–402 µs** per synthetic estimate on desktop, down from 5.6–8.6 ms), adaptive signal-quality & onset gating, and confirmed note-change acquisition.
- **Native Android AAudio capture (`noctave-audio`):** Requests `AudioInputPreset::Unprocessed` + `AudioPerformanceMode::LowLatency` via Android NDK (`minSdk = 28`) to bypass smartphone voice AGC/noise suppression, with automatic fallback to `VoiceRecognition` and `cpal`.
- **Offline Reference Tone & Subtle In-Tune Chime (`noctave-audio`):** Synthesizes harmonic-rich plucked reference tones for tuning by ear and automatically mutes microphone pitch tracking during playback.
- **Swiss International UI (`apps/noctave-app`):** Neutral matte obsidian `#0B0B0C` canvas, `1px` architectural hairlines `#242428`, sharp `2px` precision geometry, asymmetric Swiss telemetry (hero note left, cents & Hz right) over a 41-tick non-linear vernier scale with Braun vermilion `#FF3B30` off-pitch needle and signal green `#00C875` strictly for in-tune locks, bundled `Plus Jakarta Sans` (SIL OFL), per-page headers, 4-tab `Setup` workspace, instant-save `Settings`, adaptive 2-column landscape/tablet layout (`width >= 680px`), single-step onboarding, and official `AboutSlint` attribution.
- **Setup Workbench (`noctave-pro`):** Embedded live capture strip, open-vs-12th-fret intonation assistant with uncertainty-gated saddle direction, before/after tuning stability scans, SI (`kg/m`) & imperial (`lb/in`) string tension calculator with reference presets, and persistent instrument profiles.
- **Hardened local persistence (`noctave-storage`):** Versioned JSON schema, OS advisory file locks (`File::try_lock`), atomic same-directory temp replacement, bounded session history (200 entries) with one-tap **Clear history**, and corrupt-file **Backup & reset** recovery.
- **Play Store Android App Bundle shell (`apps/android`):** Thin Gradle/Kotlin AAB project (`compileSdk = 36`, `targetSdk = 36`, `minSdk = 28`, `allowBackup="false"`, `enableOnBackInvokedCallback="true"`, `useLegacyPackaging = false` for 16 KB page alignment, `debugSymbolLevel = "FULL"`, external env-var release signing).

## Run the desktop application

Install a current stable Rust toolchain (`>= 1.92`) with `rustfmt` and `clippy`. On Linux, install:

```sh
sudo apt-get install libasound2-dev libudev-dev libfontconfig1-dev libxkbcommon-dev pkg-config
```

Run from the workspace root:

```sh
cargo run --locked -p noctave-app --bin noctave-tuner
```

## Run the pitch CLI

Process synthetic tones or local WAV files without the GUI:

```sh
cargo run --locked -p noctave-cli -- --tone 82.4069
cargo run --locked -p noctave-cli -- --wav path/to/guitar.wav
cargo run --locked -p noctave-cli -- --list-presets
cargo run --locked -p noctave-cli -- --tone 73.4162 --preset electric-guitar-6-drop-d
cargo run --locked -p noctave-cli -- --tone 432 --reference 432
cargo run --locked -p noctave-cli -- --benchmark
```

## Build Android App Bundle (`.aab`)

See [Android build & Play Store packaging guide](docs/android.md) for SDK 36, NDK r30, `cargo-ndk`, Gradle `.aab` bundling, 16 KB alignment checks, and real-device validation steps:

```powershell
./scripts/build-android-aab.ps1 -ValidateOnly
./scripts/build-android-aab.ps1 -Configuration Debug
```

For release builds, supply signing credentials via environment variables (`NOCTAVE_KEYSTORE_PATH`, `NOCTAVE_KEYSTORE_PASSWORD`, `NOCTAVE_KEY_ALIAS`, `NOCTAVE_KEY_PASSWORD`) — never commit keystores or secrets into Git.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo run --locked -p noctave-app --example preview
cargo deny check
```

## Architecture

- `crates/noctave-audio`: Android AAudio `Unprocessed` capture, `cpal` desktop capture, bounded ring buffer, and offline reference-tone/chime synthesizer.
- `crates/noctave-dsp`: Streaming FIR decimation, DC/RMS envelope extraction, adaptive signal-quality gate, and pitch smoother.
- `crates/noctave-pitch`: Allocation-free $O(N \log N)$ FFT-YIN pitch detector.
- `crates/noctave-tuner-core`: Note/MIDI math, calibration, cents, target hysteresis, and guided session state.
- `crates/noctave-instruments`: Instrument detection profiles and ranges.
- `crates/noctave-presets`: Built-in presets (including physically ordered 12-string courses) and custom tuning construction.
- `crates/noctave-storage`: Versioned atomic JSON persistence with OS file locks, bounded history, and corrupt-file recovery.
- `crates/noctave-pro`: Intonation, stability, strobe, and string tension math.
- `crates/noctave-platform`: Hardened JNI bridges (`RECORD_AUDIO`, system insets, `FLAG_KEEP_SCREEN_ON`, `performHapticFeedback`, App Settings, HTTPS-only URL launch).
- `apps/noctave-app`: Slint UI (`ui/app.slint`), audio worker, headstock routing, and headless visual QA runner (`examples/preview.rs`).
- `apps/android`: Gradle/Kotlin Android App Bundle shell for Google Play distribution.

## Privacy & Licenses

- Privacy & local data policy: [PRIVACY.md](PRIVACY.md)
- Third-party attribution (Slint Royalty-Free License, SIL OFL fonts, Rust crates): [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)
- Implementation status & remaining real-device release steps: [docs/implementation-status.md](docs/implementation-status.md)
