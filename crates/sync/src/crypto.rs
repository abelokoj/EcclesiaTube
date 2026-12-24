//! Versioned ECSP v1 authenticated encryption for CRDT sync envelopes using Argon2id KDF
//! and Encrypt-then-MAC HMAC-SHA256-CTR framing.

use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::rand_core::{OsRng, RngCore},
};
use sha2::{Digest, Sha256};

use crate::crdt::SyncState;
use crate::{SyncEnvelope, SyncError};

/// Wire protocol revision for Ecclesia Sync Protocol v1 (ECSP v1).
pub const ECSP_PROTOCOL_VERSION: u16 = 1;

/// Four-byte binary wire framing magic header.
pub const ECSP_WIRE_MAGIC: &[u8; 4] = b"ECSP";

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 32;
const KEY_LEN: usize = 32;
const MAX_WIRE_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

/// Argon2id cost profile stored inside the authenticated envelope header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KdfProfile {
    /// Production recommended Argon2id cost (`m=19456 KiB, t=2, p=1`).
    #[default]
    Standard,
    /// Lighter Argon2id cost (`m=1024 KiB, t=1, p=1`) for constrained hardware or deterministic tests.
    Interactive,
}

impl KdfProfile {
    const fn tag(self) -> u8 {
        match self {
            Self::Standard => 1,
            Self::Interactive => 2,
        }
    }

    const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Standard),
            2 => Some(Self::Interactive),
            _ => None,
        }
    }

    fn argon2_instance(self) -> Result<Argon2<'static>, SyncError> {
        let params = match self {
            Self::Standard => Params::new(19_456, 2, 1, Some(KEY_LEN)),
            Self::Interactive => Params::new(1_024, 1, 1, Some(KEY_LEN)),
        }
        .map_err(|err| SyncError::Crypto(err.to_string()))?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }
}

/// Seals `state` into an authenticated encrypted ECSP v1 [`SyncEnvelope`] under `passphrase`
/// using [`KdfProfile::Standard`].
///
/// # Errors
/// Returns [`SyncError`] if `passphrase` is empty or encryption fails.
pub fn seal_envelope(
    state: &SyncState,
    passphrase: &str,
    lamport_clock: u64,
) -> Result<SyncEnvelope, SyncError> {
    seal_envelope_with_profile(state, passphrase, lamport_clock, KdfProfile::Standard)
}

/// Seals `state` into an authenticated encrypted ECSP v1 [`SyncEnvelope`] using `kdf_profile`.
///
/// # Errors
/// Returns [`SyncError`] if `passphrase` is empty or encryption fails.
pub fn seal_envelope_with_profile(
    state: &SyncState,
    passphrase: &str,
    lamport_clock: u64,
    kdf_profile: KdfProfile,
) -> Result<SyncEnvelope, SyncError> {
    if passphrase.is_empty() {
        return Err(SyncError::InvalidConfig(
            "sync passphrase must not be empty".to_owned(),
        ));
    }

    let plaintext =
        serde_json::to_vec(state).map_err(|err| SyncError::Serialization(err.to_string()))?;

    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);

    let (enc_key, mac_key) = derive_subkeys(passphrase, &salt, &nonce, kdf_profile)?;
    let encrypted = apply_prf_keystream(&enc_key, &nonce, &plaintext);
    let tag = compute_auth_tag(
        &mac_key,
        ECSP_PROTOCOL_VERSION,
        kdf_profile.tag(),
        lamport_clock,
        &salt,
        &nonce,
        &encrypted,
    );

    let mut ciphertext = Vec::with_capacity(1 + SALT_LEN + encrypted.len() + TAG_LEN);
    ciphertext.push(kdf_profile.tag());
    ciphertext.extend_from_slice(&salt);
    ciphertext.extend_from_slice(&encrypted);
    ciphertext.extend_from_slice(&tag);

    Ok(SyncEnvelope {
        protocol_version: ECSP_PROTOCOL_VERSION,
        lamport_clock,
        nonce: nonce.to_vec(),
        ciphertext,
    })
}

