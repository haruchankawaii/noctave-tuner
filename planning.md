# Noctave Tuner — Planning

## 1. Product Overview

**Noctave Tuner** adalah aplikasi tuner instrumen modern, ringan, offline-first, dan Rust-first dengan fokus utama pada:

- UI yang bersih, modern, dan mudah digunakan.
- Tuning dasar yang lengkap tanpa paywall.
- Dukungan banyak instrumen, bukan hanya gitar.
- Alternate tuning dan custom tuning gratis.
- DSP real-time yang cepat dan stabil.
- Fitur Pro hanya untuk kebutuhan setup, presisi, dan workflow musisi yang lebih advanced.
- Tidak memerlukan akun untuk fungsi inti.
- Data pengguna disimpan lokal secara default.

### Positioning

> **Noctave Tuner — a modern universal instrument tuner.**

Prinsip utama:

> **All tuning is free. Advanced setup is Pro.**

Noctave Tuner tidak menjual akses ke Drop D, Drop C, 7-string, 12-string, atau custom tuning. Semua kebutuhan inti untuk menyetem instrumen tersedia gratis.

---

## 2. Product Goals

### Primary Goals

1. Membuat tuner yang terasa modern dan jauh lebih ramah digunakan dibanding banyak tuner konvensional.
2. Menyediakan tuning gratis untuk sebanyak mungkin jenis instrumen.
3. Memberikan pitch detection yang cepat, stabil, dan presisi pada perangkat mobile.
4. Membuat aplikasi Android pertama yang mayoritas codebase-nya menggunakan Rust.
5. Menjadikan Noctave Tuner sebagai produk publik pertama dalam ekosistem Noctave.
6. Menjaga ukuran aplikasi, penggunaan RAM, CPU, dan baterai tetap rendah.
7. Tetap dapat digunakan tanpa koneksi internet setelah instalasi.

### Non-Goals untuk v1

- Guitar learning course.
- Song/chord library.
- Social features.
- Cloud sync.
- AI assistant.
- Account wajib.
- Online audio processing.
- Marketplace.
- DAW integration.
- Bluetooth instrument processing.
- Audio recording multitrack.

---

## 3. Target Platform

### v1

- Android-first.
- Portrait-first.
- Offline-first.
- Rust-first.

### Future

- iOS.
- Tablet layouts.
- Desktop companion jika dibutuhkan.
- Noctave ecosystem integration.

---

## 4. Proposed Technology Stack

### Core

- **Language:** Rust
- **UI:** Slint
- **Serialization:** Serde
- **Local storage:** SQLite atau lightweight local persistence
- **Logging:** tracing
- **Error handling:** thiserror / anyhow sesuai layer
- **Audio processing:** custom Rust DSP + library audio input yang sesuai platform
- **Pitch Detection:** YIN sebagai baseline
- **FFT / spectral analysis:** rustfft jika diperlukan
- **Android:** android-activity / NDK / JNI bridge hanya bila dibutuhkan

### Architecture Principle

Platform-specific code harus sekecil mungkin.

```text
Android APIs
     │
small bridge
     │
Rust application
├── UI
├── audio
├── DSP
├── pitch engine
├── tuner engine
├── instruments
├── presets
├── persistence
└── Pro features
```

Sebagian besar business logic tidak boleh bergantung langsung pada Android.

---

## 5. Core Product Principle

### Semua fitur tuning dasar GRATIS

Yang tidak boleh dikunci di balik Pro:

- Standard tuning.
- Alternate tuning.
- Drop tuning.
- Open tuning.
- Custom tuning.
- Extended-range guitar.
- 12-string guitar.
- Bass dengan jumlah senar umum.
- Ukulele.
- Violin-family tuning.
- Chromatic tuner.
- Reference pitch.
- Cents display.
- Frequency display.
- Offline mode.

### Pro digunakan untuk

- Instrument setup tools.
- Advanced precision modes.
- Diagnosis stabilitas tuning.
- Intonation workflow.
- String tension utilities.
- Advanced instrument profiles.
- Workflow musisi profesional.

---

## 6. Supported Instruments

### 6.1 Guitar

Guitar bukan satu profile tunggal.

#### Electric Guitar

Supported configurations:

- 6-string
- 7-string
- 8-string
- 9-string

Initial presets:

**6-string**

