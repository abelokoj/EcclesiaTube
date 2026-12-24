//! Atomic runtime pack downloader, verifier, installer, and rollback manager.

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{PackId, PackKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::archive::{ExtractLimits, safe_extract_zip_file};
use crate::discovery::{BinarySearchPolicy, DiscoveredBinary, discover_binary};
use crate::error::PackError;
use crate::manifest::{PackManifest, RuntimeBinary, current_target_triple};
use crate::verify::{verify_file_digest, verify_manifest_signature_with_key};

/// Receipt filename written inside every atomically installed pack directory.
pub(crate) const RECEIPT_FILENAME: &str = ".pack-receipt.json";

/// Download streaming chunk size (64 KiB).
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;

static STAGING_NONCE: AtomicU64 = AtomicU64::new(1);

/// Controls whether installation requires `manifest.target` to match the running platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TargetCheckPolicy {
    /// Reject manifests whose target triple differs from [`current_target_triple`].
    #[default]
    EnforceCurrentTarget,
    /// Accept any non-empty target triple (useful for cross-platform font or model packs).
    AnyTarget,
}

/// Receipt persisted inside an installed pack directory after cryptographic verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackReceipt {
    /// Installed pack identifier.
    pub id: PackId,
    /// Functional runtime category.
    pub kind: PackKind,
    /// Installed semantic version.
    pub version: String,
    /// Target platform triple recorded in the signed manifest.
    pub target: String,
    /// Verified lowercase SHA-256 hex digest of the source archive.
    pub sha256_hex: String,
    /// Unix epoch seconds when installation completed.
    pub installed_at_unix: i64,
    /// Relative paths of all files extracted for this pack.
    pub files: Vec<String>,
}

/// Progress snapshot emitted while streaming a signed pack archive over HTTPS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackDownloadProgress {
    /// Pack identifier being downloaded.
    pub pack_id: PackId,
    /// Bytes received and written to staging so far.
    pub bytes_downloaded: u64,
    /// Total expected archive size declared by the signed manifest.
    pub total_bytes: u64,
}

/// Manages verification, atomic installation, rollback, and binary discovery for runtime packs.
#[derive(Debug, Clone)]
pub struct PackManager {
    packs_root: PathBuf,
    limits: ExtractLimits,
    target_policy: TargetCheckPolicy,
    #[cfg(test)]
    test_verifying_key: Option<[u8; 32]>,
    #[cfg(test)]
    allow_loopback_http: bool,
}

impl PackManager {
    /// Creates a pack manager rooted at `packs_root`.
    #[must_use]
    pub fn new(packs_root: PathBuf) -> Self {
        Self {
            packs_root,
            limits: ExtractLimits::default(),
            target_policy: TargetCheckPolicy::EnforceCurrentTarget,
            #[cfg(test)]
            test_verifying_key: None,
            #[cfg(test)]
            allow_loopback_http: false,
        }
    }

