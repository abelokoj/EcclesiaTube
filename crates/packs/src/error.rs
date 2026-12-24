//! Error types for runtime pack verification, extraction, and installation.

use thiserror::Error;

/// Error returned during signed pack verification, archive extraction, or installation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PackError {
    /// Embedded or supplied Ed25519 verifying key was invalid.
    #[error("invalid Ed25519 public key")]
    InvalidPublicKey,
    /// Manifest or archive signature failed Ed25519 cryptographic verification.
    #[error("pack signature verification failed")]
    InvalidSignature,
    /// Archive SHA-256 digest did not match the signed manifest.
    #[error("pack digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch {
        /// Digest declared in the signed manifest.
        expected: String,
        /// Digest computed from downloaded or local archive bytes.
        actual: String,
    },
    /// Archive byte length did not match the signed manifest.
    #[error("pack size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch {
        /// Byte count declared in the signed manifest.
        expected: u64,
        /// Actual byte count observed.
        actual: u64,
    },
    /// Manifest target triple does not match the current platform.
    #[error("pack target mismatch: expected {expected}, got {actual}")]
    TargetMismatch {
        /// Expected platform triple.
        expected: String,
        /// Target triple declared by the manifest.
        actual: String,
    },
    /// Archive contained a path traversal, symlink, absolute path, or reserved filename.
    #[error("unsafe archive entry rejected: {0}")]
    UnsafeArchiveEntry(String),
    /// Archive exceeded configured entry count or decompressed size limits.
    #[error("archive extraction limit exceeded: {0}")]
    ArchiveLimitExceeded(String),
    /// Download URL did not use HTTPS.
    #[error("insecure pack download URL rejected: {0}")]
    InsecureUrl(String),
    /// HTTP transport error while downloading a pack.
    #[error("pack download network error: {0}")]
    Network(String),
    /// Requested pack is not installed.
    #[error("pack not installed: {0}")]
    NotInstalled(String),
    /// Archive parsing, JSON parsing, or installation state error.
    #[error("pack installation error: {0}")]
    Install(String),
    /// Filesystem I/O failure.
    #[error("pack filesystem error: {0}")]
    Io(#[from] std::io::Error),
}
