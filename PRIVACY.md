# Privacy and local data

This document describes **Noctave Tuner 0.1.0, the development build**, as implemented in this repository. It should be reviewed against the final signed application before a store release.

## Microphone use

Noctave uses microphone input to estimate the pitch of one played note at a time. Audio samples travel through short in-memory buffers to the Rust detector on the same device. The application does not create microphone recordings, save raw samples, upload audio, or send it to an online pitch service.

Listening begins when the user starts tuning. The application stops capture when tuning is paused, the Tuner screen is left, the application closes, or the Android activity enters a background lifecycle state. Android requests `RECORD_AUDIO`; permission denial does not enable an alternate online capture path. Real-device lifecycle and permission validation remain part of release testing.

## Saved information

No account is required. The application has no advertising, analytics, cloud-sync, or purchase SDK in this development build. It does not require internet access for tuning after installation.

The generated Android debug APK was inspected: it declares microphone permission and no `INTERNET` permission. This packaging check does not replace real-phone microphone and lifecycle testing.

Local JSON may contain:

- Reference frequency, naming, tolerance, and other preferences.
- Custom tuning names and target notes, favorites, and recent selections.
- Instrument names, tuning/reference selections, and profile metadata supplied by the user.
- Tuning-session timestamps and completion counts, plus setup/stability results associated with the active instrument profile.

Live audio buffers are transient. Saved summaries contain metadata rather than recorded sound. The user chooses what to put in profile names or notes; those values remain in the local data file.

## Storage locations and control

- Windows: `%LOCALAPPDATA%\NoctaveTuner\settings.json`.
- Android: `settings.json` inside the application's private files directory.
- Other desktop platforms: `$XDG_DATA_HOME/NoctaveTuner/settings.json`, or `$HOME/.local/share/NoctaveTuner/settings.json` when `XDG_DATA_HOME` is absent.

`NOCTAVE_DATA_DIR` can override the desktop directory for development, using an absolute path. The application does not silently choose the repository or current directory when a valid data path is unavailable.

To reset desktop data, close the application and remove its `settings.json` file. Removing that file resets saved preferences, custom presets, profiles, favorites, and history. Android's app-storage controls can clear the same local data. Operating-system or user-managed backups may include these files; Noctave itself does not provide cloud backup or synchronization.

Writes use a versioned schema, validation, an exclusive writer lock, and temporary-file replacement. Corrupt or newer-schema data is preserved and reported instead of overwritten. A stale lock after a terminated write needs recovery only after ensuring no application process is active.

Building the application and installing development dependencies may download tools or packages. Those development activities are separate from microphone processing in the running application. Any future billing, advertising, crash reporting, or synchronization integration must be documented here before release.