    /// Resolves the default platform user data directory for Ecclesia Tube runtime packs.
    #[must_use]
    pub fn default_packs_dir() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                return PathBuf::from(local).join("EcclesiaTube").join("packs");
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = env::var_os("HOME") {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("EcclesiaTube")
                    .join("packs");
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
                return PathBuf::from(xdg).join("ecclesiatube").join("packs");
            }
            if let Some(home) = env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("ecclesiatube")
                    .join("packs");
            }
        }
        env::temp_dir().join("ecclesiatube-packs")
    }

    /// Overrides the archive extraction safety limits.
    #[must_use]
    pub fn with_limits(mut self, limits: ExtractLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Configures whether target-triple verification is enforced during installation.
    #[must_use]
    pub fn with_target_policy(mut self, policy: TargetCheckPolicy) -> Self {
        self.target_policy = policy;
        self
    }

    /// Returns the root directory storing staged and installed packs.
    #[must_use]
    pub fn packs_root(&self) -> &Path {
        &self.packs_root
    }

    /// Returns the installation directory path for `pack_id`.
    #[must_use]
    pub fn installed_dir(&self, pack_id: &PackId) -> PathBuf {
        self.packs_root.join("installed").join(pack_id.as_str())
    }

    /// Verifies `manifest` and installs `archive_path` atomically with rollback protection.
    ///
    /// Verification order:
    /// 1. Validate manifest fields and optional target-triple match.
    /// 2. Verify Ed25519 signature against the compiled-in maintainer verifying key.
    /// 3. Verify streaming SHA-256 digest and byte size of `archive_path`.
    /// 4. Extract safely into an isolated staging directory.
    /// 5. Atomically swap staging into `installed/<pack_id>`, restoring the previous version on
    ///    any failure.
    ///
    /// # Errors
    /// Returns [`PackError`] if verification, extraction, or atomic installation fails.
    pub fn install_from_archive_file(
        &self,
        manifest: &PackManifest,
        archive_path: &Path,
    ) -> Result<InstalledPackReceipt, PackError> {
        self.verify_manifest(manifest)?;
        verify_file_digest(
            archive_path,
            &manifest.sha256_hex,
            Some(manifest.size_bytes),
        )?;
        self.stage_and_swap(manifest, archive_path)
    }

    /// Downloads a signed pack over HTTPS, verifies its signature and streaming SHA-256 digest,
    /// and installs it atomically with rollback protection.
    ///
    /// The Ed25519 manifest signature is verified before any network connection is opened.
    ///
    /// # Errors
    /// Returns [`PackError`] on invalid signature, insecure URL, network failure, digest mismatch,
    /// unsafe archive entry, or installation failure.
    pub fn download_and_install(
        &self,
        manifest: &PackManifest,
        agent: &ureq::Agent,
        mut on_progress: Option<&mut dyn FnMut(PackDownloadProgress)>,
    ) -> Result<InstalledPackReceipt, PackError> {
        self.verify_manifest(manifest)?;
        self.validate_download_url(&manifest.download_url)?;

        let staging_root = self.packs_root.join("staging");
        fs::create_dir_all(&staging_root)?;
        let nonce = next_nonce();
        let temp_archive = staging_root.join(format!("{}-{nonce}.zip.part", manifest.id.as_str()));

        let download_result = (|| -> Result<InstalledPackReceipt, PackError> {
            let mut response = agent
                .get(&manifest.download_url)
                .call()
                .map_err(|err| PackError::Network(err.to_string()))?;

            let mut reader = response.body_mut().as_reader();
            let mut out = File::create(&temp_archive)?;
            let mut hasher = Sha256::new();
            let mut buf = [0u8; DOWNLOAD_CHUNK_BYTES];
            let mut downloaded: u64 = 0;

            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                downloaded = downloaded.saturating_add(n as u64);
                if downloaded > manifest.size_bytes {
                    return Err(PackError::SizeMismatch {
                        expected: manifest.size_bytes,
                        actual: downloaded,
                    });
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n])?;
                if let Some(cb) = on_progress.as_deref_mut() {
                    cb(PackDownloadProgress {
                        pack_id: manifest.id.clone(),
                        bytes_downloaded: downloaded,
                        total_bytes: manifest.size_bytes,
                    });
                }
            }
            out.flush()?;
            drop(out);

            if downloaded != manifest.size_bytes {
                return Err(PackError::SizeMismatch {
                    expected: manifest.size_bytes,
                    actual: downloaded,
                });
            }

            let actual_hex = encode_hex(&hasher.finalize());
            if !actual_hex.eq_ignore_ascii_case(manifest.sha256_hex.trim()) {
                return Err(PackError::DigestMismatch {
                    expected: manifest.sha256_hex.clone(),
                    actual: actual_hex,
                });
            }

            self.stage_and_swap(manifest, &temp_archive)
        })();

        let _ = fs::remove_file(&temp_archive);
        download_result
    }

    /// Lists all installed packs that carry a valid receipt under `packs_root/installed/`.
    ///
    /// # Errors
    /// Returns [`PackError::Io`] or [`PackError::Install`] if directory enumeration or receipt
    /// parsing fails.
    pub fn list_installed(&self) -> Result<Vec<InstalledPackReceipt>, PackError> {
        let installed_root = self.packs_root.join("installed");
        if !installed_root.exists() {
            return Ok(Vec::new());
        }

        let mut receipts = Vec::new();
        for entry in fs::read_dir(&installed_root)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let receipt_path = path.join(RECEIPT_FILENAME);
            if !receipt_path.is_file() {
                continue;
            }
            let text = fs::read_to_string(&receipt_path)?;
            let receipt: InstalledPackReceipt =
                serde_json::from_str(&text).map_err(|err| PackError::Install(err.to_string()))?;
            receipts.push(receipt);
        }
        receipts.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(receipts)
    }

    /// Loads the receipt for an installed pack, or returns `Ok(None)` if not installed.
    ///
    /// # Errors
    /// Returns [`PackError::Io`] or [`PackError::Install`] if the receipt exists but cannot be
    /// parsed.
    pub fn get_installed(
        &self,
        pack_id: &PackId,
    ) -> Result<Option<InstalledPackReceipt>, PackError> {
        let receipt_path = self.installed_dir(pack_id).join(RECEIPT_FILENAME);
        if !receipt_path.is_file() {
            return Ok(None);
        }
        let text = fs::read_to_string(&receipt_path)?;
        let receipt: InstalledPackReceipt =
            serde_json::from_str(&text).map_err(|err| PackError::Install(err.to_string()))?;
        Ok(Some(receipt))
    }

    /// Removes an installed pack directory.
    ///
    /// # Errors
    /// Returns [`PackError::NotInstalled`] if the pack does not exist, or [`PackError::Io`] on
    /// filesystem failure.
    pub fn uninstall(&self, pack_id: &PackId) -> Result<(), PackError> {
        let target = self.installed_dir(pack_id);
        if !target.exists() {
            return Err(PackError::NotInstalled(pack_id.as_str().to_owned()));
        }
        fs::remove_dir_all(&target)?;
        Ok(())
    }

    /// Discovers an optional runtime binary using `policy`.
    #[must_use]
    pub fn discover_binary(
        &self,
        binary: RuntimeBinary,
        policy: BinarySearchPolicy,
    ) -> Option<DiscoveredBinary> {
        discover_binary(&self.packs_root, binary, policy)
    }

    fn verify_manifest(&self, manifest: &PackManifest) -> Result<(), PackError> {
        if matches!(self.target_policy, TargetCheckPolicy::EnforceCurrentTarget)
            && manifest.target != "any"
            && manifest.target != current_target_triple()
        {
            return Err(PackError::TargetMismatch {
                expected: current_target_triple().to_owned(),
                actual: manifest.target.clone(),
            });
        }
        verify_manifest_signature_with_key(manifest, self.active_verifying_key())
    }

    fn active_verifying_key(&self) -> &[u8; 32] {
        #[cfg(test)]
        if let Some(ref key) = self.test_verifying_key {
            return key;
        }
        &crate::verify::MAINTAINER_ED25519_PUBLIC_KEY
    }

    fn validate_download_url(&self, url: &str) -> Result<(), PackError> {
        let trimmed = url.trim();
        if trimmed.starts_with("https://") {
            return Ok(());
        }
        #[cfg(test)]
        if self.allow_loopback_http
            && (trimmed.starts_with("http://127.0.0.1:")
                || trimmed.starts_with("http://localhost:"))
        {
            return Ok(());
        }
        Err(PackError::InsecureUrl(trimmed.to_owned()))
    }

    fn stage_and_swap(
        &self,
        manifest: &PackManifest,
        archive_path: &Path,
    ) -> Result<InstalledPackReceipt, PackError> {
        let nonce = next_nonce();
        let staging_dir = self
            .packs_root
            .join("staging")
            .join(format!("{}-{nonce}", manifest.id.as_str()));
        let installed_root = self.packs_root.join("installed");
        let backup_root = self.packs_root.join("backup");

        fs::create_dir_all(&staging_dir)?;
        fs::create_dir_all(&installed_root)?;
        fs::create_dir_all(&backup_root)?;

        let extracted = match safe_extract_zip_file(archive_path, &staging_dir, self.limits) {
            Ok(files) => files,
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
        };

        let receipt = InstalledPackReceipt {
            id: manifest.id.clone(),
            kind: manifest.kind,
            version: manifest.version.clone(),
            target: manifest.target.clone(),
            sha256_hex: manifest.sha256_hex.to_ascii_lowercase(),
            installed_at_unix: current_unix_secs(),
            files: extracted
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect(),
        };

        let receipt_json = match serde_json::to_string_pretty(&receipt) {
            Ok(json) => json,
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(PackError::Install(err.to_string()));
            }
        };
        if let Err(err) = fs::write(staging_dir.join(RECEIPT_FILENAME), receipt_json) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(PackError::Io(err));
        }

        let final_dir = installed_root.join(manifest.id.as_str());
        let backup_dir = backup_root.join(format!("{}-{nonce}", manifest.id.as_str()));
        let had_existing = final_dir.exists();

        if had_existing && let Err(err) = fs::rename(&final_dir, &backup_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(PackError::Io(err));
        }

        if let Err(err) = fs::rename(&staging_dir, &final_dir) {
            // Roll back to previous installed version if the atomic swap failed.
            if had_existing && backup_dir.exists() {
                let _ = fs::rename(&backup_dir, &final_dir);
            }
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(PackError::Io(err));
        }

        if had_existing && backup_dir.exists() {
            let _ = fs::remove_dir_all(&backup_dir);
        }

        Ok(receipt)
    }

    #[cfg(test)]
    pub(crate) fn with_test_key(mut self, verifying_key: [u8; 32]) -> Self {
        self.test_verifying_key = Some(verifying_key);
        self
    }

    #[cfg(test)]
    pub(crate) fn allow_loopback_http_for_tests(mut self) -> Self {
        self.allow_loopback_http = true;
        self
    }
}

fn next_nonce() -> u64 {
    let seq = STAGING_NONCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as u64);
    (nanos << 16) ^ seq
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
