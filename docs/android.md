# Building the Android prototype

The Android app is a Rust `cdylib` with Slint's NativeActivity backend. Its
package identifier is `com.noctave.tuner`; the first package targets ARM64 phones
running Android 8.0/API 26 or newer. The microphone permission is declared in
the package and requested at runtime. Audio processing stays on the device.

The repository includes an Android debug APK job in GitHub Actions. Each run
compiles the Android library, packages it, verifies its signature, and uploads
`noctave-tuner-android-debug-arm64` as an artifact. A successful build verifies
compilation and packaging; microphone accuracy, permission behavior and battery
use still require a real phone.

The initial Android package was built locally on 2026-10-03 with these tools.
Its APK v2/v3 signatures, ARM64 architecture, NativeActivity startup exports,
microphone-only permission list and 16 KiB native-library load alignment were
verified. The development APK is about 63 MiB after stripping packaged debug
symbols; it is not a measurement of an optimized release package. On 2026-10-04,
an updated APK was installed over USB and opened successfully on an iQOO Z10R 5G
(I2505) running Android 16. Microphone permission and capture startup were also
verified on that phone. Real-instrument accuracy and physical lifecycle, latency,
and battery testing have not been completed.

## Tes langsung di HP

APK siap tes tersedia di `artifacts/noctave-tuner-0.1.0-arm64-debug.apk`
(sekitar 63 MiB). File ini hasil build lokal dan tidak disimpan di Git.
HP harus menjalankan **Android 8.0 atau lebih baru**, mendukung aplikasi
**ARM64**, dan memiliki mikrofon. Build ini memakai sertifikat debug untuk
pengujian; izin dan mulai capture mikrofon sudah diperiksa pada iQOO Z10R 5G,
tetapi akurasi nada instrumen nyata belum divalidasi.

1. Salin APK ke HP melalui USB atau sarana transfer file pilihanmu.
2. Buka APK lewat pengelola file. Jika Android memintanya, izinkan aplikasi
   pengelola file tersebut memasang aplikasi dari sumber ini, lalu instal
   **Noctave Tuner**. Izin pemasangan itu dapat dimatikan kembali sesudahnya.
3. Buka tombol menu di samping logo **noctave**. Untuk gitar klasik nilon,
   cari **nylon** di sidebar dan pilih **Classical / nylon guitar · E Standard**.
   Di **Settings**, pastikan referensi **A4 = 440 Hz**.
4. Kembali ke **Tuner**, ketuk **Start tuning**, lalu izinkan akses mikrofon.
   Setelah memberi izin, ketuk **Start tuning** sekali lagi untuk mulai
   mendengarkan. Jika izin ditolak, aktifkan izin mikrofon lewat pengaturan
   aplikasi di Android, lalu coba lagi.
5. Di ruangan tenang, petik satu senar E rendah dan redam senar lain. Saat
   senar mendekati nada yang benar, harapkan **E2**, sekitar **82,41 Hz**.
   Cents negatif berarti terlalu rendah; positif berarti terlalu tinggi.
   Putar peg perlahan dan tunggu pembacaan stabil sebelum menyesuaikan lagi.
6. Untuk mengunci senar 3, ketuk tombol bulat bernomor **3** dengan nada **G3**
   di samping gambar kepala gitar. Garis senar dan peg yang dipilih ikut menyala.
   Target tetap G3 saat suara melemah atau dianggap in tune. Ketuk **AUTO**
   untuk melepas kunci; mengganti preset juga melepas kunci.
7. Geser halaman ke kiri/kanan untuk berpindah menu dengan animasi, atau ketuk
   ikon navigasi. Sidebar juga bergerak saat dibuka dan ditutup. Scroll vertikal
   tetap digunakan untuk konten panjang; indikatornya disembunyikan pada Tuner,
   Tools, dan Settings. Swipe halaman dinonaktifkan saat mengetik atau saat
   sidebar terbuka. Periksa bahwa logo dan navigasi aplikasi tidak bertabrakan
   dengan status bar dan tombol navigasi Android.
8. Ketuk **Pause listening**. Jika HP menampilkan indikator mikrofon,
   periksa bahwa indikator itu berhenti. Ulangi dengan membuka aplikasi lain;
   saat kembali ke tuner, ketuk **Start tuning** untuk melanjutkan.

Catat model HP, versi Android, preset, dan gejala jika ada crash, nada
melompat oktaf, atau pembacaan sulit stabil. Aplikasi bekerja secara offline
dan tidak menyimpan rekaman mikrofon. Billing Pro, penandatanganan rilis,
dan publikasi Play Store belum tersedia; lihat [status implementasi](implementation-status.md).

## Development tools

