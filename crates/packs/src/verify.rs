//! Cryptographic Ed25519 signature verification and streaming SHA-256 digest checks.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::error::PackError;
use crate::manifest::{PackManifest, canonical_manifest_payload, validate_manifest_fields};

/// Streaming I/O buffer size used when hashing pack archives on disk (64 KiB).
const HASH_CHUNK_BYTES: usize = 64 * 1024;

/// Compiled-in EccleSoft Labs maintainer Ed25519 verifying key for production runtime packs.
///
/// Production builds verify pack manifests exclusively against this constant. It cannot be
/// overridden through settings files, environment variables, or CLI flags.
pub const MAINTAINER_ED25519_PUBLIC_KEY: [u8; 32] = [
    0x90, 0xbc, 0x24, 0xff, 0x32, 0xa8, 0x15, 0x26, 0xb4, 0xd5, 0xf2, 0x5a, 0xd0, 0xf7, 0x4c, 0x35,
    0x22, 0x64, 0x87, 0xb6, 0x83, 0x75, 0x43, 0xd4, 0x19, 0x95, 0x2d, 0xd5, 0xba, 0x3e, 0xda, 0x41,
];

/// Returns the parsed compiled-in maintainer [`VerifyingKey`].
///
/// # Errors
/// Returns [`PackError::InvalidPublicKey`] if the embedded key fails curve validation.
pub fn maintainer_verifying_key() -> Result<VerifyingKey, PackError> {
    VerifyingKey::from_bytes(&MAINTAINER_ED25519_PUBLIC_KEY)
        .map_err(|_| PackError::InvalidPublicKey)
}

/// Computes the lowercase hex SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_digest_hex(&digest)
}

/// Streams `reader` in fixed chunks, returning `(lowercase_sha256_hex, total_bytes_read)`.
///
/// # Errors
/// Returns [`PackError::Io`] if reading fails.
pub fn sha256_reader<R: Read>(reader: &mut R) -> Result<(String, u64), PackError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_CHUNK_BYTES];
    let mut total_bytes: u64 = 0;

    loop {
        let read = reader.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total_bytes = total_bytes.saturating_add(read as u64);
    }

    Ok((encode_digest_hex(&hasher.finalize()), total_bytes))
}

/// Computes the streaming SHA-256 digest and byte length of the file at `path`.
///
/// # Errors
/// Returns [`PackError::Io`] if the file cannot be opened or read.
pub fn sha256_file(path: &Path) -> Result<(String, u64), PackError> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(HASH_CHUNK_BYTES, file);
    sha256_reader(&mut reader)
}

/// Decodes a base64-encoded 64-byte Ed25519 signature string.
///
/// # Errors
/// Returns [`PackError::InvalidSignature`] if base64 decoding fails or length is not 64 bytes.
pub fn decode_signature_b64(signature_b64: &str) -> Result<[u8; 64], PackError> {
    let bytes = STANDARD
        .decode(signature_b64.trim())
        .map_err(|_| PackError::InvalidSignature)?;
    bytes.try_into().map_err(|_| PackError::InvalidSignature)
}

/// Verifies an Ed25519 `signature_bytes` over `payload` using `public_key_bytes`.
///
/// # Errors
/// Returns [`PackError::InvalidPublicKey`] or [`PackError::InvalidSignature`] on failure.
pub fn verify_ed25519_signature(
    public_key_bytes: &[u8; 32],
    payload: &[u8],
    signature_bytes: &[u8; 64],
) -> Result<(), PackError> {
    let key =
        VerifyingKey::from_bytes(public_key_bytes).map_err(|_| PackError::InvalidPublicKey)?;
    let sig = Signature::from_bytes(signature_bytes);
    key.verify(payload, &sig)
        .map_err(|_| PackError::InvalidSignature)
}

/// Verifies `manifest` against the compiled-in [`MAINTAINER_ED25519_PUBLIC_KEY`].
///
/// # Errors
/// Returns [`PackError::Install`], [`PackError::InvalidPublicKey`], or
/// [`PackError::InvalidSignature`] if validation or cryptographic verification fails.
pub fn verify_manifest_signature(manifest: &PackManifest) -> Result<(), PackError> {
    verify_manifest_signature_with_key(manifest, &MAINTAINER_ED25519_PUBLIC_KEY)
}

pub(crate) fn verify_manifest_signature_with_key(
    manifest: &PackManifest,
    public_key_bytes: &[u8; 32],
) -> Result<(), PackError> {
    validate_manifest_fields(manifest)?;
    let sig_bytes = decode_signature_b64(&manifest.signature_b64)?;
    let payload = canonical_manifest_payload(manifest);
    verify_ed25519_signature(public_key_bytes, &payload, &sig_bytes)
}

/// Verifies that `archive_bytes` matches `expected_sha256_hex` (case-insensitive).
///
/// # Errors
/// Returns [`PackError::DigestMismatch`] if the computed SHA-256 differs.
pub fn verify_archive_digest(
    archive_bytes: &[u8],
    expected_sha256_hex: &str,
) -> Result<(), PackError> {
    let actual = sha256_hex(archive_bytes);
    if !constant_time_ascii_eq(&actual, &expected_sha256_hex.trim().to_ascii_lowercase()) {
        return Err(PackError::DigestMismatch {
            expected: expected_sha256_hex.to_owned(),
            actual,
        });
    }
    Ok(())
}

/// Verifies the streaming SHA-256 digest and optional byte length of `path` on disk.
///
/// # Errors
/// Returns [`PackError::Io`], [`PackError::SizeMismatch`], or [`PackError::DigestMismatch`].
pub fn verify_file_digest(
    path: &Path,
    expected_sha256_hex: &str,
    expected_size_bytes: Option<u64>,
) -> Result<u64, PackError> {
    let (actual_hex, actual_bytes) = sha256_file(path)?;
    if let Some(expected_bytes) = expected_size_bytes
        && actual_bytes != expected_bytes
    {
        return Err(PackError::SizeMismatch {
            expected: expected_bytes,
            actual: actual_bytes,
        });
    }
    let normalized_expected = expected_sha256_hex.trim().to_ascii_lowercase();
    if !constant_time_ascii_eq(&actual_hex, &normalized_expected) {
        return Err(PackError::DigestMismatch {
            expected: expected_sha256_hex.to_owned(),
            actual: actual_hex,
        });
    }
    Ok(actual_bytes)
}

fn encode_digest_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn constant_time_ascii_eq(lhs: &str, rhs: &str) -> bool {
    let a = lhs.as_bytes();
    let b = rhs.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
