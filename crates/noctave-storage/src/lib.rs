//! Local-only, versioned JSON persistence. Raw microphone audio is never stored.
//!
//! A save validates existing data before replacing it. Corrupt or newer-schema
//! files are preserved and reported to the caller. Writes use an exclusive
//! companion lock, a synced temporary file in the same directory, and an atomic
//! rename. Callers choose the explicit absolute path from the platform's private
//! application-data directory; this crate never falls back to the working dir.

use noctave_pro::InstrumentProfile;
use noctave_tuner_core::Tuning;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use thiserror::Error;

pub const SCHEMA_VERSION: u32 = 1;
const RECENT_INSTRUMENT_LIMIT: usize = 12;
const HISTORY_ENTRY_LIMIT: usize = 200;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub reference_hz: f64,
    pub prefer_flats: bool,
    pub auto_advance: bool,
    pub sensitivity_cents: f64,
    pub theme: Theme,
    pub haptic_feedback: bool,
    pub sound_feedback: bool,
    pub keep_screen_awake: bool,
    pub reduced_motion: bool,
    pub large_text: bool,
    pub strobe_enabled: bool,
    pub onboarding_completed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            reference_hz: 440.0,
            prefer_flats: false,
            auto_advance: true,
            sensitivity_cents: 3.0,
            theme: Theme::Dark,
            haptic_feedback: true,
            sound_feedback: false,
            keep_screen_awake: true,
            reduced_motion: false,
            large_text: false,
            strobe_enabled: false,
            onboarding_completed: false,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), StorageError> {
        validate_reference(self.reference_hz)?;
        if !self.sensitivity_cents.is_finite() || !(0.1..=50.0).contains(&self.sensitivity_cents) {
            return Err(StorageError::InvalidData(
                "cents sensitivity must be 0.1–50".into(),
            ));
        }
        Ok(())
    }
}