Install Rust through [rustup](https://rustup.rs/) and a JDK 17 or newer.
Install the [Android SDK command-line tools](https://developer.android.com/studio#command-line-tools-only)
or Android Studio. Read and accept the SDK's licenses when installing packages.
The reproducible CI configuration uses:

- SDK platform `platforms;android-35`.
- SDK build tools `build-tools;35.0.0`.
- `platform-tools`, including `adb`.
- NDK `30.0.16248370` (r30).
- Rust target `aarch64-linux-android`.
- `cargo-apk` version `0.10.0`.

The build tool follows the [Slint Android deployment instructions](https://docs.slint.dev/latest/docs/rust/slint/android/)
and [cargo-apk's native Rust packaging configuration](https://github.com/rust-mobile/cargo-apk).
The APK's manifest settings live in `apps/noctave-app/Cargo.toml`.

## Windows / PowerShell

From the repository root, install the Rust target and project-local packager:

```powershell
rustup target add aarch64-linux-android
cargo install cargo-apk --version 0.10.0 --locked --root .tools/rust-tools
```

Set `JAVA_HOME` to your JDK directory, `ANDROID_HOME` to your SDK directory, and
`ANDROID_NDK_ROOT` to the installed NDK. For example:

```powershell
$env:JAVA_HOME = 'C:\Program Files\Java\jdk-17'
$env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA 'Android\Sdk'
$env:ANDROID_NDK_ROOT = Join-Path $env:ANDROID_HOME 'ndk\30.0.16248370'
& "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" 'platform-tools' 'platforms;android-35' 'build-tools;35.0.0' 'ndk;30.0.16248370'
& "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" --licenses
```

Then verify prerequisites and build:

```powershell
./scripts/build-android.ps1 -ValidateOnly
./scripts/build-android.ps1
```

You can also pass `-AndroidSdkPath` and `-AndroidNdkPath` explicitly. The script
recognizes a project-local SDK at `.tools/Android/Sdk` and unpacked NDK at
`.tools/Android/android-ndk-r30`. It restores the calling process's environment
when finished. The SDK user cache and development keystore remain in `.tools/`.

The generated debug APK is `target/debug/apk/noctave-tuner.apk`. Connect a
phone with USB debugging enabled, authorize the computer on the phone, then:

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" devices
& "$env:ANDROID_HOME\platform-tools\adb.exe" install -r 'target/debug/apk/noctave-tuner.apk'
& "$env:ANDROID_HOME\platform-tools\adb.exe" shell am start -n 'com.noctave.tuner/android.app.NativeActivity'
```

## Linux / macOS

With the same SDK packages and JDK installed:

```sh
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_ROOT="$ANDROID_HOME/ndk/30.0.16248370"
export ANDROID_USER_HOME="$PWD/.tools/Android/user"
rustup target add aarch64-linux-android
cargo install cargo-apk --version 0.10.0 --locked
cargo fetch --locked --target aarch64-linux-android
CARGO_NET_OFFLINE=true cargo apk build --package noctave-app --lib --target aarch64-linux-android
"$ANDROID_HOME/platform-tools/adb" install -r target/debug/apk/noctave-tuner.apk
```

On macOS, the usual SDK location is `$HOME/Library/Android/sdk`.
`cargo-apk 0.10` does not accept `--locked`; the explicit locked fetch followed
by an offline build keeps packaging on the committed dependency resolution.

## Verify on a real phone

1. Open the app, allow microphone access, and tune low E on a six-string guitar.
2. Check the note, frequency and cents while adjusting the tuning peg slowly.
3. Switch between E Standard, Drop D and Chromatic. Save a custom tuning and
   reopen the app to confirm local persistence.
4. Deny microphone access, retry it, and confirm that the app explains the
   permission state without crashing.
5. Pause listening and background the app. Confirm Android's microphone
   indicator stops. Return and explicitly resume listening.
6. Repeat in a quiet and a noisy room, at different microphone distances.

Synthetic signal tests validate the pitch engine separately. They cannot prove
phone microphone response, octave-error rates across real instruments, latency,
or battery use. Do not mark the real-device criterion in `planning.md` complete
until those checks have been performed.

## Release packages

Debug APKs use a development certificate and are for testing. Store publishing
requires a separately managed release keystore and a review of current Play
Store requirements. No release key is included in this repository.

The PowerShell script supports `-Configuration Release` only when
`CARGO_APK_RELEASE_KEYSTORE` and `CARGO_APK_RELEASE_KEYSTORE_PASSWORD` are already
provided in the process environment. Never commit those values or a keystore.
An APK is not an Android App Bundle; this prototype packaging workflow does not
claim Play Store readiness.

## Common setup problems

- **Missing SDK or NDK:** use the environment variables above or explicit script
  parameters. Both paths must identify actual installed tools.
- **Missing `javac` or `keytool`:** point `JAVA_HOME` to a JDK, then retry.
- **Missing Rust target:** run `rustup target add aarch64-linux-android`.
- **Manifest/resources error:** ensure SDK platform 35 and build tools 35.0.0
  are installed. The app icon resources are under `apps/noctave-app/android/res`.
- **Permission denied:** enable the microphone in the application's Android
  settings, then retry listening.
- **Different debug certificate:** Android rejects an update signed by another
  key. Preserve your development keystore; uninstalling the old app removes its
  local settings and saved custom tunings.

Android logs can be inspected with `adb logcat`. The build artifact contains no
raw microphone recordings.