- E Standard
- Eb Standard
- D Standard
- C# Standard
- C Standard
- Drop D
- Drop C#
- Drop C
- Drop B
- Drop A
- DADGAD
- Open D
- Open E
- Open G
- Open C
- Custom

**7-string**

- B Standard
- Bb Standard
- A Standard
- Drop A
- Drop G#
- Drop G
- Drop F#
- Custom

**8-string**

- F# Standard
- E Standard
- Drop E
- Drop D#
- Drop D
- Custom

**9-string**

- Common standard variants
- Drop variants
- Custom

#### Acoustic Steel-String

Configurations:

- 6-string
- 12-string

6-string presets:

- E Standard
- Eb Standard
- D Standard
- Drop D
- Drop C
- DADGAD
- Open D
- Open G
- Open C
- Custom

Detection profile may use:

- slightly stronger smoothing
- harmonic filtering
- body resonance tolerance

#### Classical / Nylon Guitar

Configuration:

- 6-string

Default:

```text
E2 A2 D3 G3 B3 E4
```

Detection profile may use:

- softer attack handling
- longer stabilization
- longer decay tracking
- slightly different confidence thresholds

#### 12-String Acoustic Guitar

Standard course layout:

```text
Course 6: E2 + E3
Course 5: A2 + A3
Course 4: D3 + D4
Course 3: G3 + G4
Course 2: B3 + B3
Course 1: E4 + E4
```

UI harus memperlakukan setiap pair sebagai satu **course**, bukan sekadar 12 note acak.

Guided tuning example:

```text
Course 6

Bass string:
E2
82.41 Hz
✓

Octave string:
E3
164.81 Hz
-4 cents
```

Future:

- 12-string alternate tuning.
- user-defined course pairings.

### 6.2 Bass

Configurations:

- 4-string
- 5-string
- 6-string

Presets include:

- E Standard
- Eb Standard
- D Standard
- Drop D
- Drop C
- Drop B
- B Standard 5-string
- Custom

Bass profile membutuhkan perhatian khusus pada:

- low-frequency accuracy
- longer analysis window
- harmonic ambiguity
- noise rejection

### 6.3 Ukulele

Profiles:

- Soprano
- Concert
- Tenor
- Baritone

Tunings:

- standard re-entrant
- low-G
- baritone tuning
- custom

### 6.4 Bowed Strings

Initial:

- Violin
- Viola
- Cello
- Double Bass

Each instrument memiliki:

- target strings
- expected frequency range
- smoothing parameters
- reference pitch support

### 6.5 Other Initial Instruments

Potential v1/v1.x:

- Mandolin
- Banjo
- Chromatic / Universal Mode

Future:

- Harp
- Brass
- Woodwind
- Voice pitch reference
- Piano-assisted tuning mode

---

## 7. Universal Tuner Engine

Core engine tidak boleh dibuat khusus gitar.

Pipeline:

```text
Microphone
    ↓
PCM Audio Buffer
    ↓
Pre-processing
    ↓
Noise / DC filtering
    ↓
Pitch Detection
    ↓
Pitch Confidence
    ↓
Frequency Stabilization
    ↓
Note Mapping
    ↓
Instrument Target Matching
    ↓
Cents Offset
    ↓
UI
```

---

## 8. Pitch Detection

### 8.1 Baseline Algorithm

Gunakan **YIN** sebagai algoritma baseline.

Alasan:

- cocok untuk monophonic pitch detection
- relatif stabil
- tidak membutuhkan ML
- cocok untuk implementasi Rust
- bisa berjalan offline
- predictable CPU usage
- bagus untuk instrumen senar

Core result:

```rust
pub struct PitchEstimate {
    pub frequency_hz: f32,
    pub confidence: f32,
}
```

### 8.2 Frequency to Cents

Formula:

```text
cents = 1200 × log2(detected_frequency / target_frequency)
```

Negative = flat, positive = sharp.

### 8.3 Detection State

```rust
pub enum PitchState {
    NoSignal,
    TooNoisy,
    Unstable,
    Detected(PitchEstimate),
}
```

Friendly UI feedback:

```text
Play a string
Move closer
Too noisy
Hold the note
Almost there
Perfect
```

### 8.4 Future Algorithm Benchmark

Benchmark against:

- YIN
- McLeod Pitch Method
- autocorrelation-based detector
- FFT-assisted harmonic detection

Keep architecture replaceable:

```rust
pub trait PitchDetector {
    fn detect(&mut self, samples: &[f32], sample_rate: u32) -> PitchResult;
}
```

YIN is the baseline, not a permanent hard dependency.

---

## 9. Instrument Detection Profiles

Instrumen memiliki characteristics berbeda.

```rust
pub struct DetectionProfile {
    pub min_frequency_hz: f32,
    pub max_frequency_hz: f32,
    pub smoothing_factor: f32,
    pub confidence_threshold: f32,
    pub analysis_window_ms: u32,
    pub attack_delay_ms: u32,
    pub harmonic_tolerance: f32,
}
```

Examples:

- **Electric Guitar:** quick response, moderate smoothing, strong noise rejection.
- **Acoustic Guitar:** stronger stabilization, body resonance tolerance.
- **Nylon Guitar:** softer attack, longer decay consideration.
- **Bass:** longer analysis window, enhanced low-frequency detection, harmonic correction.
- **Violin:** responsive pitch tracking, support continuous pitch variation.

---

## 10. Tuning Model

```rust
pub struct Instrument {
    pub id: InstrumentId,
    pub name: String,
    pub variants: Vec<InstrumentVariant>,
}

pub struct InstrumentVariant {
    pub id: VariantId,
    pub name: String,
    pub string_count: Option<u8>,
    pub detection_profile: DetectionProfile,
    pub tunings: Vec<Tuning>,
}

pub struct Tuning {
    pub id: TuningId,
    pub name: String,
    pub targets: Vec<TuningTarget>,
}

pub struct TuningTarget {
    pub label: String,
    pub midi_note: i16,
    pub frequency_hz: f32,
}
```

For 12-string:

```rust
pub struct StringCourse {
    pub name: String,
    pub strings: Vec<TuningTarget>,
}
```

---

## 11. Reference Pitch

Default:

```text
A4 = 440 Hz
```

User can adjust:

- A4 = 432 Hz
- A4 = 440 Hz
- A4 = 442 Hz
- Custom

Reference frequency affects all note calculations.

This remains **Free**.

---

## 12. Auto String Detection

When a tuning preset is selected, the pitch engine determines the closest valid target. Avoid switching rapidly between strings using:

- hysteresis
- confidence threshold
- temporal smoothing

---

## 13. Guided Tuning Mode

Example:

```text
DROP G — 7 STRING

7  G1   ✓
6  D2   ✓
5  G2   +3¢
4  C3   —
3  F3   —
2  A3   —
1  D4   —
```

States:

- untouched
- currently detected
- flat
- sharp
- tuned

Optional auto-advance can be disabled.

---

## 14. Chromatic Mode

Universal mode without instrument-specific targets.

```text
F#4
369.6 Hz
-2 cents
```

Features:

- closest note
- octave
- cents
- Hz
- reference pitch

Free forever.

---

## 15. UI / UX Design Direction

### Principles

- Minimal.
- High readability.
- Very low cognitive load.
- No dashboard clutter.
- No unnecessary gamification.
- No full-screen ad before tuning.
- One-handed mobile operation where practical.
- Immediate tuner access.
- Dark-friendly UI.
- Modern typography.
- Smooth but restrained animation.

### Home

```text
NOCTAVE

What are you tuning?

Electric Guitar
Acoustic Guitar
Classical / Nylon
12-String Guitar
Bass
Ukulele
Violin
Viola
Cello
Other

Chromatic
```

Recent instruments appear near top.

### Tuner Screen

```text
┌──────────────────────────────┐
│ ←       Guitar · Drop C   ⋮ │
│                              │
│              C2              │
│                              │
│             +2¢              │
│                              │
│        ──────●──────         │
│          FLAT   SHARP        │
│                              │
│          65.48 Hz            │
│                              │
│       C G C F A D            │
│       ● ○ ○ ○ ○ ○            │
└──────────────────────────────┘
```

When tuned:

```text
C2

✓
IN TUNE

65.41 Hz
```

### Accessibility

Avoid relying only on color. State should also use:

- text
- icon
- position
- animation

---

## 16. Free Features

### Tuner

- Electric guitar.
- Acoustic guitar.
- Nylon/classical guitar.
- 12-string acoustic.
- Bass.
- Ukulele.
- Violin.
- Viola.
- Cello.
- Double bass if ready.
- Mandolin if ready.
- Banjo if ready.
- Chromatic tuner.

