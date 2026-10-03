# Implementation status

Status date: **4 October 2026 (Asia/Jakarta)**. Version: **0.1.0 development build**.

The repository now contains executable application code, a shared Rust tuner engine, a Slint desktop/Android application, local persistence, and a pitch-analysis CLI. The implementation covers the core MVP and selected foundations from later milestones. Version `0.1.0` does not mean that every item in `planning.md`, or the real-device success criterion, has been completed.

## Functional application features

The Tuner screen connects to the default microphone and displays a detected note, octave, frequency, signed cents deviation, target rows, and readable tuning states. Detection runs on a worker thread through a bounded ring buffer. A streaming FIR filter suppresses aliasing before adaptive sample-rate reduction when the selected frequency range permits it; detection windows and working buffers are reused. No-signal, weak-signal, noisy, unstable, disconnected-device, and permission failures have user-facing messages. Starting or stopping capture is explicit, and capture is released when the tuner is left or the Android activity moves to the background.

Both chromatic sessions and instrument-target sessions are implemented. Guided tuning keeps per-target progress, allows manual target locking, and supports optional automatic progression after settled readings. A4 calibration affects target calculations rather than only the displayed reference label.

The Library screen searches the built-in catalog, marks favorites, prioritizes recent selections, and creates/deletes custom presets. The catalog includes electric guitar variants, acoustic/classical guitars, paired 12-string guitar, common bass and ukulele variants, violin-family instruments, double bass, mandolin, and banjo. Course relationships survive serialization; the current tuner displays individual course-member rows. This remains a one-note-at-a-time detector, including for paired strings.

Settings expose reference pitch, in-tune cents tolerance, sharp/flat preference, and guided progression. Local JSON also has fields for theme, haptics, sound feedback, screen-awake preference, reduced motion, and larger text. Those stored fields are a data foundation: corresponding platform behavior and complete UI controls are not yet implemented.

Completed tuning sessions produce local metadata summaries. Instrument profiles can be created, loaded, edited, and deleted in the GUI. Profiles save the current tuning/calibration, optional scale length, per-string gauge metadata, and notes. Loading validates the saved preset and calibration, pauses capture, clears old measurements, restores the current preset/reference and editor fields, and requires a fresh tuning session. Editing preserves profile identity and prior setup/stability history. Deleting a referenced custom preset produces a clear missing-tuning error when its profile is loaded. Staged profile changes reach active application state only after local persistence succeeds.

## Advanced tools available for validation

There is no purchase requirement in this development build. Basic tuning and all presets remain freely accessible. No billing integration, cached entitlement, restore-purchase flow, or advertising integration is present.

- **Intonation:** compares a settled open string with its fretted octave. Combined uncertainty and confidence gate saddle-direction advice. Sharp fretted notes imply more speaking length; flat notes imply less. The result does not claim an exact adjustment distance, and unreliable or implausible octave readings request another measurement.
- **Stability:** matches unique string labels between complete before/after scans, reports signed drift and uncertainty, and excludes uncertain readings from aggregate results. Guidance describes possible contributors without diagnosing a hardware fault. Intonation and stability results captured with an active instrument profile are saved in that profile's setup/stability history; profile rows show history counts and latest results.
- **Strobe:** presents circular, phase-like movement from the frequency difference, with confidence gating. It is a visual precision aid rather than a direct optical phase measurement. Device refresh behavior and jitter still need measurement.
- **Tension:** estimates static tension from scale length, frequency, and manufacturer-supplied linear mass density. The core supports per-string multiscale lengths and set totals. The current GUI calculates one string at a time. Gauge alone never substitutes for unit weight; gauge suggestions and a manufacturer string database are not implemented.

