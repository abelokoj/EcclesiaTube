//! Signed runtime pack manifest schema, canonical signing payload, and binary descriptors.

use ecclesia_tube_core::{PackId, PackKind};
use serde::{Deserialize, Serialize};

use crate::error::PackError;

/// Canonical domain separator prefix prepended to signed pack manifest payloads.
const MANIFEST_DOMAIN_PREFIX: &str = "ecclesiatube-pack-manifest-v1";

/// Well-known optional runtime binaries distributed via signed packs or discovered on host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeBinary {
    /// Native `libmpv` shared library for hardware-accelerated playback.
    Libmpv,
    /// `yt-dlp` fallback extractor and downloader executable.
    YtDlp,
    /// `ffmpeg` stream muxer and transcoder executable.
    Ffmpeg,
    /// `bgutil-pot` proof-of-origin token provider executable.
    BgutilPot,
}

impl RuntimeBinary {
    /// All known runtime binaries managed or discovered by Ecclesia Tube.
    pub const ALL: [Self; 4] = [Self::Libmpv, Self::YtDlp, Self::Ffmpeg, Self::BgutilPot];

    /// Stable canonical name for logs and diagnostics.
    #[must_use]
    pub const fn canonical_name(self) -> &'static str {
        match self {
            Self::Libmpv => "libmpv",
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::BgutilPot => "bgutil-pot",
        }
    }

    /// Corresponding [`PackKind`] supplying this runtime binary.
    #[must_use]
    pub const fn pack_kind(self) -> PackKind {
        match self {
            Self::Libmpv => PackKind::LibmpvRuntime,
            Self::YtDlp | Self::Ffmpeg | Self::BgutilPot => PackKind::ExtractorAndDownloads,
        }
    }

    /// Candidate filenames searched inside installed packs and system directories for this platform.
    #[must_use]
    pub const fn candidate_filenames(self) -> &'static [&'static str] {
        #[cfg(target_os = "windows")]
        {
            match self {
                Self::Libmpv => &["libmpv-2.dll", "mpv-2.dll", "mpv-1.dll", "libmpv.dll"],
                Self::YtDlp => &["yt-dlp.exe", "yt-dlp_x86.exe"],
                Self::Ffmpeg => &["ffmpeg.exe"],
                Self::BgutilPot => &[
                    "bgutil-pot.exe",
                    "bgutil-ytdlp-pot-provider.exe",
                    "rustypipe-botguard.exe",
                ],
            }
        }
        #[cfg(target_os = "macos")]
        {
            match self {
                Self::Libmpv => &["libmpv.2.dylib", "libmpv.dylib"],
                Self::YtDlp => &["yt-dlp"],
                Self::Ffmpeg => &["ffmpeg"],
                Self::BgutilPot => &[
                    "bgutil-pot",
                    "bgutil-ytdlp-pot-provider",
                    "rustypipe-botguard",
                ],
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            match self {
                Self::Libmpv => &["libmpv.so.2", "libmpv.so"],
                Self::YtDlp => &["yt-dlp"],
                Self::Ffmpeg => &["ffmpeg"],
                Self::BgutilPot => &[
                    "bgutil-pot",
                    "bgutil-ytdlp-pot-provider",
                    "rustypipe-botguard",
                ],
            }
        }
    }
}

/// Descriptor for a single downloadable, Ed25519-signed optional runtime pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    /// Stable pack identifier.
    pub id: PackId,
    /// Functional runtime category.
    pub kind: PackKind,
    /// Semantic version of the packaged runtime.
    pub version: String,
    /// Target platform triple (for example `x86_64-pc-windows-msvc`).
    pub target: String,
    /// HTTPS download URL for the archive.
    pub download_url: String,
    /// Expected lowercase hex SHA-256 digest of the archive bytes.
    pub sha256_hex: String,
    /// Expected compressed archive size in bytes.
    pub size_bytes: u64,
    /// Base64-encoded Ed25519 signature over [`canonical_manifest_payload`].
    pub signature_b64: String,
    /// Optional relative binary paths advertised by the pack.
    #[serde(default)]
    pub binaries: Vec<String>,
    /// Optional minimum compatible Ecclesia Tube version.
    #[serde(default)]
    pub min_app_version: Option<String>,
}

/// Collection of signed pack manifests published in a release index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCatalog {
    /// Schema version of the catalog document (currently `1`).
    pub schema_version: u32,
    /// Available signed pack manifests.
    pub packs: Vec<PackManifest>,
}

/// Returns the compile-time target platform triple for the current host build.
#[must_use]
pub const fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "aarch64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