### Tunings

- Standard.
- Alternate.
- Drop.
- Open.
- Extended-range.
- Custom.
- Unlimited custom presets.

### Technical

- Hz display.
- cents display.
- reference pitch calibration.
- guided tuning.
- auto string detection.
- offline use.
- no mandatory account.
- local settings.
- basic saved presets.

---

## 17. Noctave Pro

Premium should unlock **advanced utility**, not basic tuning.

### 17.1 Intonation Assistant

Workflow:

```text
1. Tune open string
2. Play 12th-fret note
3. Compare pitch
4. Calculate deviation
5. Guide saddle direction
6. Repeat
```

Example:

```text
Open E2
✓

12th fret E3
+9 cents

Result:
Intonation is sharp.

Suggested action:
Move saddle slightly backward.
```

Instructions should include safety guidance and avoid pretending measurements are exact when confidence is low.

### 17.2 Strobe Tuner

High-precision display for setup, studio, and advanced users.

Requirements:

- high visual refresh rate
- stable phase-like movement
- very low jitter
- pitch confidence gating

### 17.3 Tuning Stability Test

Workflow:

```text
Initial tuning
     ↓
play instrument
     ↓
rescan
     ↓
compare drift
```

Potential hints:

- string stretching
- possible nut binding
- bridge instability
- tuning peg instability

Do not make definitive hardware diagnoses.

### 17.4 Instrument Profiles

Users can save multiple instruments with:

- instrument type
- name
- tuning
- reference pitch
- scale length
- string gauges
- notes
- setup history
- tuning stability history

### 17.5 String Tension Calculator

Inputs:

- scale length
- tuning
- string gauge
- string properties / unit weight when available

Outputs:

- estimated tension per string
- total tension
- balance visualization

### 17.6 String Gauge Assistant

Potential workflow:

```text
Instrument:
7-string guitar

Scale:
26.5"

Tuning:
Drop G

Desired feel:
Light / Balanced / Tight

→ Suggested gauge range
```

### 17.7 Setup Assistant

Possible modules:

- Intonation.
- String gauge.
- String tension.
- Neck relief guide.
- Action measurement guide.
- Pickup height reference.
- Setup notes.

Some features may require manual measurement rather than microphone detection.

---

## 18. Monetization

### Recommended Model

**Free**

- complete tuning functionality
- optional non-intrusive ads if needed

**Pro**

- recommended initial model: one-time lifetime purchase
- exact price determined closer to release

Subscription should not be the initial model unless Noctave later contains ongoing-content features.

### Ads

If ads are included, do not show:

- full-screen ad before tuner
- ad while tuner is actively listening
- repeated interstitials
- audio ads during tuning

Possible placements:

- home screen native/banner
- settings
- after finishing a session, sparingly

Pro removes ads.

---

## 19. Privacy

Core principle:

```text
Microphone audio is processed locally.
```

Default:

- no account
- no cloud dependency
- no raw audio retention
- local settings
- local tuning profiles

---

## 20. Performance Goals

Target values should be validated experimentally.

### Pitch Response

Initial engineering targets:

- UI response under ~100–200 ms after stable signal where feasible.
- Avoid >500 ms perceived response for normal guitar notes.
- Bass may require longer stabilization.

### CPU / Battery

- avoid sustained maximum CPU usage
- stop audio capture when tuner is left
- no background microphone usage
- avoid unnecessary redraws
- reuse buffers in hot loops

### App Size

Avoid:

- ML runtimes
- giant media assets
- unnecessary web runtime
- bundled sample libraries

---

## 21. Audio Pipeline Design

```text
Audio Input Thread
      │
      ▼
Bounded sample buffer
      │
      ▼
DSP Worker
      │
      ├─ preprocess
      ├─ pitch detect
      ├─ confidence
      └─ smoothing
      │
      ▼
Tuner State
      │
      ▼
UI
```

Do not run heavy DSP on the UI thread.

---

## 22. DSP Preprocessing

Potential pipeline:

```text
Input PCM
  ↓
DC blocker
  ↓
optional high-pass / band-limit
  ↓
noise gate
  ↓
window
  ↓
pitch detection
```

Be careful not to filter out legitimate low bass fundamentals.

---

## 23. Pitch Stabilization

Use:

- rolling median
- exponential smoothing
- confidence gating
- target hysteresis
- transient rejection