String tension calculations use `T = mu * (2 * L * f)^2` with `L` in metres, `f` in Hz, `mu` in kg/m, and output in newtons. Tests compare SI results with the [D'Addario published unit-weight formula](https://www.daddario.com/globalassets/pdfs/accessories/tension_chart_13934.pdf), accounting for its approximate imperial gravitational conversion. Real string construction and stiffness can affect the estimate.

## Persistence and privacy safeguards

The storage schema is explicitly versioned. Load and save validate settings, tunings, identifiers, profile values, and history. Temporary-file synchronization and same-directory replacement protect the destination from partial writes. A companion lock prevents concurrent cooperating writers. Existing corrupt, invalid, or unsupported-version files are preserved, with errors surfaced to the application. Automatic corruption repair, schema migration, backup restore, and stale-lock recovery are not provided yet.

No raw microphone audio is retained or sent over the network. Capture buffers and live measurements are held in memory; only settings and metadata are saved locally. The platform layer resolves application-data locations and Android microphone permission. See [the privacy document](../PRIVACY.md) for locations and deletion behavior.

## Verification and packaging

The project has unit and synthetic-audio suites for note conversion, calibration, tuning/course consistency, session behavior, DSP, YIN pitch detection, and setup/persistence logic. Synthetic cases exercise guitar/bass frequencies, different sample rates, harmonics, noise, and invalid inputs. The pitch CLI can process generated tones or WAV files and report synthetic benchmark results.

The final local `cargo test --locked --workspace --all-targets` check passed **60 tests**: 9 application, 3 CLI, 10 DSP, 2 instrument, 10 pitch, 4 preset, 6 Pro, 7 storage, and 9 tuner-core tests. Whole-workspace Clippy with all targets and `-D warnings` passed, and formatting was clean. Coverage includes stereo PCM WAV input, six FIR filtering cases, calibrated session rendering, stale/paused setup-capture rejection, background interruption requiring a fresh listening request, detector windows, settled measurements, profile identity/history preservation, explicit physical units, missing tuning/profile errors, uncertainty gating, saddle direction, tension scaling, atomic settings replacement on Windows, and preservation of invalid/future data and active state when persistence fails.

Eight headless renders covering all four screens at `440 × 860` and `360 × 740` were inspected, and layouts were corrected. These checks verify rendering with test data; they do not establish live microphone or Android accessibility behavior.

On the development Windows machine, YIN processing of six synthetic tones spanning approximately **30.9–1318.5 Hz** took **5.6–8.6 ms per estimate** after FIR preprocessing to a 24 kHz analysis rate, compared with approximately **30–48 ms** for the earlier detector path. Observed absolute pitch errors were **0.125–1.467 cents**. These timings exclude FIR processing time, acquisition/window latency, and UI updates. They are synthetic detector measurements on this machine, not battery, end-to-end latency, or phone-performance guarantees.

An actual **ARM64 Android debug APK of approximately 61 MiB** was generated at `.tools/android-build/debug/apk/noctave-tuner.apk`. APK signature verification passed for v2/v3. Manifest inspection confirmed package `com.noctave.tuner`, version `0.1.0`, minimum API 26, target API 35, a native activity, microphone permission, and no `INTERNET` permission. The native startup exports and 16 KiB ELF load-segment alignment were also checked. Development tools and generated artifacts are ignored by Git; this is a development-signed package, not a production store release.

On 4 October 2026, the updated debug APK was installed over USB on the primary user of an iQOO Z10R 5G (I2505), running Android 16 with ARM64 support. ADB reported a successful cold launch; the application process remained alive and its activity was in the foreground, with no startup failure found in the inspected application logs. After microphone permission was granted and listening started, AppOps confirmed a running RECORD_AUDIO operation and AAudio reported a successful stream open with 48 kHz input. These checks verify installation, startup, permission, and capture startup on that phone; real-instrument pitch accuracy and physical lifecycle, UX, latency, and battery testing remain unperformed. The updated build also fixes background interruption so returning to the foreground requires a fresh Start action instead of automatically reopening capture.

The Android entry point, portrait metadata, permission bridge, lifecycle handling, packaging script, and GitHub Actions APK job are implemented. Build/install commands and tool versions are in [android.md](android.md). A remote GitHub Actions run has not yet been verified. Production store signing and publication have not been completed.

## Work required before a public release

1. Validate the main success criterion on real Android hardware: pluck low E, obtain a stable E2 reading, and confirm useful cents feedback. Repeat across low-cost devices, rooms, distances, and instrument families, especially low bass and paired strings.
2. Add self-recorded or licensed instrument WAV fixtures. Synthetic confidence and error results do not establish performance on real attacks, decays, microphone processing, or background noise.
3. Measure median/p95 cents error, octave-error rate, latency, false notes, target jitter, sustained CPU, memory, battery use, startup, and UI refresh on actual devices. Optimize only from measured bottlenecks.
4. Complete Android permission-denial/retry, pause/resume, disconnection, orientation, and crash testing. Confirm that capture remains stopped in the background and that no outdated reading survives a new session.
5. Finish accessibility and product polish: screen-reader labels, large text, motion settings, non-color feedback, haptics, screen-awake behavior, and a compact onboarding flow. The current dark interface is the initial functional UI.
6. Refine profile/history presentation and course-oriented tuning, add data migration/export/recovery, and extend validated setup utilities where needed. Profile editing/restoration and history association are already functional.
7. If Pro is released, implement real store purchase verification, entitlement caching, restore purchases, and purchase edge-case testing. Keep every essential tuning feature free. Do not substitute a local boolean for purchase verification.
8. Select a repository license, finalize the release privacy policy, manage signing keys outside Git, and prepare store assets and beta distribution.

Cloud sync, mandatory accounts, courses/song libraries, online audio processing, DAW integration, and multitrack recording remain outside the planned v1 scope. Metronome/practice modules and polyphonic detection have not been added.