fn validate_reference(hz: f64) -> Result<(), StorageError> {
    if !hz.is_finite() || !(1.0..=20_000.0).contains(&hz) {
        return Err(StorageError::InvalidData(
            "A4 reference must be 1–20000 Hz".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuningHistoryEntry {
    pub timestamp_unix_ms: u64,
    pub instrument_id: String,
    pub tuning_id: String,
    pub reference_hz: f64,
    pub tuned_targets: u16,
    pub total_targets: u16,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppData {
    pub settings: Settings,
    pub custom_tunings: Vec<Tuning>,
    /// Built-in or custom tuning IDs; favorites never grant an entitlement.
    pub favorites: Vec<String>,
    /// Most recently used variant IDs first.
    pub recent_instruments: Vec<String>,
    pub profiles: Vec<InstrumentProfile>,
    pub history: Vec<TuningHistoryEntry>,
}

impl AppData {
    pub fn validate(&self) -> Result<(), StorageError> {
        self.settings.validate()?;
        unique_ids(
            self.custom_tunings.iter().map(|tuning| tuning.id.as_str()),
            "custom tuning",
        )?;
        for tuning in &self.custom_tunings {
            tuning
                .validate()
                .map_err(|error| StorageError::InvalidData(format!("custom tuning: {error}")))?;
        }
        unique_ids(self.favorites.iter().map(String::as_str), "favorite")?;
        unique_ids(
            self.recent_instruments.iter().map(String::as_str),
            "recent instrument",
        )?;
        unique_ids(
            self.profiles.iter().map(|profile| profile.id.as_str()),
            "profile",
        )?;
        for profile in &self.profiles {
            profile
                .validate()
                .map_err(|error| StorageError::InvalidData(error.to_string()))?;
        }
        for entry in &self.history {
            validate_reference(entry.reference_hz)?;
            if entry.instrument_id.trim().is_empty()
                || entry.tuning_id.trim().is_empty()
                || entry.total_targets == 0
                || entry.tuned_targets > entry.total_targets
            {
                return Err(StorageError::InvalidData(
                    "invalid tuning history entry".into(),
                ));
            }
        }
        Ok(())
    }

    /// Record use without duplicates and bound only the recent list, never the
    /// number of saved custom tunings or profiles.
    pub fn mark_recent(&mut self, variant_id: &str) -> Result<(), StorageError> {
        if variant_id.trim().is_empty() {
            return Err(StorageError::InvalidData(
                "recent instrument id must not be empty".into(),
            ));
        }
        self.recent_instruments.retain(|id| id != variant_id);
        self.recent_instruments.insert(0, variant_id.to_owned());
        self.recent_instruments.truncate(RECENT_INSTRUMENT_LIMIT);
        Ok(())
    }

    /// Returns whether this tuning is now a favorite.
    pub fn toggle_favorite(&mut self, tuning_id: &str) -> Result<bool, StorageError> {
        if tuning_id.trim().is_empty() {
            return Err(StorageError::InvalidData(
                "favorite id must not be empty".into(),
            ));
        }
        if self.favorites.iter().any(|id| id == tuning_id) {
            self.favorites.retain(|id| id != tuning_id);
            Ok(false)
        } else {
            self.favorites.push(tuning_id.to_owned());
            Ok(true)
        }
    }

    pub fn upsert_custom_tuning(&mut self, tuning: Tuning) -> Result<(), StorageError> {
        tuning
            .validate()
            .map_err(|error| StorageError::InvalidData(error.to_string()))?;
        if let Some(existing) = self
            .custom_tunings
            .iter_mut()
            .find(|item| item.id == tuning.id)
        {
            *existing = tuning;
        } else {
            self.custom_tunings.push(tuning);
        }
        Ok(())
    }

    /// Record a completed tuning summary while capping retention so local storage
    /// cannot grow unboundedly over months of daily use.
    pub fn record_history(&mut self, entry: TuningHistoryEntry) -> Result<(), StorageError> {
        validate_reference(entry.reference_hz)?;
        if entry.instrument_id.trim().is_empty()
            || entry.tuning_id.trim().is_empty()
            || entry.total_targets == 0
            || entry.tuned_targets > entry.total_targets
        {
            return Err(StorageError::InvalidData(
                "invalid tuning history entry".into(),
            ));
        }
        self.history.push(entry);
        if self.history.len() > HISTORY_ENTRY_LIMIT {
            let excess = self.history.len() - HISTORY_ENTRY_LIMIT;
            self.history.drain(..excess);
        }
        Ok(())
    }
}

fn unique_ids<'a>(ids: impl Iterator<Item = &'a str>, kind: &str) -> Result<(), StorageError> {
    let mut seen = HashSet::new();
    for id in ids {
        if id.trim().is_empty() || !seen.insert(id) {
            return Err(StorageError::InvalidData(format!(
                "{kind} ids must be nonempty and unique"
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("storage path must be an absolute file path: {0}")]
    InvalidPath(PathBuf),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("data file {path} is unreadable or corrupt; it has been preserved: {source}")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(
        "unsupported storage schema {found}; supported schema is {SCHEMA_VERSION}; the file has been preserved"
    )]
    UnsupportedSchema { found: u64 },
    #[error("invalid stored data: {0}; existing data has been preserved")]
    InvalidData(String),
    #[error("storage is locked at {0}; another writer may be active")]
    Busy(PathBuf),
    #[error("could not serialize local data: {0}")]
    Serialize(#[source] serde_json::Error),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema_version: u32,
    data: AppData,
}

#[derive(Clone, Debug)]
pub struct JsonStore {
    path: PathBuf,
}

impl JsonStore {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let path = path.into();
        if !path.is_absolute() || path.file_name().is_none() || path.parent().is_none() {
            return Err(StorageError::InvalidPath(path));
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<AppData, StorageError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(AppData::default()),
            Err(source) => return Err(self.io_error(self.path.clone(), source)),
        };
        let corrupt = |source| StorageError::Corrupt {
            path: self.path.clone(),
            source,
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(corrupt)?;
        let found = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| StorageError::InvalidData("missing integer schema_version".into()))?;
        if found != u64::from(SCHEMA_VERSION) {
            return Err(StorageError::UnsupportedSchema { found });
        }
        let envelope: Envelope = serde_json::from_value(value).map_err(corrupt)?;
        envelope.data.validate()?;
        Ok(envelope.data)
    }

    pub fn save(&self, data: &AppData) -> Result<(), StorageError> {
        data.validate()?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| StorageError::InvalidPath(self.path.clone()))?;
        fs::create_dir_all(parent).map_err(|source| self.io_error(parent.to_owned(), source))?;
        let lock_path = self.companion_path(".lock")?;
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| self.io_error(lock_path.clone(), source))?;
        // OS-managed advisory lock prevents concurrent writers while releasing
        // automatically if the process is terminated by Android OOM or power loss.
        lock_file.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => StorageError::Busy(lock_path.clone()),
            fs::TryLockError::Error(source) => self.io_error(lock_path.clone(), source),
        })?;
        let _lock = LockFile {
            path: lock_path,
            file: Some(lock_file),
        };
        // Never silently replace malformed, invalid, or newer-version data.
        self.load()?;
        let bytes = serde_json::to_vec_pretty(&Envelope {
            schema_version: SCHEMA_VERSION,
            data: data.clone(),
        })
        .map_err(StorageError::Serialize)?;
        let (temp_path, mut temp_file) = self.create_temp()?;
        let mut cleanup = TemporaryFile {
            path: temp_path.clone(),
            armed: true,
        };
        let write_result = (|| {
            temp_file
                .write_all(&bytes)
                .map_err(|source| self.io_error(temp_path.clone(), source))?;
            temp_file
                .write_all(b"\n")
                .map_err(|source| self.io_error(temp_path.clone(), source))?;
            temp_file
                .sync_all()
                .map_err(|source| self.io_error(temp_path.clone(), source))
        })();
        // Close before renaming for Windows. Same-directory rename replaces an
        // existing regular file atomically on the supported local filesystems.
        drop(temp_file);
        // On every write-error path the handle is closed before the cleanup
        // guard removes the temporary file, including on Windows.
        write_result?;
        fs::rename(&temp_path, &self.path)
            .map_err(|source| self.io_error(self.path.clone(), source))?;
        cleanup.armed = false;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|source| self.io_error(parent.to_owned(), source))?;
        Ok(())
    }

    /// Preserve an unreadable or incompatible data file under a timestamped
    /// backup name so the user can recover without clearing all Android app data.
    pub fn backup_and_reset(&self, timestamp_ms: u64) -> Result<Option<PathBuf>, StorageError> {
        if !self.path.exists() {
            return Ok(None);
        }
        let backup = self.companion_path(&format!(".corrupt.{timestamp_ms}.json"))?;
        fs::rename(&self.path, &backup).map_err(|source| self.io_error(backup.clone(), source))?;
        Ok(Some(backup))
    }

    fn companion_path(&self, suffix: &str) -> Result<PathBuf, StorageError> {
        let filename = self
            .path
            .file_name()
            .ok_or_else(|| StorageError::InvalidPath(self.path.clone()))?;
        let mut name = OsString::from(".");
        name.push(filename);
        name.push(suffix);
        Ok(self.path.with_file_name(name))
    }

    fn create_temp(&self) -> Result<(PathBuf, File), StorageError> {
        for _ in 0..64 {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = self.companion_path(&format!(".{}.{}.tmp", std::process::id(), counter))?;
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => return Err(self.io_error(path, source)),
            }
        }
        Err(self.io_error(
            self.path.clone(),
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not reserve a temporary data file",
            ),
        ))
    }

    fn io_error(&self, path: PathBuf, source: io::Error) -> StorageError {
        StorageError::Io { path, source }
    }
}