Avoid over-smoothing that hides actual tuning changes.

---

## 24. Harmonic Error Handling

Common error:

```text
Actual fundamental:
82 Hz

Detector accidentally picks:
164 Hz
```

Need harmonic correction using:

- fundamental candidates
- harmonic energy
- expected instrument range
- target tuning context

Especially important for bass, acoustic guitar, and 12-string guitar.

---

## 25. Noise Handling

UI should distinguish:

```text
No signal
Weak signal
Noisy signal
Unstable pitch
Reliable pitch
```

Do not show false confident notes when microphone input is poor.

---

## 26. Settings

Initial settings:

- A4 reference frequency.
- cents sensitivity.
- note naming style.
- sharp/flat preference.
- auto-advance on/off.
- haptic feedback on/off.
- sound feedback on/off.
- theme.
- keep screen awake while tuning.
- microphone sensitivity if needed.

---

## 27. Accessibility

- Do not rely only on red/green.
- Large text option.
- High contrast.
- Haptic “in tune” confirmation.
- Screen reader labels.
- Clear touch targets.
- Reduced motion option if necessary.

---

## 28. Suggested Repository Structure

```text
noctave-tuner/
│
├── Cargo.toml
├── planning.md
├── README.md
├── LICENSE
│
├── apps/
│   └── android/
│       ├── Cargo.toml
│       ├── src/
│       ├── ui/
│       └── android/
│
├── crates/
│   ├── noctave-audio/
│   ├── noctave-dsp/
│   ├── noctave-pitch/
│   ├── noctave-tuner-core/
│   ├── noctave-instruments/
│   ├── noctave-presets/
│   ├── noctave-storage/
│   ├── noctave-pro/
│   └── noctave-platform/
│
├── assets/
│   ├── icons/
│   ├── instruments/
│   └── fonts/
│
├── tests/
│   ├── audio-fixtures/
│   ├── pitch/
│   └── integration/
│
└── benches/
    └── pitch_detection/
```

---

## 29. Crate Responsibilities

### noctave-audio

- microphone stream
- buffer management
- sample conversion
- platform-independent audio interface

### noctave-dsp

- filtering
- windowing
- RMS
- noise estimation
- smoothing utilities

### noctave-pitch

- YIN
- pitch confidence
- algorithm benchmarking
- harmonic correction
- frequency estimation

Must not know about guitar, UI, Pro, or Android.

### noctave-tuner-core

- frequency to note
- target matching
- cents calculation
- tuning session state
- auto string detection
- guided tuning

### noctave-instruments

- instrument definitions
- variants
- string/course configuration
- detection profiles

### noctave-presets

- built-in tunings
- custom tuning serialization
- preset migration

### noctave-storage

- settings
- favorites
- custom tuning
- instrument profiles

### noctave-pro

- intonation workflow
- strobe logic
- stability analysis
- tension calculation
- setup assistant

### noctave-platform

- permissions
- billing bridge
- Android-specific APIs
- future iOS bridge

---

## 30. Coding Principles

- No unnecessary `unsafe`.
- DSP core should be testable without a device.
- UI must not contain business logic.
- Platform bridge should remain thin.
- Avoid premature optimization.
- Benchmark before rewriting algorithms.
- Keep allocations out of hot audio loop where possible.
- Prefer reusable buffers.
- Avoid locking the audio callback.
- Fail gracefully if microphone permission is denied.

---

## 31. Testing Strategy

### Unit Tests

Test:

- frequency → note
- cents calculation
- reference pitch changes
- tuning preset validity
- 12-string course mapping
- custom tuning serialization
- smoothing
- harmonic correction

Examples:

```text
440 Hz → A4 → 0 cents
220 Hz → A3 → 0 cents
82.4069 Hz → E2
```

### Synthetic Audio Tests

Generate sine waves for common notes and test:

- detection accuracy
- cents error
- low-frequency behavior
- sample-rate differences

Then add:

- harmonics
- noise
- attack envelope
- decay envelope

### Recorded Instrument Fixtures

Eventually include self-recorded/licensed samples for:

- electric guitar
- acoustic guitar
- nylon guitar
- 12-string
- bass
- ukulele
- violin
- cello

Test different phones, distances, rooms, background noise, and picking strengths.

---

## 32. Benchmark Metrics

Measure:

- median cents error
- p95 cents error
- detection latency
- false note detection
- octave error rate
- note-switch jitter
- CPU usage
- memory usage