/// Authenticates and decrypts an ECSP v1 [`SyncEnvelope`] into a [`SyncState`].
///
/// Verifies the full Encrypt-then-MAC HMAC-SHA256 authentication tag in constant time before
/// decrypting or deserializing any payload bytes.
///
/// # Errors
/// Returns [`SyncError::AuthenticationFailed`] if the passphrase is wrong or any envelope field
/// (protocol version, Lamport clock, salt, nonce, ciphertext, or tag) was tampered with.
pub fn open_envelope(envelope: &SyncEnvelope, passphrase: &str) -> Result<SyncState, SyncError> {
    if passphrase.is_empty() {
        return Err(SyncError::AuthenticationFailed);
    }
    if envelope.protocol_version != ECSP_PROTOCOL_VERSION {
        return Err(SyncError::AuthenticationFailed);
    }
    if envelope.nonce.len() != NONCE_LEN || envelope.ciphertext.len() < 1 + SALT_LEN + TAG_LEN {
        return Err(SyncError::AuthenticationFailed);
    }

    let kdf_tag = envelope.ciphertext[0];
    let Some(kdf_profile) = KdfProfile::from_tag(kdf_tag) else {
        return Err(SyncError::AuthenticationFailed);
    };

    let salt_slice = &envelope.ciphertext[1..1 + SALT_LEN];
    let payload_end = envelope.ciphertext.len() - TAG_LEN;
    let encrypted = &envelope.ciphertext[1 + SALT_LEN..payload_end];
    let received_tag_slice = &envelope.ciphertext[payload_end..];

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(salt_slice);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&envelope.nonce);
    let mut received_tag = [0u8; TAG_LEN];
    received_tag.copy_from_slice(received_tag_slice);

    let (enc_key, mac_key) = derive_subkeys(passphrase, &salt, &nonce, kdf_profile)?;
    let expected_tag = compute_auth_tag(
        &mac_key,
        envelope.protocol_version,
        kdf_tag,
        envelope.lamport_clock,
        &salt,
        &nonce,
        encrypted,
    );

    if !ct_eq_32(&expected_tag, &received_tag) {
        return Err(SyncError::AuthenticationFailed);
    }

    let plaintext = apply_prf_keystream(&enc_key, &nonce, encrypted);
    serde_json::from_slice(&plaintext).map_err(|err| SyncError::Serialization(err.to_string()))
}

impl SyncEnvelope {
    /// Encodes this envelope into a compact big-endian binary wire frame (`ECSP` header).
    #[must_use]
    pub fn to_wire_bytes(&self) -> Vec<u8> {
        let nonce_len = u16::try_from(self.nonce.len()).unwrap_or(u16::MAX);
        let ct_len = u32::try_from(self.ciphertext.len()).unwrap_or(u32::MAX);
        let mut out =
            Vec::with_capacity(4 + 2 + 8 + 2 + usize::from(nonce_len) + 4 + ct_len as usize);
        out.extend_from_slice(ECSP_WIRE_MAGIC);
        out.extend_from_slice(&self.protocol_version.to_be_bytes());
        out.extend_from_slice(&self.lamport_clock.to_be_bytes());
        out.extend_from_slice(&nonce_len.to_be_bytes());
        out.extend_from_slice(&self.nonce[..usize::from(nonce_len)]);
        out.extend_from_slice(&ct_len.to_be_bytes());
        out.extend_from_slice(&self.ciphertext[..ct_len as usize]);
        out
    }

    /// Decodes a binary ECSP wire frame produced by [`Self::to_wire_bytes`].
    ///
    /// # Errors
    /// Returns [`SyncError::AuthenticationFailed`] if the frame header or lengths are malformed.
    pub fn from_wire_bytes(bytes: &[u8]) -> Result<Self, SyncError> {
        if bytes.len() < 4 + 2 + 8 + 2 + 4 || &bytes[..4] != ECSP_WIRE_MAGIC {
            return Err(SyncError::AuthenticationFailed);
        }
        let protocol_version = u16::from_be_bytes([bytes[4], bytes[5]]);
        let lamport_clock = u64::from_be_bytes([
            bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13],
        ]);
        let nonce_len = usize::from(u16::from_be_bytes([bytes[14], bytes[15]]));
        let nonce_start: usize = 16;
        let nonce_end = nonce_start.saturating_add(nonce_len);
        if nonce_end.saturating_add(4) > bytes.len() {
            return Err(SyncError::AuthenticationFailed);
        }
        let nonce = bytes[nonce_start..nonce_end].to_vec();
        let ct_len_bytes = [
            bytes[nonce_end],
            bytes[nonce_end + 1],
            bytes[nonce_end + 2],
            bytes[nonce_end + 3],
        ];
        let ct_len = usize::try_from(u32::from_be_bytes(ct_len_bytes))
            .map_err(|_| SyncError::AuthenticationFailed)?;
        if ct_len > MAX_WIRE_PAYLOAD_BYTES {
            return Err(SyncError::AuthenticationFailed);
        }
        let ct_start = nonce_end + 4;
        let ct_end = ct_start.saturating_add(ct_len);
        if ct_end != bytes.len() {
            return Err(SyncError::AuthenticationFailed);
        }
        Ok(Self {
            protocol_version,
            lamport_clock,
            nonce,
            ciphertext: bytes[ct_start..ct_end].to_vec(),
        })
    }
}