struct LockFile {
    path: PathBuf,
    file: Option<File>,
}

impl Drop for LockFile {
    fn drop(&mut self) {
        // Release the Windows handle before deleting its lock file. If removal
        // fails, a subsequent save reports Busy rather than bypassing the lock.
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

struct TemporaryFile {
    path: PathBuf,
    armed: bool,
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use noctave_tuner_core::{ReferencePitch, TuningTarget};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "noctave-storage-test-{}-{counter}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("reserve test directory");
            Self(path)
        }

        fn store(&self) -> JsonStore {
            JsonStore::new(self.0.join("state.json")).expect("absolute storage path")
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            // This is a uniquely created directory under the system temporary
            // root; tests never remove a user-supplied directory.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn first_run_and_atomic_replacement_round_trip() {
        let directory = TestDirectory::new();
        let store = directory.store();
        assert_eq!(
            store.load().expect("first run defaults"),
            AppData::default()
        );
        let mut data = AppData::default();
        data.settings.reference_hz = 432.0;
        data.mark_recent("guitar-electric-6").expect("valid recent");
        store.save(&data).expect("initial atomic write");
        assert_eq!(store.load().expect("saved data"), data);
        data.settings.reference_hz = 442.0;
        store
            .save(&data)
            .expect("replace existing file on Windows and Unix");
        assert_eq!(store.load().expect("replaced data"), data);
        assert_eq!(
            fs::read_dir(&directory.0)
                .expect("directory listing")
                .count(),
            1
        );
    }

    #[test]
    fn custom_tuning_profile_and_history_round_trip_without_audio() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let reference = ReferencePitch::new(432.0).expect("valid custom reference");
        let tuning = Tuning::new(
            "custom-low-d",
            "My low D",
            vec![
                TuningTarget::new("6", 38, reference).expect("valid target"),
                TuningTarget::new("1", 64, reference).expect("valid target"),
            ],
        )
        .expect("valid custom tuning");
        let mut data = AppData::default();
        data.upsert_custom_tuning(tuning.clone())
            .expect("save tuning");
        let mut renamed = tuning;
        renamed.name = "Renamed low D".into();
        data.upsert_custom_tuning(renamed)
            .expect("replace matching id");
        assert_eq!(data.custom_tunings.len(), 1);
        data.profiles.push(InstrumentProfile {
            id: "guitar-1".into(),
            name: "My guitar".into(),
            instrument_id: "electric-guitar".into(),
            variant_id: "electric-6".into(),
            tuning_id: "custom-low-d".into(),
            reference_hz: 432.0,
            scale_length_m: Some(0.6477),
            string_gauges_inches: vec![0.046, 0.01],
            notes: "Use fresh strings for setup.".into(),
            setup_history: vec![noctave_pro::SetupEntry {
                timestamp_unix_ms: 1_000,
                description: "Changed strings".into(),
            }],
            stability_history: Vec::new(),
        });
        data.history.push(TuningHistoryEntry {
            timestamp_unix_ms: 2_000,
            instrument_id: "electric-6".into(),
            tuning_id: "custom-low-d".into(),
            reference_hz: 432.0,
            tuned_targets: 2,
            total_targets: 2,
            notes: String::new(),
        });
        store.save(&data).expect("persist all local data");
        assert_eq!(store.load().expect("restore all local data"), data);
        let serialized = fs::read_to_string(store.path()).expect("local JSON");
        assert!(!serialized.contains("samples"));
        assert!(!serialized.contains("audio"));
    }