Per instrument.

---

## 33. Development Roadmap

### Milestone 0 — Repository Foundation

Goal: clean Rust workspace.

Tasks:

- workspace
- crate skeletons
- CI
- formatting
- clippy
- unit test setup
- project documentation

Success:

```text
cargo fmt --check
cargo clippy
cargo test
```

all pass.

### Milestone 1 — Pitch Prototype (`0.0.1`)

No UI required initially.

```text
microphone / WAV
      ↓
YIN
      ↓
frequency
      ↓
note
      ↓
cents
```

CLI output example:

```text
E2
82.32 Hz
-1.8 cents
confidence 0.94
```

Goals:

- prove YIN implementation
- benchmark guitar frequencies
- test bass low notes

### Milestone 2 — Core Tuner (`0.1.0`)

Features:

- microphone input
- pitch detector
- note conversion
- cents
- E-standard guitar
- basic Slint tuner UI

Definition of done:

> User can tune a normal 6-string guitar reliably.

### Milestone 3 — Guitar Family (`0.2.0`)

Add:

- electric 6/7/8/9 string
- acoustic
- nylon
- 12-string acoustic
- alternate tuning
- custom tuning
- guided tuning
- auto string detection

### Milestone 4 — Universal Instruments (`0.3.0`)

Add:

- bass
- ukulele
- violin
- viola
- cello
- chromatic mode
- instrument-specific detection profiles

### Milestone 5 — UX Polish (`0.4.0`)

Focus entirely on:

- animations
- onboarding
- microphone permission flow
- haptics
- recent instruments
- favorites
- custom tuning editor
- accessibility
- visual consistency

### Milestone 6 — Performance (`0.5.0`)

Optimize:

- CPU
- audio buffering
- UI redraw
- battery
- bass detection
- noise handling
- app startup
- memory allocations

Test on low-end Android hardware.

### Milestone 7 — Pro Foundation (`0.6.0`)

Add:

- purchase entitlement architecture
- Noctave Pro screen
- local entitlement cache
- restore purchase workflow

First Pro feature:

- Intonation Assistant

### Milestone 8 — Advanced Pro Tools (`0.7.0`)

Add:

- Strobe Tuner
- Tuning Stability Test
- Instrument Profiles

### Milestone 9 — Setup Tools (`0.8.0`)

Add:

- string tension calculator
- string gauge assistant
- setup notes
- setup history

Only release calculations once validated.

### Milestone 10 — Beta (`0.9.0`)

Tasks:

- device testing
- crash testing
- permission edge cases
- purchase testing
- accessibility pass
- privacy policy
- Play Store assets
- feedback collection

Freeze major features.

### Milestone 11 — v1.0

**Free target:**

- Electric guitar.
- Acoustic guitar.
- Nylon guitar.
- 12-string guitar.
- Bass.
- Ukulele.
- Violin.
- Viola.
- Cello.
- Chromatic tuner.
- Alternate tunings.
- Extended-range tunings.
- Unlimited custom tunings.
- Guided tuning.
- reference pitch.
- offline use.

**Pro target:**

- Intonation Assistant.
- Strobe Tuner.
- Tuning Stability.
- Instrument Profiles.
- selected setup utilities.

Exact Pro scope can be reduced if quality would otherwise suffer.

---

## 34. MVP Scope

Avoid building all of v1 immediately.

Real MVP:

```text
Android
+
Rust
+
Slint
+
Microphone
+
YIN
+
6-string electric/acoustic
+
E Standard
+
Drop D
+
Custom tuning
+
Chromatic
```

Once this is reliable, expand.

---

## 35. Release Philosophy

Priority order:

```text
Accuracy
>
Stability
>
Low latency
>
UX
>
More instruments
>
More features
```

A tuner with 100 instrument presets but unstable pitch detection is not useful.

---

## 36. Potential Brand Direction

Noctave should visually remain consistent with the wider Noctave identity.

Possible characteristics:

- dark base
- strong green accent
- large expressive typography
- minimal controls
- clean spacing
- slightly technical / modern feel
- no skeuomorphic analog tuner unless intentionally used in a mode

Avoid copying GuitarTuna's visual identity.

---

## 37. Suggested Navigation

Possible bottom navigation:

```text
Tuner
Instruments
Presets
Tools
Settings
```