/// Computes RFC 2104 HMAC-SHA256 over `key` and `data`.
#[must_use]
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_LEN: usize = 64;
    let mut normalized = [0u8; BLOCK_LEN];
    if key.len() > BLOCK_LEN {
        let digest = Sha256::digest(key);
        normalized[..32].copy_from_slice(&digest);
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_LEN];
    let mut opad = [0x5Cu8; BLOCK_LEN];
    for idx in 0..BLOCK_LEN {
        ipad[idx] ^= normalized[idx];
        opad[idx] ^= normalized[idx];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();

    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_hash);
    out
}

fn derive_subkeys(
    passphrase: &str,
    salt: &[u8; SALT_LEN],
    nonce: &[u8; NONCE_LEN],
    kdf_profile: KdfProfile,
) -> Result<([u8; KEY_LEN], [u8; KEY_LEN]), SyncError> {
    let argon2 = kdf_profile.argon2_instance()?;
    let mut master_key = [0u8; KEY_LEN];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut master_key)
        .map_err(|err| SyncError::Crypto(err.to_string()))?;

    let mut enc_info = Vec::with_capacity(11 + NONCE_LEN);
    enc_info.extend_from_slice(b"ecsp-v1-enc");
    enc_info.extend_from_slice(nonce);
    let enc_key = hmac_sha256(&master_key, &enc_info);

    let mut mac_info = Vec::with_capacity(11 + NONCE_LEN);
    mac_info.extend_from_slice(b"ecsp-v1-mac");
    mac_info.extend_from_slice(nonce);
    let mac_key = hmac_sha256(&master_key, &mac_info);

    Ok((enc_key, mac_key))
}

fn apply_prf_keystream(enc_key: &[u8; KEY_LEN], nonce: &[u8; NONCE_LEN], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut block_input = [0u8; 11 + NONCE_LEN + 8];
    block_input[..11].copy_from_slice(b"ecsp-v1-ctr");
    block_input[11..11 + NONCE_LEN].copy_from_slice(nonce);

    for (counter, chunk) in input.chunks(32).enumerate() {
        let ctr_bytes = (counter as u64).to_be_bytes();
        block_input[11 + NONCE_LEN..].copy_from_slice(&ctr_bytes);
        let keystream = hmac_sha256(enc_key, &block_input);
        for (plain_byte, ks_byte) in chunk.iter().zip(keystream.iter()) {
            out.push(plain_byte ^ ks_byte);
        }
    }
    out
}

fn compute_auth_tag(
    mac_key: &[u8; KEY_LEN],
    protocol_version: u16,
    kdf_tag: u8,
    lamport_clock: u64,
    salt: &[u8; SALT_LEN],
    nonce: &[u8; NONCE_LEN],
    encrypted: &[u8],
) -> [u8; TAG_LEN] {
    let mut buf = Vec::with_capacity(12 + 2 + 1 + 8 + SALT_LEN + NONCE_LEN + 8 + encrypted.len());
    buf.extend_from_slice(b"ecsp-v1-auth");
    buf.extend_from_slice(&protocol_version.to_be_bytes());
    buf.push(kdf_tag);
    buf.extend_from_slice(&lamport_clock.to_be_bytes());
    buf.extend_from_slice(salt);
    buf.extend_from_slice(nonce);
    buf.extend_from_slice(&(encrypted.len() as u64).to_be_bytes());
    buf.extend_from_slice(encrypted);
    hmac_sha256(mac_key, &buf)
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&left, &right) in a.iter().zip(b.iter()) {
        diff |= left ^ right;
    }
    std::hint::black_box(diff) == 0
}
