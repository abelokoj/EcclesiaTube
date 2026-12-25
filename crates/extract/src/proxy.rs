//! Native SOCKS5h/HTTP(S) outbound proxy configuration wired into `ureq` agents for Tor/VPN routing.

use std::time::{Duration, Instant};

use ecclesia_tube_core::{MediaError, ProxyProtocol, ProxySettings};

/// Default HTTP request timeout applied to extraction agents.
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Privacy-neutral User-Agent string sent by Ecclesia Tube HTTP agents.
pub const DEFAULT_USER_AGENT: &str = "EcclesiaTube/0.1";

/// Optional runtime proxy credentials held in memory only (never serialized to settings files).
#[derive(Clone, Default)]
pub struct ProxyCredentials {
    /// Optional password accompanying [`ProxySettings::username`].
    password: Option<String>,
}

impl std::fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyCredentials")
            .field("has_password", &self.password.is_some())
            .finish()
    }
}

impl ProxyCredentials {
    /// Creates runtime credentials with an optional password.
    #[must_use]
    pub fn new(password: Option<String>) -> Self {
        Self { password }
    }

    /// Returns the optional runtime password.
    #[must_use]
    pub fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }
}

/// Validates outbound [`ProxySettings`] before building a network transport.
///
/// # Errors
/// Returns [`MediaError::BackendUnavailable`] if the proxy is enabled with an empty host or port 0.
pub fn validate_proxy_settings(settings: &ProxySettings) -> Result<(), MediaError> {
    if !settings.enabled {
        return Ok(());
    }
    let host = settings.host.trim();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(MediaError::BackendUnavailable(
            "proxy host must be a non-empty hostname or IP address".to_owned(),
        ));
    }
    if settings.port == 0 {
        return Err(MediaError::BackendUnavailable(
            "proxy port must be in 1..=65535".to_owned(),
        ));
    }
    Ok(())
}

/// Formats `settings` as a proxy URI (`socks5h://host:port`, `http://...`, or `https://...`)
/// suitable for passing to sidecar tools such as `yt-dlp --proxy`.
///
/// Returns `None` when `settings.enabled` is `false`.
#[must_use]
pub fn format_proxy_uri(
    settings: &ProxySettings,
    credentials: Option<&ProxyCredentials>,
) -> Option<String> {
    if !settings.enabled {
        return None;
    }
    let scheme = match settings.protocol {
        ProxyProtocol::Socks5h => "socks5h",
        ProxyProtocol::Http => "http",
        ProxyProtocol::Https => "https",
    };
    let host = settings.host.trim();
    let port = settings.port;
    let auth = match settings.username.as_deref().map(str::trim) {
        Some(user) if !user.is_empty() => {
            let pass = credentials
                .and_then(ProxyCredentials::password)
                .or(settings.password.as_deref());
            match pass {
                Some(pass) if !pass.is_empty() => format!("{user}:{pass}@"),
                _ => format!("{user}@"),
            }
        }
        _ => String::new(),
    };
    Some(format!("{scheme}://{auth}{host}:{port}"))
}

/// Builds a `ureq::Proxy` from [`ProxySettings`] when enabled.
///
/// Uses remote DNS resolution (`resolve_target(false)`) for `Socks5h` so Tor exit routing never
/// leaks DNS queries locally.
///
/// # Errors
/// Returns [`MediaError::BackendUnavailable`] if proxy settings are invalid.
pub fn build_ureq_proxy(
    settings: &ProxySettings,
    credentials: Option<&ProxyCredentials>,
) -> Result<Option<ureq::Proxy>, MediaError> {
    if !settings.enabled {
        return Ok(None);
    }
    validate_proxy_settings(settings)?;

    let proto = match settings.protocol {
        ProxyProtocol::Socks5h => ureq::ProxyProtocol::Socks5h,
        ProxyProtocol::Http => ureq::ProxyProtocol::Http,
        ProxyProtocol::Https => ureq::ProxyProtocol::Https,
    };

    let mut builder = ureq::Proxy::builder(proto)
        .host(settings.host.trim())
        .port(settings.port);

    if settings.protocol == ProxyProtocol::Socks5h {
        builder = builder.resolve_target(false);
    }

    if let Some(user) = settings.username.as_deref().map(str::trim)
        && !user.is_empty()
    {
        builder = builder.username(user);
        let pass = credentials
            .and_then(ProxyCredentials::password)
            .or(settings.password.as_deref());
        if let Some(pass) = pass
            && !pass.is_empty()
        {
            builder = builder.password(pass);
        }
    }

    for host in &settings.bypass_hosts {
        let trimmed = host.trim();
        if !trimmed.is_empty() {
            builder = builder.no_proxy(trimmed);
        }
    }

    builder.build().map(Some).map_err(|err| {
        MediaError::BackendUnavailable(format!("invalid proxy configuration: {err}"))
    })
}