For minimal v1:

```text
Tuner
Instruments
Settings
```

Pro tools can appear under `Tools`.

---

## 38. Onboarding

Keep to max ~3 screens.

Example:

```text
1.
Tune almost anything.

2.
Alternate and custom tunings
are free.

3.
Microphone audio stays
on your device.
```

Then:

```text
Choose your instrument
```

Do not force registration.

---

## 39. Failure States

### Microphone denied

```text
Noctave needs microphone access
to hear your instrument.

[ Allow Microphone ]
```

### No signal

```text
Play a string
```

### Signal weak

```text
Move closer to the instrument
```

### Too noisy

```text
Background noise is too high
```

### Unstable note

```text
Let the note ring
```

---

## 40. Future Backlog

### Audio / Tuner

- adaptive YIN parameters
- polyphonic experimentation
- chord detection
- harmonic tuning
- capo-aware tuning
- temperament selection
- orchestral reference modes

### Guitar Utilities

- capo calculator
- fretboard frequencies
- alternate tuning designer
- scale-length tools
- setup measurement history

### Practice

Potential separate product/module:

- metronome
- practice timer
- tempo trainer

Do not automatically bundle these into v1.

### Noctave Ecosystem

Future integration:

```text
Noctave Tuner
    ↓
export instrument profile
    ↓
Noctave Guitar / Noctave Lab
```

Example shared profile:

```text
7-string
Drop G
26.5"
10–64
```

---

## 41. Risks

### Pitch Detection on Cheap Phone Microphones

Mitigation:

- test multiple Android devices
- instrument profiles
- confidence scoring
- robust DSP
- avoid unrealistic accuracy claims

### Low Bass Notes

Mitigation:

- longer window
- harmonic reasoning
- instrument-aware search
- dedicated bass benchmarks

### 12-String Harmonic Complexity

Mitigation:

- guided course-by-course workflow
- ask user to mute paired string where necessary
- confidence filtering

### Platform Audio Differences

Mitigation:

- device testing
- avoid assumptions about raw signal behavior
- maintain calibration-independent tuning calculations where possible

### Scope Creep

Main rule:

> No new module before the tuner itself is excellent.

---

## 42. Definition of “Excellent Tuner”

Noctave Tuner is ready when:

- launches quickly
- microphone activates reliably
- note display is stable
- tuning reacts quickly
- octave errors are rare
- low strings are usable
- alternate tuning is effortless
- custom tuning is simple
- interface is readable instantly
- no internet is needed
- basic tuning never asks for payment

---

## 43. Product Rules

1. **Never paywall basic tuning.**
2. **Never require an account to tune an instrument.**
3. **Never upload microphone audio by default.**
4. **Never prioritize number of features over pitch reliability.**
5. **Never put intrusive ads in the active tuner experience.**
6. **Keep Pro focused on advanced musician/setup tools.**
7. **Support lower-end Android devices whenever practical.**
8. **Prefer deterministic DSP over ML where ML is unnecessary.**
9. **Keep Rust core platform-independent.**
10. **Noctave should feel like a modern music tool, not a generic utility app.**

---

## 44. Immediate Next Steps

Development should begin in this order:

```text
1. Create Rust workspace
2. Implement note/frequency utilities
3. Implement YIN pitch detector
4. Build synthetic audio test suite
5. Test recorded guitar WAV files
6. Add microphone capture
7. Build basic Slint tuner screen
8. Add E Standard guitar
9. Add Drop D + custom tuning
10. Package first Android prototype
```

Do **not** begin with billing, ads, Pro, dozens of instruments, or fancy animations until the core tuner is proven reliable.

---

## 45. First Engineering Success Criterion

The first meaningful milestone is:

> On a real Android phone, open Noctave Tuner, pluck low E on a guitar, and see a stable E2 reading with useful cents feedback.

Once that works consistently, the project has a viable technical foundation.

---

## Working Product Summary

```text
NOCTAVE TUNER

Modern universal tuner
built Rust-first.

FREE
• Guitar
• Bass
• Ukulele
• Bowed strings
• Chromatic
• Alternate tuning
• Custom tuning
• Extended-range
• 12-string
• Offline

PRO
• Intonation Assistant
• Strobe Precision
• Tuning Stability
• Instrument Profiles
• String Tension
• Setup Utilities
```

**Core promise:**

> Tune anything. Paywall nothing essential.
