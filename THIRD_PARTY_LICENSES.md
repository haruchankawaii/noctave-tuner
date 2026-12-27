# Third-Party Licenses & Attribution

Noctave Tuner bundles open-source libraries and typography assets. Complete license terms for bundled fonts are also stored under `apps/noctave-app/ui/assets/fonts/`.

## UI Framework

- **Slint (`slint` 1.18.0)** — Licensed under the **Slint Royalty-Free License v2.0** (also available under GPL-3.0-only or Slint Commercial License).
  - Copyright © SixtyFPS GmbH.
  - Attribution compliance: Noctave Tuner embeds the official `AboutSlint` ("Made with Slint") widget inside **Settings → About**.
  - Homepage: https://slint.dev/

## Bundled Fonts

- **Plus Jakarta Sans** — Licensed under the **SIL Open Font License 1.1 (OFL-1.1)**.
  - Copyright © Tokotype Foundry.
  - Full license text: `apps/noctave-app/ui/assets/fonts/OFL-PlusJakartaSans.txt`.
- **JetBrains Mono** — Licensed under the **SIL Open Font License 1.1 (OFL-1.1)**.
  - Copyright © JetBrains s.r.o.
  - Full license text: `apps/noctave-app/ui/assets/fonts/OFL-JetBrainsMono.txt`.

## Bundled Reference Audio Samples

- **Meta Open Sound — Meta Steel Guitar (open-string acoustic guitar plucks)** — Licensed under **CC0 1.0 Universal (Public Domain Dedication)**, royalty-free for all commercial and non-commercial use.
  - Released by Meta Creative Audio (`facebookincubator/Meta-open-sound`, `systems/instruments/meta-steel-guitar`).
  - High-pass/low-pass cleaned, pitch-calibrated to A4 = 440 Hz, and stored as lossless 16-bit mono PCM in `crates/noctave-audio/assets/guitar_*.pcm`.

## Core Rust Dependencies

Direct and transitive Rust crates from crates.io are audited via `cargo-deny` (`deny.toml`) and consist of permissive open-source licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `MPL-2.0`, `Unicode-3.0`, `BSL-1.0`), including:

- `cpal` (Apache-2.0) — Cross-platform desktop audio I/O
- `ndk` / `android-activity` / `jni` (MIT OR Apache-2.0) — Android NDK AAudio, NativeActivity, and JNI bridges
- `rtrb` (MIT OR Apache-2.0) — Lock-free single-producer/single-consumer audio ring buffer
- `serde` / `serde_json` (MIT OR Apache-2.0) — Local settings serialization
- `thiserror` / `anyhow` (MIT OR Apache-2.0) — Structured error handling
- `tracing` / `tracing-subscriber` (MIT) — Local diagnostic logging
- `hound` (Apache-2.0) — Offline WAV file reading in `noctave-cli`
- `png` (MIT OR Apache-2.0) — Headless UI preview rendering in `examples/preview.rs`
