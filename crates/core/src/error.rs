//! Domain error types shared across Ecclesia Tube crates.

use thiserror::Error;

/// Error returned when a strongly typed identifier or bounded setting fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    /// Input string was empty or contained only whitespace.
    #[error("{field} must not be empty")]
    Empty {
        /// Name of the field that failed validation.
        field: &'static str,
    },
    /// Input contained characters forbidden for this identifier or field.
    #[error("{field} contains invalid characters")]
    InvalidCharacters {
        /// Name of the field that failed validation.
        field: &'static str,
    },
    /// Numeric value fell outside its allowed inclusive bounds.
    #[error("{field} value {value} is outside allowed range {min}..={max}")]
    OutOfRange {
        /// Name of the field that failed validation.
        field: &'static str,
        /// Supplied value.
        value: i64,
        /// Inclusive minimum allowed value.
        min: i64,
        /// Inclusive maximum allowed value.
        max: i64,
    },
}

/// Error returned by a [`crate::MediaSource`] during metadata, feed, or stream extraction.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum MediaError {
    /// Requested item does not exist or is no longer available.
    #[error("media item not found: {0}")]
    NotFound(String),
    /// Media item requires access unavailable in local anonymous playback (private, members, DRM).
    #[error("media item is unavailable: {0}")]
    Unavailable(String),
    /// Remote network or transport failure.
    #[error("network error: {0}")]
    Network(String),
    /// Upstream response could not be parsed into canonical models.
    #[error("parse error: {0}")]
    Parse(String),
    /// Upstream rate limit or anti-automation challenge was encountered.
    #[error("upstream rate limit or verification challenge: {0}")]
    RateLimited(String),
    /// Source backend is not installed or configured.
    #[error("extraction backend unavailable: {0}")]
    BackendUnavailable(String),
}

/// Error returned by a [`crate::PlayerBackend`] during media loading or playback control.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PlayerError {
    /// Playback engine library or host process could not be initialized.
    #[error("playback engine unavailable: {0}")]
    EngineUnavailable(String),
    /// Media source URL or manifest could not be opened.
    #[error("failed to load media: {0}")]
    LoadFailed(String),
    /// Requested playback operation is not supported by the active engine.
    #[error("unsupported player operation: {0}")]
    UnsupportedOperation(String),
    /// Invalid seek position, speed, or loop boundary.
    #[error("invalid playback parameter: {0}")]
    InvalidParameter(String),
    /// Engine internal or FFI failure.
    #[error("player engine failure: {0}")]
    Internal(String),
}

/// Top-level domain error unifying validation, extraction, and playback errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CoreError {
    /// Identifier or setting validation error.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// Media extraction or remote lookup error.
    #[error(transparent)]
    Media(#[from] MediaError),
    /// Playback backend error.
    #[error(transparent)]
    Player(#[from] PlayerError),
}