    #[test]
    fn corrupt_and_newer_files_are_preserved() {
        let directory = TestDirectory::new();
        let store = directory.store();
        for original in [
            b"{corrupt".as_slice(),
            b"{\"schema_version\":99,\"data\":{}}".as_slice(),
        ] {
            fs::write(store.path(), original).expect("fixture file");
            assert!(store.load().is_err());
            assert!(store.save(&AppData::default()).is_err());
            assert_eq!(fs::read(store.path()).expect("preserved file"), original);
        }
    }

    #[test]
    fn invalid_saved_settings_are_preserved_and_unknown_fields_rejected() {
        let directory = TestDirectory::new();
        let store = directory.store();
        for original in [
            b"{\"schema_version\":1,\"data\":{\"settings\":{\"reference_hz\":0}}}".as_slice(),
            b"{\"schema_version\":1,\"data\":{\"future_metadata\":\"preserve\"}}".as_slice(),
        ] {
            fs::write(store.path(), original).expect("fixture file");
            assert!(store.save(&AppData::default()).is_err());
            assert_eq!(fs::read(store.path()).expect("preserved file"), original);
        }
    }

    #[test]
    fn relative_paths_and_invalid_new_data_do_not_write() {
        assert!(matches!(
            JsonStore::new("state.json"),
            Err(StorageError::InvalidPath(_))
        ));
        let directory = TestDirectory::new();
        let store = directory.store();
        let mut data = AppData::default();
        data.settings.reference_hz = f64::NAN;
        assert!(store.save(&data).is_err());
        assert!(!store.path().exists());
    }

