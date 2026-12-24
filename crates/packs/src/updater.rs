//! Opt-in GitHub Releases semantic-version update checker respecting proxy/Tor configuration.
//!
//! Disabled by default: callers must explicitly opt in via [`UpdateCheckPolicy::Enabled`] before
//! any outbound network request is issued.

use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use ecclesia_tube_core::{ProxyProtocol, ProxySettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::PackError;

/// Default GitHub Releases latest-release endpoint for Ecclesia Tube.
pub const DEFAULT_GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/abelokoj/EcclesiaTube/releases/latest";

/// Default timeout for opt-in release check requests.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Privacy-neutral HTTP `User-Agent` required by the GitHub REST API.
const UPDATE_CHECK_USER_AGENT: &str = "EcclesiaTube-Updater/0.1";

/// Explicit opt-in policy controlling whether update checks may perform network I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateCheckPolicy {
    /// Update checking is disabled (default); zero network requests are made.
    #[default]
    Disabled,
    /// User has explicitly opted in to checking for newer stable releases.
    Enabled,
    /// User has opted in to checking both stable releases and pre-releases.
    EnabledWithPrereleases,
}

/// Parsed semantic version (`MAJOR.MINOR.PATCH` with optional pre-release label).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    /// Major version component.
    pub major: u64,
    /// Minor version component.
    pub minor: u64,
    /// Patch version component.
    pub patch: u64,
    /// Optional pre-release identifier (for example `"beta.1"` or `"rc.2"`).
    pub prerelease: Option<String>,
}

impl SemVer {
    /// Parses a semantic version string such as `"0.2.1"`, `"v1.4.0"`, or `"1.0.0-rc.1"`.
    ///
    /// # Errors
    /// Returns [`PackError::Install`] if the version string cannot be parsed.
    pub fn parse(raw: &str) -> Result<Self, PackError> {
        parse_semver(raw)
    }

    /// Returns `true` when this version carries a pre-release label.
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.prerelease {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_semver(self, other)
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Downloadable asset metadata published on a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    /// Asset filename (for example `"EcclesiaTube-0.2.0-x86_64.msi"`).
    pub name: String,
    /// Direct HTTPS download URL.
    pub download_url: String,
    /// Asset size in bytes.
    pub size_bytes: u64,
    /// Optional content MIME type.
    pub content_type: Option<String>,
}

/// Metadata for a remote GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    /// Raw git tag name (for example `"v0.2.0"`).
    pub tag_name: String,
    /// Parsed semantic version.
    pub version: SemVer,
    /// Release display title.
    pub name: String,
    /// Release changelog notes in Markdown.
    pub notes: String,
    /// Canonical web page URL for the release.
    pub html_url: String,
    /// Publication timestamp in RFC 3339 format, if available.
    pub published_at: Option<String>,
    /// True when marked as a pre-release on GitHub.
    pub is_prerelease: bool,
    /// Published downloadable release assets.
    pub assets: Vec<ReleaseAsset>,
}

/// Result of comparing the local application version against the remote release feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckResult {
    /// Update checking is disabled by [`UpdateCheckPolicy::Disabled`]; no network call was made.
    Disabled,
    /// Current installation is up to date (equal to or newer than the latest remote release).
    UpToDate {
        /// Installed local version.
        current: SemVer,
        /// Latest remote release inspected, if one was published.
        latest: Option<ReleaseInfo>,
    },
    /// A newer release is available for download.
    UpdateAvailable {
        /// Installed local version.
        current: SemVer,
        /// Newer release metadata.
        release: ReleaseInfo,
    },
}

/// Opt-in semantic-version update checker targeting the GitHub Releases API.
#[derive(Debug, Clone)]
pub struct UpdateChecker {
    endpoint_url: String,
    policy: UpdateCheckPolicy,
    agent: ureq::Agent,
}

impl UpdateChecker {
    /// Creates an [`UpdateChecker`] using [`DEFAULT_GITHUB_RELEASES_API_URL`] and optional
    /// [`ProxySettings`] (`socks5h`, `http`, or `https`).
    ///
    /// # Errors
    /// Returns [`PackError::Network`] if proxy settings are enabled with invalid fields.
    pub fn new(
        policy: UpdateCheckPolicy,
        proxy: Option<&ProxySettings>,
    ) -> Result<Self, PackError> {
        let agent = build_updater_agent(proxy)?;
        Ok(Self {
            endpoint_url: DEFAULT_GITHUB_RELEASES_API_URL.to_owned(),
            policy,
            agent,
        })
    }

