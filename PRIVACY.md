# Privacy Policy — Noctave Tuner

**Effective date:** Pre-release (`0.1.0` candidate). Review and publish at a stable public HTTPS URL before submitting to Google Play Console.

## Summary

Noctave Tuner is a 100% offline instrument tuner. Microphone audio is analyzed in real time in memory on your device and is **never recorded, saved to storage, or sent to any server**. The application requires **no account**, declares **no `INTERNET` permission**, and includes **no advertising, analytics, telemetry, or cloud-sync SDKs**.

## Microphone access (`RECORD_AUDIO`)

- Noctave uses the device microphone strictly to estimate the fundamental pitch of one played note at a time.
- Audio samples pass through a bounded in-memory ring buffer into the local Rust DSP and YIN pitch engine and are immediately overwritten. Raw audio is never persisted to disk or transmitted over any network.
- On Android, Noctave requests `RECORD_AUDIO` at runtime via the system permission dialog. Permission denial does not activate any fallback or network path. If denied permanently, Noctave offers a shortcut to Android App Settings so you can decide whether to grant access.
- Listening stops automatically whenever you pause the microphone, switch away from the Tuner or Setup Workbench screens, close the app, or move the app into the background. Returning from the background requires an explicit resume action.
- Reference tone playback and optional in-tune chimes synthesize audio locally offline and briefly mute microphone pitch analysis during playback.

## Data stored locally on your device

All stored data remains strictly private on your device inside a single validated JSON file:

- **Preferences:** A4 reference frequency, in-tune cents tolerance, sharp/flat naming, guided progression, strobe strip toggle, keep-screen-awake preference, haptic/chime feedback, reduced motion, large pitch readout, and onboarding completion flag.
- **Custom tunings & lists:** User-created tuning names, target notes, optional instrument mapping, favorites, and recent selections.
- **Instrument profiles:** Optional instrument names, scale length, string gauges, setup notes, and intonation/stability summary entries.
- **Session summaries:** Bounded to the most recent **200** completed tuning session timestamps and counts (never raw audio).

### Storage locations and backup protection

- **Android:** Private application files directory (`settings.json`). `android:allowBackup="false"` and explicit `data_extraction_rules.xml` disable Android Auto Backup and cloud backup extraction so local settings and custom profile notes are not copied to cloud backup providers by default.
- **Windows:** `%LOCALAPPDATA%\NoctaveTuner\settings.json`.
- **Linux / other desktop:** `$XDG_DATA_HOME/NoctaveTuner/settings.json` (or `$HOME/.local/share/NoctaveTuner/settings.json`). `NOCTAVE_DATA_DIR` may override the desktop path using an absolute path only.

### User control and deletion

- **Clear tuning history:** Open **Settings → Privacy & Local Data → Clear history** to erase stored session summaries immediately.
- **Delete custom tunings or profiles:** Delete individual entries directly inside **Tunings** or **Setup**.
- **Delete all local data:** Use Android **App info → Storage & cache → Clear storage**, or remove `settings.json` on desktop while the app is closed.
- **Corrupt-file recovery:** Writes use OS advisory file locks, temporary-file sync, and atomic same-directory replacement. If a local file is ever corrupted or from an unsupported future schema, Noctave preserves the original file and offers a **Backup & reset** action instead of silently discarding your data.

## Permissions declared on Android

- `android.permission.RECORD_AUDIO` — Real-time local pitch detection only.
- `android.hardware.microphone` (`required="true"`) — Hardware capability declaration for Play Store filtering.
- No `INTERNET`, `VIBRATE`, `ACCESS_NETWORK_STATE`, location, contacts, or storage permissions are requested (in-tune tactile confirmation uses Android's built-in `View.performHapticFeedback`).

## Contact & hosted URL

Before publishing on Google Play, host this policy at a public HTTPS URL (for example via GitHub Pages or your developer website), add that exact URL to Google Play Console → **App content → Privacy policy**, and update `PRIVACY_POLICY_URL` in `apps/noctave-app/src/lib.rs` to point to that hosted page.