    #[test]
    fn concurrent_writer_lock_is_honored_and_stale_lock_recovers() {
        let directory = TestDirectory::new();
        let store = directory.store();
        let lock_path = store.companion_path(".lock").expect("lock path");
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .expect("create lock");
        held.try_lock().expect("hold active lock");
        assert!(matches!(
            store.save(&AppData::default()),
            Err(StorageError::Busy(_))
        ));
        assert!(!store.path().exists());
        // Dropping the handle simulates a process exit / Android OOM kill leaving
        // the file behind without an OS lock; subsequent saves must recover cleanly.
        drop(held);
        assert!(lock_path.exists());
        store
            .save(&AppData::default())
            .expect("stale lock recovers");
        assert!(store.path().exists());
    }

    #[test]
    fn corrupt_file_can_be_backed_up_and_reset_and_history_is_bounded() {
        let directory = TestDirectory::new();
        let store = directory.store();
        fs::write(store.path(), b"{corrupt").expect("corrupt fixture");
        let backup = store
            .backup_and_reset(12_345)
            .expect("backup succeeds")
            .expect("backup path returned");
        assert_eq!(fs::read(&backup).expect("backup preserved"), b"{corrupt");
        let mut data = AppData::default();
        for index in 0..(HISTORY_ENTRY_LIMIT + 25) {
            data.record_history(TuningHistoryEntry {
                timestamp_unix_ms: index as u64,
                instrument_id: "electric-guitar-6".into(),
                tuning_id: "electric-guitar-6-e-standard".into(),
                reference_hz: 440.0,
                tuned_targets: 6,
                total_targets: 6,
                notes: String::new(),
            })
            .expect("valid history entry");
        }
        assert_eq!(data.history.len(), HISTORY_ENTRY_LIMIT);
        assert_eq!(data.history[0].timestamp_unix_ms, 25);
        store.save(&data).expect("fresh save after recovery");
    }

    #[test]
    fn recents_and_favorites_are_unique_and_ordered() {
        let mut data = AppData::default();
        for index in 0..20 {
            data.mark_recent(&format!("instrument-{index}"))
                .expect("recent id");
        }
        data.mark_recent("instrument-10").expect("recent id");
        assert_eq!(data.recent_instruments.len(), RECENT_INSTRUMENT_LIMIT);
        assert_eq!(data.recent_instruments[0], "instrument-10");
        assert!(data.toggle_favorite("drop-d").expect("valid favorite"));
        assert!(!data.toggle_favorite("drop-d").expect("remove favorite"));
        assert!(data.favorites.is_empty());
        assert!(data.mark_recent(" ").is_err());
    }
}