    /// Creates an [`UpdateChecker`] with an explicit endpoint URL and `ureq::Agent` (useful for
    /// custom release mirrors or loopback tests).
    #[must_use]
    pub fn with_endpoint_and_agent(
        endpoint_url: impl Into<String>,
        policy: UpdateCheckPolicy,
        agent: ureq::Agent,
    ) -> Self {
        Self {
            endpoint_url: endpoint_url.into(),
            policy,
            agent,
        }
    }

    /// Returns the configured [`UpdateCheckPolicy`].
    #[must_use]
    pub const fn policy(&self) -> UpdateCheckPolicy {
        self.policy
    }

    /// Returns the configured release API URL.
    #[must_use]
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// Checks whether a newer release exists compared to `current_version`.
    ///
    /// Immediately returns `Ok(UpdateCheckResult::Disabled)` without making any network call when
    /// [`UpdateCheckPolicy::Disabled`] is active.
    ///
    /// # Errors
    /// Returns [`PackError::Install`] if `current_version` or the remote payload is
    /// invalid, or [`PackError::Network`] on HTTP transport failure.
    pub fn check_for_update(&self, current_version: &str) -> Result<UpdateCheckResult, PackError> {
        if self.policy == UpdateCheckPolicy::Disabled {
            return Ok(UpdateCheckResult::Disabled);
        }

        let current = parse_semver(current_version)?;
        let mut resp = self
            .agent
            .get(&self.endpoint_url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", UPDATE_CHECK_USER_AGENT)
            .call()
            .map_err(|err| PackError::Network(format!("update check request failed: {err}")))?;

        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|err| PackError::Network(format!("update check body read failed: {err}")))?;

        let latest = parse_github_release_json(&body, self.policy)?;

        match latest {
            Some(release) if release.version > current => {
                Ok(UpdateCheckResult::UpdateAvailable { current, release })
            }
            other => Ok(UpdateCheckResult::UpToDate {
                current,
                latest: other,
            }),
        }
    }
}

