# Implementation Status

Status date: **26 December 2026 (Asia/Jakarta)**. Version: **0.1.0 Play Store Release Candidate**.

Noctave Tuner has completed its core DSP/audio optimization, *Luthier Studio* UI redesign, hardened Android platform services, Gradle `.aab` packaging scaffold, and supply-chain security audit. The remaining items before public Play Store launch are real-hardware validation on physical Android devices, building & signing the final `.aab` with Android SDK 36, hosting the HTTPS privacy policy, and completing Google Play Console closed testing.

## Completed & Verified in This Checkout

### 1. Audio, DSP & Pitch Engine
- **Allocation-free $O(N \log N)$ FFT-YIN (`crates/noctave-pitch`):** Replaced the naive $O(W \cdot L_{\max})$ time-domain difference loop with a zero-dependency in-place radix-2 FFT cross-correlation (`f64` prefix energy + exact numerical equivalence unit test).
  - **Measured desktop benchmark (`cargo run -p noctave-cli -- --benchmark`):** **267–402 µs/estimate** across 30.9–1318.5 Hz (down from **5,600–8,600 µs**, a ~20–30× speedup) with unchanged **0.125–1.467 cents** synthetic accuracy.
- **Adaptive signal-quality & onset gating (`crates/noctave-dsp`, `crates/noctave-tuner-core`, `apps/noctave-app/src/worker.rs`):**
  - Removed leftover debug `eprintln!` statements from the hot audio loop.
  - Tuned attack-frame periodicity floor (`0.95`) so noiseless repeated nylon plucks track continuously while turning pegs (`>= 75%` live frame coverage).
  - Added `TunerSession::begin_confirmed_note_change()` so already-vetted new-note plucks avoid redundant 3-frame `switch_candidate` lag.
  - Eliminated 250 Hz idle worker thread spin-polling by blocking on `receiver.recv()` when capture is paused.
- **Android AAudio Unprocessed capture & offline synthesis (`crates/noctave-audio`):**
  - Native Android AAudio stream (`ndk 0.9` with `audio` + `api-level-28`) requesting `AudioInputPreset::Unprocessed` + `AudioPerformanceMode::LowLatency`, falling back to `VoiceRecognition`, then `cpal`.
  - Offline plucked reference tone synthesizer and subtle in-tune confirmation chime, coordinated with `Command::MuteUntil` so playback never leaks into microphone detection.
- **Preset & domain fixes (`crates/noctave-presets`, `crates/noctave-tuner-core`):**
  - Fixed standard 12-string acoustic physical nut string ordering (octave string first on courses 6–3).
  - Added optional `instrument_id` persistence to custom tunings so custom presets retain headstock visuals and instrument detection ranges.

### 2. Swiss International UI/UX & Accessibility
- Complete Swiss precision redesign in `apps/noctave-app/ui/app.slint`:
  - Neutral matte obsidian (`#0B0B0C`) canvas, crisp `1px` architectural hairlines (`#242428`), sharp `2px` chamfered keys/buttons (zero bloated rounded bubbles or decorative glows), paper white (`#F4F4F2`) primary ink, Braun signal vermilion (`#FF3B30`) off-pitch needle, and signal green (`#00C875`) strictly reserved for in-tune locks.
  - Asymmetric Swiss tuner header (hero note flush-left, numeric cents & Hz flush-right) above a frameless 41-tick non-linear vernier ruler (±10¢ = 50% width) with vector center datum index, razor 2px needle, and optional 4px strobe tape.
  - Streamlined UX with ~70% less text: Tuner header scoped strictly to Tuner; `Tunings` hairline list with 1-row category strip; 4-sub-tab `Setup` (`Intonation | Stability | Tension | Profiles`); instant-save `Settings` with A4 `−/+` stepper and mechanical slide switches (no redundant Save button or duplicate text boxes); adaptive 2-column landscape/tablet layout (`width >= 680px`); single-step onboarding; offline Privacy Policy sheet; and official `AboutSlint` attribution widget.
- Visual QA verified across **13 rendered preview screens** (`target/ui-preview/01` through `13`) plus headless pointer interaction checks.

### 3. Android Platform, AAB Packaging & Security Governance
- **Hardened JNI (`crates/noctave-platform`):** Null-checked activity guards, bounded local frames, explicit JNI exception checking/clearing, `set_keep_screen_awake` (`FLAG_KEEP_SCREEN_ON`), `trigger_in_tune_haptic` (`View.performHapticFeedback`, zero extra permissions), `open_app_settings`, and HTTPS-only `open_url`.
- **Target-gated Slint dependencies (`apps/noctave-app/Cargo.toml`):** Android compiles with `backend-android-activity-06` + GPU `renderer-skia` (no desktop `winit` bloat). Cross-compilation verified via `cargo check --locked --target aarch64-linux-android -p noctave-app --lib` (0 errors, 0 warnings).
- **Android App Bundle shell (`apps/android/` + `scripts/build-android-aab.ps1`):** `compileSdk = 36`, `targetSdk = 36`, `minSdk = 28`, `allowBackup="false"`, `data_extraction_rules.xml`, `enableOnBackInvokedCallback="true"`, `useLegacyPackaging = false`, `debugSymbolLevel = "FULL"`, adaptive + monochrome launcher icon, external env-var signing.
- **Persistence hardening (`crates/noctave-storage`):** OS advisory file locking (`File::try_lock`), bounded session history (200 entries), async background history persistence, and corrupt-file `backup_and_reset`.
- **Supply-chain & CI (`deny.toml`, `.github/workflows/ci.yml`, `THIRD_PARTY_LICENSES.md`, `PRIVACY.md`):** Patched 6 RustSec advisories (`serde_json`, `url`, `pulldown-cmark`) and yanked crates; `cargo deny check` passes cleanly (`advisories ok, bans ok, licenses ok, sources ok`).

## Remaining Before Public Google Play Launch

1. **Install Android SDK 36 + `cargo-ndk` + Gradle** on the release build machine and build/verify both `arm64-v8a` and `armeabi-v7a` inside `apps/android/app/build/outputs/bundle/release/app-release.aab` (including `llvm-readelf` 16 KB alignment verification).
2. **Real-hardware acoustic & lifecycle QA:** Test on physical Android devices across electric, classical nylon, 12-string, 5-string bass, and ukulele; verify AAudio `Unprocessed` latency, battery drain, permanent permission denial -> App Settings handoff, background mic release, haptics, and landscape/tablet layout.
3. **Real instrument WAV regression corpus:** Add self-recorded or properly licensed acoustic/electric/bass WAV fixtures to complement synthetic tests.
4. **Host Privacy Policy & complete Play Console listing:** Publish `PRIVACY.md` at a stable HTTPS URL, update `PRIVACY_POLICY_URL` in `apps/noctave-app/src/lib.rs`, prepare Play Store feature graphic/screenshots, complete Data Safety & Content Rating, and complete the required Closed Testing track before Production rollout.
