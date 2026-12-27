# Android Packaging & Google Play Release Guide

Noctave Tuner compiles its Rust core and Slint GPU (`renderer-skia`) UI into native shared libraries (`libnoctave_app.so`) packaged inside a thin Gradle/Kotlin Android App Bundle (`.aab`) in `apps/android/`.

- **Application ID:** `com.noctave.tuner`
- **Minimum SDK:** API 28 (Android 9.0 — required for AAudio `InputPreset::Unprocessed` and modern security baseline)
- **Target / Compile SDK:** API 36 (Android 16 — meets Google Play's API 36 target requirement and adaptive large-screen resizability)
- **ABIs:** `arm64-v8a` and `armeabi-v7a`
- **16 KB page alignment:** Enabled via NDK r30 (`30.0.16248370`) + `useLegacyPackaging = false` in `apps/android/app/build.gradle.kts`
- **Permissions:** `RECORD_AUDIO` only (no `INTERNET`, no `VIBRATE` — haptics use Android `View.performHapticFeedback`)
- **Backup protection:** `android:allowBackup="false"` with explicit `data_extraction_rules.xml` and `backup_rules.xml`

## Prerequisites

1. **Rust toolchain (`>= 1.92`)** with Android targets:
   ```powershell
   rustup target add aarch64-linux-android armv7-linux-androideabi
   cargo install cargo-ndk --locked
   ```
2. **JDK 17+** (`JAVA_HOME` configured) and **Gradle 8.10+** (or Android Studio).
3. **Android SDK & NDK r30**:
   ```powershell
   & "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" `
     'platform-tools' 'platforms;android-36' 'build-tools;36.0.0' 'ndk;30.0.16248370'
   & "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" --licenses
   ```

## Build an Android App Bundle (`.aab`) on Windows

Validate installed prerequisites first:

```powershell
./scripts/build-android-aab.ps1 -ValidateOnly
```

Build a debug `.aab`:

```powershell
./scripts/build-android-aab.ps1 -Configuration Debug
```

Build a signed Play Store release `.aab` (keep keystore outside the repository and pass credentials only through environment variables):

```powershell
$env:NOCTAVE_KEYSTORE_PATH = "C:\secure\noctave-upload.jks"
$env:NOCTAVE_KEYSTORE_PASSWORD = "..."
$env:NOCTAVE_KEY_ALIAS = "upload"
$env:NOCTAVE_KEY_PASSWORD = "..."
./scripts/build-android-aab.ps1 -Configuration Release
```

Outputs:
- Debug AAB: `apps/android/app/build/outputs/bundle/debug/app-debug.aab`
- Release AAB: `apps/android/app/build/outputs/bundle/release/app-release.aab` (with full native debug symbols bundled for Play Console crash symbolication via `debugSymbolLevel = "FULL"`)

## Verify 16 KB ELF Alignment & Local Device Install

Check `arm64-v8a` ELF `LOAD` segment alignment (`Align 0x4000`):

```sh
llvm-readelf -l apps/android/app/src/main/jniLibs/arm64-v8a/libnoctave_app.so | grep LOAD
```

To test the `.aab` directly on a USB-connected phone via `bundletool`:

```powershell
java -jar bundletool.jar build-apks --bundle=apps/android/app/build/outputs/bundle/debug/app-debug.aab --output=noctave.apks --connected-device
java -jar bundletool.jar install-apks --apks=noctave.apks
```

## Required Real-Device Verification Before Play Store Submission

Cross-compilation and headless visual previews do not substitute for hardware testing. Before moving from Closed Testing to Production in Play Console, verify on at least two physical Android devices (including an Android 15/16 device and a budget phone):

1. **First-run onboarding & `RECORD_AUDIO` flow:** Deny once, verify rationale banner + retry; deny permanently ("Don't ask again"), verify **App settings** opens Android App Info cleanly, grant permission, and confirm auto-resume listening.
2. **Real acoustic accuracy & AAudio Unprocessed:** Test electric guitar, classical nylon guitar, acoustic 12-string, 5-string bass (low B0 30.87 Hz), and ukulele in both quiet and moderately noisy rooms. Confirm low-E / low-B tracking without octave jumps and smooth tracking while turning pegs.
3. **Reference tone & in-tune feedback:** Tap **Play tone**, confirm clean audible tone and no false mic feedback; lock in-tune and verify tactile haptic tick, optional chime, and `FLAG_KEEP_SCREEN_ON` behavior.
4. **Lifecycle & battery:** Background the app via Home/Recents and lock screen; verify Android's green microphone indicator disappears immediately and CPU drops to near zero. Return and confirm an explicit resume is required.
5. **Tablet / landscape / back gesture:** Rotate device or test split-screen on Android 16; verify side-by-side layout and predictive back gesture behavior.
6. **Play Console compliance:** Host `PRIVACY.md` at a public HTTPS URL, update `PRIVACY_POLICY_URL` in `apps/noctave-app/src/lib.rs`, complete Data Safety ("No data collected / No data shared"), upload signed `.aab` to Closed Testing (14-day opt-in requirement for personal developer accounts).

## Legacy `cargo-apk` prototype script

`scripts/build-android.ps1` remains available for quick local single-ABI debug APK iteration during development, but Google Play requires `.aab` packages built via `apps/android` (`scripts/build-android-aab.ps1`).