/// Parses a semantic version string (with optional leading `v`/`V`, pre-release `-label`, and
/// ignored `+build` metadata) into [`SemVer`].
///
/// # Errors
/// Returns [`PackError::Install`] if `raw` does not begin with numeric `MAJOR.MINOR[.PATCH]`.
pub fn parse_semver(raw: &str) -> Result<SemVer, PackError> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    // Strip optional SemVer build metadata (`+...`) which does not affect precedence.
    let without_build = without_v
        .split_once('+')
        .map_or(without_v, |(head, _)| head);
    let (core, prerelease) = match without_build.split_once('-') {
        Some((c, pre)) if !pre.trim().is_empty() => (c, Some(pre.trim().to_owned())),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| PackError::Install(format!("invalid semver `{raw}`")))?;
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| PackError::Install(format!("invalid semver `{raw}`")))?;
    let patch = match parts.next() {
        Some(p) => p
            .parse::<u64>()
            .map_err(|_| PackError::Install(format!("invalid semver `{raw}`")))?,
        None => 0,
    };
    if parts.next().is_some() {
        return Err(PackError::Install(format!("invalid semver `{raw}`")));
    }

    Ok(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Compares two [`SemVer`] values according to SemVer 2.0.0 precedence rules.
#[must_use]
pub fn compare_semver(a: &SemVer, b: &SemVer) -> Ordering {
    a.major
        .cmp(&b.major)
        .then_with(|| a.minor.cmp(&b.minor))
        .then_with(|| a.patch.cmp(&b.patch))
        .then_with(|| match (&a.prerelease, &b.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(pa), Some(pb)) => compare_prerelease(pa, pb),
        })
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut iter_a = a.split('.');
    let mut iter_b = b.split('.');
    loop {
        match (iter_a.next(), iter_b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => sa.cmp(sb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Parses either a single GitHub Release JSON object (`/releases/latest`) or a JSON array of
/// releases (`/releases`) and selects the highest eligible [`ReleaseInfo`] allowed by `policy`.
///
/// # Errors
/// Returns [`PackError::Install`] if `json` is malformed or lacks required release fields.
pub fn parse_github_release_json(
    json: &str,
    policy: UpdateCheckPolicy,
) -> Result<Option<ReleaseInfo>, PackError> {
    let include_prereleases = policy == UpdateCheckPolicy::EnabledWithPrereleases;
    let root: Value = serde_json::from_str(json)
        .map_err(|err| PackError::Install(format!("invalid github release json: {err}")))?;

    if let Some(arr) = root.as_array() {
        let mut best: Option<ReleaseInfo> = None;
        for item in arr {
            let Some(info) = parse_single_release_value(item, include_prereleases)? else {
                continue;
            };
            if best.as_ref().is_none_or(|prev| info.version > prev.version) {
                best = Some(info);
            }
        }
        return Ok(best);
    }

    parse_single_release_value(&root, include_prereleases)
}

fn parse_single_release_value(
    obj: &Value,
    include_prereleases: bool,
) -> Result<Option<ReleaseInfo>, PackError> {
    if obj.get("draft").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(None);
    }
    let tag_name = obj
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PackError::Install("release json missing tag_name".to_owned()))?;
    let version = parse_semver(tag_name)?;
    let is_prerelease = obj
        .get("prerelease")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || version.is_prerelease();

    if is_prerelease && !include_prereleases {
        return Ok(None);
    }

    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(tag_name)
        .to_owned();
    let notes = obj
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let html_url = obj
        .get("html_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let published_at = obj
        .get("published_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let assets = obj
        .get("assets")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|a| {
                    let asset_name = a
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?;
                    let download_url = a
                        .get("browser_download_url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?;
                    Some(ReleaseAsset {
                        name: asset_name.to_owned(),
                        download_url: download_url.to_owned(),
                        size_bytes: a.get("size").and_then(Value::as_u64).unwrap_or(0),
                        content_type: a
                            .get("content_type")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Some(ReleaseInfo {
        tag_name: tag_name.to_owned(),
        version,
        name,
        notes,
        html_url,
        published_at,
        is_prerelease,
        assets,
    }))
}

fn build_updater_agent(proxy: Option<&ProxySettings>) -> Result<ureq::Agent, PackError> {
    let mut cfg = ureq::Agent::config_builder()
        .timeout_global(Some(UPDATE_CHECK_TIMEOUT))
        .timeout_connect(Some(Duration::from_secs(5)))
        .user_agent(UPDATE_CHECK_USER_AGENT);

    if let Some(settings) = proxy
        && settings.enabled
    {
        let host = settings.host.trim();
        if host.is_empty() || settings.port == 0 {
            return Err(PackError::Network(
                "proxy enabled with empty host or port 0".to_owned(),
            ));
        }
        let proto = match settings.protocol {
            ProxyProtocol::Socks5h => ureq::ProxyProtocol::Socks5h,
            ProxyProtocol::Http => ureq::ProxyProtocol::Http,
            ProxyProtocol::Https => ureq::ProxyProtocol::Https,
        };
        let mut pbuilder = ureq::Proxy::builder(proto).host(host).port(settings.port);
        if settings.protocol == ProxyProtocol::Socks5h {
            pbuilder = pbuilder.resolve_target(false);
        }
        if let Some(user) = settings.username.as_deref().map(str::trim)
            && !user.is_empty()
        {
            pbuilder = pbuilder.username(user);
            if let Some(pass) = settings.password.as_deref()
                && !pass.is_empty()
            {
                pbuilder = pbuilder.password(pass);
            }
        }
        for bypass in &settings.bypass_hosts {
            let trimmed = bypass.trim();
            if !trimmed.is_empty() {
                pbuilder = pbuilder.no_proxy(trimmed);
            }
        }
        let ureq_proxy = pbuilder
            .build()
            .map_err(|err| PackError::Network(format!("invalid updater proxy config: {err}")))?;
        cfg = cfg.proxy(Some(ureq_proxy));
    }

    Ok(cfg.build().into())
}