/// Serializes the canonical byte payload covered by a [`PackManifest`] Ed25519 signature.
///
/// Every security-relevant field (`id`, `kind`, `version`, `target`, `download_url`,
/// `sha256_hex`, `size_bytes`, `binaries`, and `min_app_version`) is bound in a fixed order
/// under a versioned domain prefix so signatures cannot be replayed across fields or versions.
#[must_use]
pub fn canonical_manifest_payload(manifest: &PackManifest) -> Vec<u8> {
    let kind_str = match manifest.kind {
        PackKind::LibmpvRuntime => "libmpv-runtime",
        PackKind::ExtractorAndDownloads => "extractor-and-downloads",
        PackKind::OfflineTranscription => "offline-transcription",
        PackKind::ExtraFonts => "extra-fonts",
    };
    let mut out = String::with_capacity(256);
    out.push_str(MANIFEST_DOMAIN_PREFIX);
    out.push('\n');
    push_field(&mut out, "id", manifest.id.as_str());
    push_field(&mut out, "kind", kind_str);
    push_field(&mut out, "version", manifest.version.trim());
    push_field(&mut out, "target", manifest.target.trim());
    push_field(&mut out, "download_url", manifest.download_url.trim());
    push_field(
        &mut out,
        "sha256_hex",
        &manifest.sha256_hex.trim().to_ascii_lowercase(),
    );
    push_field(&mut out, "size_bytes", &manifest.size_bytes.to_string());
    if !manifest.binaries.is_empty() {
        let joined = manifest.binaries.join(",");
        push_field(&mut out, "binaries", &joined);
    }
    if let Some(min_ver) = manifest.min_app_version.as_deref() {
        push_field(&mut out, "min_app_version", min_ver.trim());
    }
    out.into_bytes()
}

fn push_field(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push('=');
    out.push_str(value);
    out.push('\n');
}

/// Validates structural invariants of a [`PackManifest`] before signature verification.
///
/// # Errors
/// Returns [`PackError::Install`] if required fields are empty, contain control characters,
/// declare a zero byte length, or carry a malformed SHA-256 hex digest.
pub fn validate_manifest_fields(manifest: &PackManifest) -> Result<(), PackError> {
    if manifest.version.trim().is_empty() || contains_control(&manifest.version) {
        return Err(PackError::Install("manifest version is invalid".to_owned()));
    }
    if manifest.target.trim().is_empty() || contains_control(&manifest.target) {
        return Err(PackError::Install("manifest target is invalid".to_owned()));
    }
    if manifest.download_url.trim().is_empty() || contains_control(&manifest.download_url) {
        return Err(PackError::Install(
            "manifest download_url is invalid".to_owned(),
        ));
    }
    let hex = manifest.sha256_hex.trim();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PackError::Install(
            "manifest sha256_hex must be exactly 64 hex characters".to_owned(),
        ));
    }
    if manifest.size_bytes == 0 {
        return Err(PackError::Install(
            "manifest size_bytes must be greater than zero".to_owned(),
        ));
    }
    for bin in &manifest.binaries {
        if bin.trim().is_empty() || contains_control(bin) || bin.contains(',') {
            return Err(PackError::Install(
                "manifest binaries list contains an invalid entry".to_owned(),
            ));
        }
    }
    if let Some(min_ver) = &manifest.min_app_version
        && (min_ver.trim().is_empty() || contains_control(min_ver))
    {
        return Err(PackError::Install(
            "manifest min_app_version is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn contains_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

/// Parses a [`PackManifest`] from canonical JSON text and validates its fields.
///
/// # Errors
/// Returns [`PackError::Install`] if JSON decoding or structural validation fails.
pub fn parse_manifest_json(json: &str) -> Result<PackManifest, PackError> {
    let manifest: PackManifest =
        serde_json::from_str(json).map_err(|err| PackError::Install(err.to_string()))?;
    validate_manifest_fields(&manifest)?;
    Ok(manifest)
}

/// Parses a [`PackCatalog`] from JSON text and validates every contained manifest.
///
/// # Errors
/// Returns [`PackError::Install`] if JSON decoding fails or any manifest is structurally invalid.
pub fn parse_catalog_json(json: &str) -> Result<PackCatalog, PackError> {
    let catalog: PackCatalog =
        serde_json::from_str(json).map_err(|err| PackError::Install(err.to_string()))?;
    if catalog.schema_version != 1 {
        return Err(PackError::Install(format!(
            "unsupported pack catalog schema version {}",
            catalog.schema_version
        )));
    }
    for manifest in &catalog.packs {
        validate_manifest_fields(manifest)?;
    }
    Ok(catalog)
}
