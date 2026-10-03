//! Platform-independent musical notes, tuning targets, and guided session state.
//! Audio is never captured or retained by this crate.

mod note;
mod session;
mod tuning;

pub use note::{
    Note, NoteNaming, NoteReading, ReferencePitch, cents_between, frequency_to_note,
    note_to_frequency,
};
pub use session::{SessionConfig, SessionReading, StringState, TunerSession, TunerStatus};
pub use tuning::{StringCourse, Tuning, TuningTarget};

/// Validation failures shared by note, preset, and session APIs.
#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum TunerError {
    #[error("MIDI note {0} is outside 0..=127")]
    InvalidMidi(i16),
    #[error("reference pitch must be finite and between 1 and 20000 Hz")]
    InvalidReference,
    #[error("frequency must be finite and positive")]
    InvalidFrequency,
    #[error("invalid note notation: {0}")]
    InvalidNote(String),
    #[error("invalid tuning: {0}")]
    InvalidTuning(String),
    #[error("invalid session configuration: {0}")]
    InvalidSession(String),
    #[error("target index {0} is outside the selected tuning")]
    InvalidTargetIndex(usize),
}

pub type Result<T> = std::result::Result<T, TunerError>;