/// Builds a `reqwest::Proxy` from [`ProxySettings`] so `rustypipe` routes 100% of InnerTube
/// traffic through the configured `socks5h`, `http`, or `https` proxy (with remote DNS resolution
/// for `socks5h://` Tor/VPN endpoints).
///
/// # Errors
/// Returns [`MediaError::BackendUnavailable`] if proxy settings are enabled with invalid fields.
pub(crate) fn build_reqwest_proxy(
    settings: &ProxySettings,
    credentials: Option<&ProxyCredentials>,
) -> Result<Option<reqwest::Proxy>, MediaError> {
    if !settings.enabled {
        return Ok(None);
    }
    validate_proxy_settings(settings)?;

    let scheme = match settings.protocol {
        ProxyProtocol::Socks5h => "socks5h",
        ProxyProtocol::Http => "http",
        ProxyProtocol::Https => "https",
    };
    let proxy_url = format!("{scheme}://{}:{}", settings.host.trim(), settings.port);
    let mut proxy = reqwest::Proxy::all(&proxy_url).map_err(|err| {
        MediaError::BackendUnavailable(format!("invalid reqwest proxy configuration: {err}"))
    })?;

    if let Some(user) = settings.username.as_deref().map(str::trim)
        && !user.is_empty()
    {
        let pass = credentials
            .and_then(ProxyCredentials::password)
            .or(settings.password.as_deref())
            .unwrap_or("");
        proxy = proxy.basic_auth(user, pass);
    }

    let bypass_csv: String = settings
        .bypass_hosts
        .iter()
        .map(|h| h.trim())
        .filter(|h| !h.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if !bypass_csv.is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&bypass_csv));
    }

    Ok(Some(proxy))
}

/// Builds a configured [`ureq::Agent`] with optional SOCKS5h/HTTP(S) proxy, fast connect timeout,
/// and reusable keep-alive connection pooling.
///
/// # Errors
/// Returns [`MediaError::BackendUnavailable`] if `proxy` is enabled with invalid fields.
pub fn build_ureq_agent(
    proxy: Option<&ProxySettings>,
    credentials: Option<&ProxyCredentials>,
    timeout: Duration,
) -> Result<ureq::Agent, MediaError> {
    let connect_timeout = Duration::from_secs(5).min(timeout);
    let mut cfg = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(connect_timeout))
        .max_idle_connections(16)
        .max_idle_connections_per_host(6)
        .user_agent(DEFAULT_USER_AGENT);

    if let Some(settings) = proxy {
        let ureq_proxy = build_ureq_proxy(settings, credentials)?;
        cfg = cfg.proxy(ureq_proxy);
    }

    Ok(cfg.build().into())
}

/// Builds a streaming [`ureq::Agent`] tailored for long-running offline media and runtime-pack
/// downloads: disables the whole-request global timeout so multi-minute 1080p/4K transfers never
/// abort prematurely, while keeping bounded connect, response-header, and per-read stall timeouts.
///
/// # Errors
/// Returns [`MediaError::BackendUnavailable`] if `proxy` is enabled with invalid fields.
pub fn build_streaming_ureq_agent(
    proxy: Option<&ProxySettings>,
    credentials: Option<&ProxyCredentials>,
) -> Result<ureq::Agent, MediaError> {
    let mut cfg = ureq::Agent::config_builder()
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .max_idle_connections(16)
        .max_idle_connections_per_host(6)
        .user_agent(DEFAULT_USER_AGENT);

    if let Some(settings) = proxy {
        let ureq_proxy = build_ureq_proxy(settings, credentials)?;
        cfg = cfg.proxy(ureq_proxy);
    }

    Ok(cfg.build().into())
}

/// Result of probing connectivity through a configured HTTP agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyProbeResult {
    /// HTTP status code returned by the probe endpoint.
    pub status_code: u16,
    /// Round-trip latency in milliseconds.
    pub latency_ms: u64,
}

/// Probes connectivity through `agent` by issuing an HTTP GET request to `probe_url`.
///
/// # Errors
/// Returns [`MediaError::Network`] if the proxy or target endpoint cannot be reached.
pub fn probe_agent_connectivity(
    agent: &ureq::Agent,
    probe_url: &str,
) -> Result<ProxyProbeResult, MediaError> {
    let started = Instant::now();
    let response = agent
        .get(probe_url)
        .call()
        .map_err(|err| MediaError::Network(format!("proxy connectivity check failed: {err}")))?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(ProxyProbeResult {
        status_code: response.status().as_u16(),
        latency_ms,
    })
}
