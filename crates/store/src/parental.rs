//! Argon2id parental lock hashing, constant-time verification, and exponential lockout cooldowns.

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError};

/// Policy governing failed parental passphrase lockout cooldowns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParentalLockPolicy {
    /// Number of consecutive failed attempts allowed before cooldown starts.
    pub max_attempts_before_cooldown: u32,
    /// Base cooldown duration in seconds upon hitting the failure limit.
    pub base_cooldown_secs: u64,
    /// Hard upper bound for exponential backoff cooldown in seconds.
    pub max_cooldown_secs: u64,
}

impl Default for ParentalLockPolicy {
    fn default() -> Self {
        Self {
            max_attempts_before_cooldown: 5,
            base_cooldown_secs: 30,
            max_cooldown_secs: 900,
        }
    }
}

/// Observable status of the local parental control lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentalLockStatus {
    /// No parental lock passphrase has been configured.
    NotConfigured,
    /// Parental lock is configured and currently accepting unlock attempts.
    Ready {
        /// Number of consecutive failed attempts recorded since last unlock.
        failed_attempts: u32,
    },
    /// Parental lock is temporarily cooling down after repeated invalid attempts.
    CooldownActive {
        /// Remaining seconds until the next attempt is accepted.
        remaining_secs: u64,
        /// Consecutive failed attempts triggering this cooldown.
        failed_attempts: u32,
    },
}

/// Outcome returned when verifying a candidate parental unlock passphrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentalVerificationOutcome {
    /// No parental passphrase is configured in the store.
    NotConfigured,
    /// Passphrase verified cleanly; failed-attempt counter and cooldown cleared.
    Verified,
    /// Candidate passphrase did not match.
    InvalidPassphrase {
        /// Updated consecutive failure count.
        failed_attempts: u32,
        /// Applied cooldown seconds (`0` if still below threshold).
        cooldown_secs: u64,
    },
    /// Verification was skipped because an active lockout cooldown has not yet elapsed.
    CooldownActive {
        /// Remaining cooldown seconds.
        remaining_secs: u64,
    },
}

/// Hashes a parental control passphrase with Argon2id and a fresh OS random salt.
///
/// # Errors
/// Returns [`StoreError::PassphraseHash`] if `passphrase` is empty or hashing fails.
pub fn hash_parental_passphrase(passphrase: &str) -> Result<String, StoreError> {
    if passphrase.trim().is_empty() {
        return Err(StoreError::PassphraseHash(
            "parental passphrase must not be empty".to_owned(),
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(passphrase.as_bytes(), &salt)
        .map_err(|err| StoreError::PassphraseHash(err.to_string()))?;
    Ok(hash.to_string())
}

/// Verifies a candidate parental passphrase against a stored Argon2id PHC hash string
/// using constant-time digest comparison.
///
/// # Errors
/// Returns [`StoreError::PassphraseHash`] if `phc_hash` is malformed.
pub fn verify_parental_passphrase(passphrase: &str, phc_hash: &str) -> Result<bool, StoreError> {
    let parsed =
        PasswordHash::new(phc_hash).map_err(|err| StoreError::PassphraseHash(err.to_string()))?;
    Ok(Argon2::default()
        .verify_password(passphrase.as_bytes(), &parsed)
        .is_ok())
}

impl Store {
    /// Hashes and persists a new Argon2id parental lock passphrase, resetting lockout counters.
    ///
    /// # Errors
    /// Returns [`StoreError`] if `passphrase` is empty, hashing fails, or SQLite write fails.
    pub fn set_parental_passphrase(
        &self,
        passphrase: &str,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        let phc_hash = hash_parental_passphrase(passphrase)?;
        self.conn.execute(
            "INSERT INTO parental_lock (id, passphrase_hash, failed_attempts, locked_until_unix, updated_at_unix)
             VALUES (1, ?1, 0, NULL, ?2)
             ON CONFLICT(id) DO UPDATE SET
                 passphrase_hash = excluded.passphrase_hash,
                 failed_attempts = 0,
                 locked_until_unix = NULL,
                 updated_at_unix = excluded.updated_at_unix",
            params![phc_hash, now_unix],
        )?;
        Ok(())
    }

    /// Returns `true` when an Argon2id parental passphrase is stored locally.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn has_parental_passphrase(&self) -> Result<bool, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT 1 FROM parental_lock WHERE id = 1")?;
        let exists: Option<i64> = stmt.query_row([], |row| row.get(0)).optional()?;
        Ok(exists.is_some())
    }

    /// Queries the current parental lock readiness and remaining cooldown at `now_unix`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn parental_lock_status(&self, now_unix: i64) -> Result<ParentalLockStatus, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT failed_attempts, locked_until_unix FROM parental_lock WHERE id = 1",
        )?;
        let row: Option<(i64, Option<i64>)> = stmt
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;

        let Some((failed_raw, locked_until)) = row else {
            return Ok(ParentalLockStatus::NotConfigured);
        };
        let failed_attempts = u32::try_from(failed_raw.max(0)).unwrap_or(u32::MAX);
        if let Some(until) = locked_until
            && until > now_unix
        {
            let remaining = u64::try_from(until - now_unix).unwrap_or(0);
            return Ok(ParentalLockStatus::CooldownActive {
                remaining_secs: remaining,
                failed_attempts,
            });
        }
        Ok(ParentalLockStatus::Ready { failed_attempts })
    }

    /// Verifies `candidate` against the stored Argon2id hash while enforcing lockout cooldowns.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite or stored hash corruption failure.
    pub fn verify_parental_unlock(
        &self,
        candidate: &str,
        policy: &ParentalLockPolicy,
        now_unix: i64,
    ) -> Result<ParentalVerificationOutcome, StoreError> {
        let row: Option<(String, i64, Option<i64>)> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT passphrase_hash, failed_attempts, locked_until_unix
                 FROM parental_lock
                 WHERE id = 1",
            )?;
            stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?
        };

        let Some((phc_hash, failed_raw, locked_until)) = row else {
            return Ok(ParentalVerificationOutcome::NotConfigured);
        };

        if let Some(until) = locked_until
            && until > now_unix
        {
            let remaining = u64::try_from(until - now_unix).unwrap_or(0);
            return Ok(ParentalVerificationOutcome::CooldownActive {
                remaining_secs: remaining,
            });
        }

        if verify_parental_passphrase(candidate, &phc_hash)? {
            self.conn.execute(
                "UPDATE parental_lock
                 SET failed_attempts = 0, locked_until_unix = NULL, updated_at_unix = ?1
                 WHERE id = 1",
                params![now_unix],
            )?;
            return Ok(ParentalVerificationOutcome::Verified);
        }

        let prev_failed = u32::try_from(failed_raw.max(0)).unwrap_or(u32::MAX);
        let next_failed = prev_failed.saturating_add(1);
        let threshold = policy.max_attempts_before_cooldown.max(1);
        let (cooldown_secs, next_locked_until) = if next_failed >= threshold {
            let exponent = (next_failed - threshold).min(10);
            let factor = 1u64 << exponent;
            let secs = policy
                .base_cooldown_secs
                .saturating_mul(factor)
                .min(policy.max_cooldown_secs);
            let until = now_unix.saturating_add(i64::try_from(secs).unwrap_or(i64::MAX));
            (secs, Some(until))
        } else {
            (0, None)
        };

        self.conn.execute(
            "UPDATE parental_lock
             SET failed_attempts = ?1, locked_until_unix = ?2, updated_at_unix = ?3
             WHERE id = 1",
            params![i64::from(next_failed), next_locked_until, now_unix],
        )?;

        Ok(ParentalVerificationOutcome::InvalidPassphrase {
            failed_attempts: next_failed,
            cooldown_secs,
        })
    }

    /// Removes the parental lock passphrase only after verifying `current_passphrase`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite or verification error.
    pub fn clear_parental_passphrase(
        &self,
        current_passphrase: &str,
        policy: &ParentalLockPolicy,
        now_unix: i64,
    ) -> Result<ParentalVerificationOutcome, StoreError> {
        let outcome = self.verify_parental_unlock(current_passphrase, policy, now_unix)?;
        if matches!(outcome, ParentalVerificationOutcome::Verified) {
            self.conn
                .execute("DELETE FROM parental_lock WHERE id = 1", [])?;
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parental_lock_enforces_cooldown_backoff_and_resets_on_unlock() {
        let store = Store::open_in_memory().expect("open store");
        let policy = ParentalLockPolicy {
            max_attempts_before_cooldown: 2,
            base_cooldown_secs: 30,
            max_cooldown_secs: 300,
        };

        assert_eq!(
            store.parental_lock_status(1_000).expect("status"),
            ParentalLockStatus::NotConfigured
        );

        store
            .set_parental_passphrase("sanctuary-pass-2026", 1_000)
            .expect("set passphrase");
        assert!(store.has_parental_passphrase().expect("has passphrase"));

        // Attempt 1: wrong, still under threshold.
        assert_eq!(
            store
                .verify_parental_unlock("wrong-1", &policy, 1_001)
                .expect("attempt 1"),
            ParentalVerificationOutcome::InvalidPassphrase {
                failed_attempts: 1,
                cooldown_secs: 0,
            }
        );

        // Attempt 2: wrong, triggers 30s cooldown.
        assert_eq!(
            store
                .verify_parental_unlock("wrong-2", &policy, 1_002)
                .expect("attempt 2"),
            ParentalVerificationOutcome::InvalidPassphrase {
                failed_attempts: 2,
                cooldown_secs: 30,
            }
        );

        // Attempt during cooldown must be blocked even with the right passphrase!
        assert_eq!(
            store
                .verify_parental_unlock("sanctuary-pass-2026", &policy, 1_010)
                .expect("blocked"),
            ParentalVerificationOutcome::CooldownActive { remaining_secs: 22 }
        );

        // Attempt after cooldown expires with wrong passphrase doubles cooldown to 60s.
        assert_eq!(
            store
                .verify_parental_unlock("wrong-3", &policy, 1_040)
                .expect("attempt 3"),
            ParentalVerificationOutcome::InvalidPassphrase {
                failed_attempts: 3,
                cooldown_secs: 60,
            }
        );

        // After 60s cooldown, correct passphrase unlocks and resets counters.
        assert_eq!(
            store
                .verify_parental_unlock("sanctuary-pass-2026", &policy, 1_105)
                .expect("unlock"),
            ParentalVerificationOutcome::Verified
        );
        assert_eq!(
            store.parental_lock_status(1_106).expect("ready"),
            ParentalLockStatus::Ready { failed_attempts: 0 }
        );

        // Clearing requires valid passphrase.
        assert_eq!(
            store
                .clear_parental_passphrase("sanctuary-pass-2026", &policy, 1_110)
                .expect("clear"),
            ParentalVerificationOutcome::Verified
        );
        assert!(!store.has_parental_passphrase().expect("cleared"));
    }

    #[test]
    fn empty_passphrase_is_rejected() {
        assert!(hash_parental_passphrase("").is_err());
        assert!(hash_parental_passphrase("   ").is_err());
    }
}
