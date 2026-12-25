//! Unified [`ExtractionRouter`] implementing [`MediaSource`] with automatic fallback chain
//! across pure-Rust `rustypipe`, conditional ETag RSS, managed sidecar (`yt-dlp`), and optional
//! self-hosted proxy instances.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    ChannelDetails, ChannelId, Comment, CommunityPost, FeedItem, FeedKind, HeatmapBucket,
    MediaError, MediaPlatformKind, MediaSource, PlaylistEntry, PlaylistId, PlaylistSummary,
    ProxyInstanceProtocol, ProxySettings, SearchFilters, SearchResults, StreamManifest,
    VideoDetails, VideoId, VideoSummary,
};
use ecclesia_tube_packs::{BinarySearchPolicy, PackManager};
use serde::{Deserialize, Serialize};

use crate::ExtractError;
use crate::cache::TtlCache;
use crate::innertube_extra::{
    ChannelAboutDetails, ChannelExtendedTab, ChannelHomeData, ChannelPlaylistsPage,
    ChannelPostsPage, ChannelVideosPage, ExploreCategory, LiveChatMode, LiveChatPage,
    RemotePlaylistPage,
};
use crate::multi_platform::{
    UniversalMediaResult, extract_universal_media, extract_youtube_video_id,
};
use crate::piped_client::PipedInstanceClient;
use crate::proxy::{DEFAULT_HTTP_TIMEOUT, ProxyCredentials, build_ureq_agent, format_proxy_uri};
use crate::proxy_instance::{InstanceHealth, ProxyInstanceClient, build_proxy_search_path};
use crate::rss::{
    ConditionalRssResult, RssBatchConfig, RssBatchProgress, RssBatchReport, RssChannelTarget,
    build_rss_feed_url, fetch_rss_conditional, parse_atom_feed, refresh_subscriptions_batched,
};
use crate::rustypipe_client::{
    RustyPipeClient, RustyPipeClientConfig, default_rustypipe_cache_dir, has_playable_streams,
};
use crate::sidecar::{SidecarExtractor, SidecarToolchain};

/// In-memory TTL for cached search result pages (2 minutes).
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(120);
/// Maximum cached search result entries.
const SEARCH_CACHE_MAX_ENTRIES: usize = 32;
/// In-memory TTL for cached video/channel/trending metadata (5 minutes).
const METADATA_CACHE_TTL: Duration = Duration::from_secs(300);
/// Maximum cached video and channel detail entries.
const METADATA_CACHE_MAX_ENTRIES: usize = 48;
/// In-memory TTL for cached stream manifests (30 minutes, bounded by upstream expiry).
const STREAM_MANIFEST_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// Maximum cached stream manifest entries.
const STREAM_MANIFEST_CACHE_MAX_ENTRIES: usize = 32;
/// Safety margin subtracted from upstream `expires_at_unix` before serving a cached stream URL.
const STREAM_EXPIRY_SAFETY_MARGIN_SECS: i64 = 60;
/// In-memory TTL for cached search autocomplete suggestions (2 minutes).
const SUGGESTIONS_CACHE_TTL: Duration = Duration::from_secs(120);
/// Maximum cached autocomplete suggestion entries.
const SUGGESTIONS_CACHE_MAX_ENTRIES: usize = 64;
/// Maximum simultaneous background hover-prefetch stream resolutions.
const MAX_CONCURRENT_PREFETCHES: usize = 2;
/// Maximum duration a click-time `resolve_streams` waits on an already in-flight hover prefetch.
const IN_FLIGHT_PREFETCH_WAIT_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug)]
enum PrefetchSlot {
    Pending,
    Done(Option<Box<StreamManifest>>),
}

type PrefetchWaiter = Arc<(Mutex<PrefetchSlot>, Condvar)>;

#[derive(Debug, Default)]
struct PrefetchCoordinator {
    active: Arc<AtomicUsize>,
    in_flight: Arc<Mutex<HashMap<String, PrefetchWaiter>>>,
}

struct PrefetchGuard {
    key: String,
    active: Arc<AtomicUsize>,
    in_flight: Arc<Mutex<HashMap<String, PrefetchWaiter>>>,
    waiter: PrefetchWaiter,
    completed: bool,
}

impl PrefetchGuard {
    fn finish(mut self, manifest: Option<StreamManifest>) {
        self.completed = true;
        self.complete_inner(manifest);
    }

    fn complete_inner(&self, manifest: Option<StreamManifest>) {
        if let Ok(mut map) = self.in_flight.lock() {
            map.remove(&self.key);
        }
        self.active.fetch_sub(1, Ordering::AcqRel);
        let (lock, cvar) = &*self.waiter;
        if let Ok(mut slot) = lock.lock() {
            *slot = PrefetchSlot::Done(manifest.map(Box::new));
            cvar.notify_all();
        }
    }
}

impl Drop for PrefetchGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.complete_inner(None);
        }
    }
}

impl PrefetchCoordinator {
    fn try_begin(&self, video_id: &str) -> Option<PrefetchGuard> {
        let acquired = self
            .active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (cur < MAX_CONCURRENT_PREFETCHES).then_some(cur + 1)
            });
        if acquired.is_err() {
            return None;
        }

        let mut map = match self.in_flight.lock() {
            Ok(guard) => guard,
            Err(_) => {
                self.active.fetch_sub(1, Ordering::AcqRel);
                return None;
            }
        };
        if map.contains_key(video_id) {
            self.active.fetch_sub(1, Ordering::AcqRel);
            return None;
        }

        let waiter: PrefetchWaiter = Arc::new((Mutex::new(PrefetchSlot::Pending), Condvar::new()));
        let key = video_id.to_owned();
        map.insert(key.clone(), Arc::clone(&waiter));
        Some(PrefetchGuard {
            key,
            active: Arc::clone(&self.active),
            in_flight: Arc::clone(&self.in_flight),
            waiter,
            completed: false,
        })
    }

    fn await_in_flight(&self, video_id: &str, timeout: Duration) -> Option<StreamManifest> {
        let waiter = self
            .in_flight
            .lock()
            .ok()
            .and_then(|map| map.get(video_id).cloned())?;
        let (lock, cvar) = &*waiter;
        let guard = lock.lock().ok()?;
        let (guard, _) = cvar
            .wait_timeout_while(guard, timeout, |slot| matches!(slot, PrefetchSlot::Pending))
            .ok()?;
        match &*guard {
            PrefetchSlot::Done(manifest) => manifest.as_deref().cloned(),
            PrefetchSlot::Pending => None,
        }
    }
}

/// Identifies which extraction strategy satisfied a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtractionSourceKind {
    /// Pure-Rust in-process `rustypipe` client.
    #[default]
    RustyPipe,
    /// Lightweight conditional ETag Atom/RSS channel feed.
    ConditionalRss,
    /// Optional signed sidecar executable (`yt-dlp`).
    ManagedSidecar,
    /// Optional user-configured self-hosted privacy proxy instance.
    SelfHostedProxy,
}

/// Strategy governing whether pure-Rust `rustypipe` is initialized inside [`ExtractionRouter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrimaryBackendMode {
    /// Use pure-Rust `rustypipe` as primary backend (standard production default).
    #[default]
    RustyPipePrimary,
    /// Prefer configured self-hosted proxy instance first, falling back to `rustypipe` / sidecar.
    ProxyInstancePrimary,
    /// Disable direct `rustypipe` queries and route exclusively through proxy instance / RSS / sidecar.
    ProxyAndSidecarOnly,
}

/// Configuration for the extraction router and fallback order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtractorConfig {
    /// Prefer conditional ETag RSS feeds when refreshing subscriptions.
    pub prefer_rss_for_feeds: bool,
    /// Allow falling back to the managed sidecar binary when primary extraction fails.
    pub allow_sidecar_fallback: bool,
    /// Path to an installed `yt-dlp` binary, if explicitly configured.
    pub sidecar_executable: Option<PathBuf>,
    /// Optional primary self-hosted proxy instance base URL (Invidious REST v1).
    pub proxy_instance_url: Option<String>,
    /// Optional primary self-hosted Piped REST API instance base URL.
    pub piped_instance_url: Option<String>,
    /// Protocol used when routing through self-hosted proxy instances (`Invidious` or `Piped`).
    pub proxy_instance_protocol: ProxyInstanceProtocol,
    /// Additional self-hosted proxy instance URLs tried in order during failover.
    pub proxy_instance_fallbacks: Vec<String>,
    /// Primary extraction backend routing preference.
    pub primary_mode: PrimaryBackendMode,
    /// Outbound SOCKS5h/HTTP(S) proxy settings applied to HTTP agents and sidecar calls.
    pub proxy: ProxySettings,
    /// Optional root directory containing installed Ed25519-signed runtime packs.
    pub packs_root: Option<PathBuf>,
    /// Binary search policy for `yt-dlp` and `bgutil-pot`.
    pub binary_policy: BinarySearchPolicy,
    /// Optional base URL override for Atom/RSS feeds (defaults to YouTube RSS endpoint).
    pub rss_base_url: Option<String>,
    /// HTTP timeout in seconds for network requests.
    pub timeout_secs: u64,
    /// Optional override directory for persistent `rustypipe` client/deobfuscator cache.
    pub rustypipe_cache_dir: Option<PathBuf>,
    /// Enable bounded in-memory TTL caching for search, details, channels, trending, and streams.
    pub enable_memory_cache: bool,
}

impl Default for ExtractorConfig {
    fn default() -> Self {
        Self {
            prefer_rss_for_feeds: true,
            allow_sidecar_fallback: true,
            sidecar_executable: None,
            proxy_instance_url: None,
            piped_instance_url: None,
            proxy_instance_protocol: ProxyInstanceProtocol::Invidious,
            proxy_instance_fallbacks: Vec::new(),
            primary_mode: PrimaryBackendMode::RustyPipePrimary,
            proxy: ProxySettings::default(),
            packs_root: None,
            binary_policy: BinarySearchPolicy::PackFirstThenSystem,
            rss_base_url: None,
            timeout_secs: DEFAULT_HTTP_TIMEOUT.as_secs(),
            rustypipe_cache_dir: None,
            enable_memory_cache: true,
        }
    }
}

/// Decoupled extraction router orchestrating pure-Rust `rustypipe` + direct unrestricted
/// InnerTube streams, conditional ETag RSS, managed `yt-dlp` sidecar fallback, and optional
/// self-hosted Invidious or Piped proxy instances.
#[derive(Debug)]
pub struct ExtractionRouter {
    config: ExtractorConfig,
    rustypipe: Option<RustyPipeClient>,
    sidecar: SidecarExtractor,
    proxy_instances: ProxyInstanceClient,
    piped_instances: PipedInstanceClient,
    http_agent: ureq::Agent,
    last_source: Mutex<Option<ExtractionSourceKind>>,
    search_cache: TtlCache<String, SearchResults>,
    video_details_cache: TtlCache<String, VideoDetails>,
    stream_manifest_cache: Arc<TtlCache<String, StreamManifest>>,
    channel_details_cache: TtlCache<String, ChannelDetails>,
    trending_cache: TtlCache<String, Vec<VideoSummary>>,
    suggestions_cache: TtlCache<String, Vec<String>>,
    prefetch: PrefetchCoordinator,
}

impl ExtractionRouter {
    /// Constructs an [`ExtractionRouter`] from `config` and optional in-memory proxy credentials.
    ///
    /// # Errors
    /// Returns [`ExtractError`] if proxy validation or primary client construction fails.
    pub fn new(
        config: ExtractorConfig,
        proxy_credentials: Option<&ProxyCredentials>,
    ) -> Result<Self, ExtractError> {
        let timeout = Duration::from_secs(config.timeout_secs.max(1));
        let http_agent = build_ureq_agent(Some(&config.proxy), proxy_credentials, timeout)?;

        let packs_root = config
            .packs_root
            .clone()
            .unwrap_or_else(PackManager::default_packs_dir);
        let toolchain = SidecarToolchain::discover(
            config.sidecar_executable.as_deref(),
            &packs_root,
            config.binary_policy,
        );
        let proxy_uri = format_proxy_uri(&config.proxy, proxy_credentials);
        let sidecar = SidecarExtractor::new(toolchain.clone(), proxy_uri);

        let mut invidious_urls = Vec::new();
        if let Some(ref primary) = config.proxy_instance_url
            && !primary.trim().is_empty()
        {
            invidious_urls.push(primary.clone());
        }
        invidious_urls.extend(config.proxy_instance_fallbacks.iter().cloned());
        let proxy_instances = ProxyInstanceClient::new(invidious_urls, http_agent.clone());

        let mut piped_urls = Vec::new();
        if let Some(ref primary) = config.piped_instance_url
            && !primary.trim().is_empty()
        {
            piped_urls.push(primary.clone());
        }
        if config.proxy_instance_protocol == ProxyInstanceProtocol::Piped
            && piped_urls.is_empty()
            && let Some(ref primary) = config.proxy_instance_url
            && !primary.trim().is_empty()
        {
            piped_urls.push(primary.clone());
        }
        piped_urls.extend(config.proxy_instance_fallbacks.iter().cloned());
        let piped_instances = PipedInstanceClient::new(piped_urls, http_agent.clone());

        let rustypipe = match config.primary_mode {
            PrimaryBackendMode::ProxyAndSidecarOnly => None,
            PrimaryBackendMode::RustyPipePrimary | PrimaryBackendMode::ProxyInstancePrimary => {
                let cache_dir = config
                    .rustypipe_cache_dir
                    .clone()
                    .unwrap_or_else(default_rustypipe_cache_dir);
                let rp_cfg = RustyPipeClientConfig {
                    cache_dir: Some(cache_dir),
                    botguard_bin: toolchain.bgutil_pot_path,
                    timeout: Some(timeout),
                    proxy: Some(config.proxy.clone()),
                    proxy_password: proxy_credentials
                        .and_then(ProxyCredentials::password)
                        .map(str::to_owned),
                };
                match RustyPipeClient::new_with_http_agent(&rp_cfg, http_agent.clone()) {
                    Ok(client) => Some(client),
                    Err(err) => {
                        log::warn!("rustypipe initialization deferred to fallbacks: {err}");
                        None
                    }
                }
            }
        };

        Ok(Self {
            config,
            rustypipe,
            sidecar,
            proxy_instances,
            piped_instances,
            http_agent,
            last_source: Mutex::new(None),
            search_cache: TtlCache::new(SEARCH_CACHE_TTL, SEARCH_CACHE_MAX_ENTRIES),
            video_details_cache: TtlCache::new(METADATA_CACHE_TTL, METADATA_CACHE_MAX_ENTRIES),
            stream_manifest_cache: Arc::new(TtlCache::new(
                STREAM_MANIFEST_CACHE_TTL,
                STREAM_MANIFEST_CACHE_MAX_ENTRIES,
            )),
            channel_details_cache: TtlCache::new(METADATA_CACHE_TTL, METADATA_CACHE_MAX_ENTRIES),
            trending_cache: TtlCache::new(METADATA_CACHE_TTL, 24),
            suggestions_cache: TtlCache::new(SUGGESTIONS_CACHE_TTL, SUGGESTIONS_CACHE_MAX_ENTRIES),
            prefetch: PrefetchCoordinator::default(),
        })
    }

    /// Clears all in-memory extraction TTL caches (search, video details, streams, channels,
    /// trending, and autocomplete suggestions).
    pub fn clear_caches(&self) {
        self.search_cache.clear();
        self.video_details_cache.clear();
        self.stream_manifest_cache.clear();
        self.channel_details_cache.clear();
        self.trending_cache.clear();
        self.suggestions_cache.clear();
    }

    /// Pre-warms the primary extractor (`rustypipe` visitor data and HTTP/2 TLS pool) in the
    /// background without blocking the caller thread.
    pub fn warmup(&self) {
        if let Some(ref rp) = self.rustypipe {
            rp.warmup();
        }
    }

    /// Returns `true` if a fresh, playable [`StreamManifest`] for `video_id` is already cached in
    /// RAM for instant 0 ms playback startup.
    #[must_use]
    pub fn is_stream_cached(&self, video_id: &VideoId) -> bool {
        self.config.enable_memory_cache
            && self
                .stream_manifest_cache
                .get_if(video_id.as_str(), is_manifest_fresh)
                .is_some()
    }

    /// Schedules a non-blocking, bounded background stream resolution for `video_id` so hovering a
    /// video card warms `stream_manifest_cache` before the user clicks.
    ///
    /// Returns immediately when caching is disabled, `video_id` is already cached, already
    /// in-flight, or the concurrency cap (`2`) is currently full.
    pub fn prefetch_streams(&self, video_id: &VideoId) {
        if !self.config.enable_memory_cache || self.is_stream_cached(video_id) {
            return;
        }
        let Some(guard) = self.prefetch.try_begin(video_id.as_str()) else {
            return;
        };

        let cache = Arc::clone(&self.stream_manifest_cache);
        let vid = video_id.clone();

        let use_proxy_first = self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance();

        if !use_proxy_first && let Some(ref rp) = self.rustypipe {
            rp.spawn_resolve_streams(vid.clone(), move |manifest_opt| {
                let fresh = manifest_opt.filter(is_manifest_fresh);
                if let Some(ref manifest) = fresh {
                    cache.insert(vid.as_str().to_owned(), manifest.clone());
                }
                guard.finish(fresh);
            });
            return;
        }

        if self.has_active_proxy_instance() {
            let use_piped = self.config.proxy_instance_protocol == ProxyInstanceProtocol::Piped
                && self.piped_instances.is_configured();
            let invidious_pool = self.proxy_instances.clone_pool();
            let piped_pool = self.piped_instances.clone_pool();
            let spawn_res = std::thread::Builder::new()
                .name("ecclesiatube-prefetch".to_owned())
                .spawn(move || {
                    let res = if use_piped {
                        piped_pool.resolve_streams(&vid)
                    } else {
                        invidious_pool.resolve_streams(&vid)
                    };
                    let fresh = res.ok().filter(is_manifest_fresh);
                    if let Some(ref manifest) = fresh {
                        cache.insert(vid.as_str().to_owned(), manifest.clone());
                    }
                    guard.finish(fresh);
                });
            if spawn_res.is_err() {
                log::debug!("unable to spawn background stream prefetch thread");
            }
        }
    }

    /// Returns the active [`ExtractorConfig`].
    #[must_use]
    pub fn config(&self) -> &ExtractorConfig {
        &self.config
    }

    /// Returns which extraction strategy satisfied the most recent call.
    #[must_use]
    pub fn last_source(&self) -> Option<ExtractionSourceKind> {
        self.last_source.lock().ok().and_then(|g| *g)
    }

    /// Returns the configured [`SidecarExtractor`].
    #[must_use]
    pub fn sidecar(&self) -> &SidecarExtractor {
        &self.sidecar
    }

    /// Returns the configured Invidious [`ProxyInstanceClient`].
    #[must_use]
    pub fn proxy_instances(&self) -> &ProxyInstanceClient {
        &self.proxy_instances
    }

    /// Returns the configured Piped [`PipedInstanceClient`].
    #[must_use]
    pub fn piped_instances(&self) -> &PipedInstanceClient {
        &self.piped_instances
    }

    /// Probes all configured self-hosted proxy instances for the active protocol
    /// (`Invidious` or `Piped`) and ranks healthy instances fastest-first.
    #[must_use]
    pub fn probe_proxy_instances(&self) -> Vec<InstanceHealth> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.probe_and_rank_instances(),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.probe_and_rank_instances(),
        }
    }

    /// Refreshes a batch of subscribed channels via parallel conditional HTTP ETag/Last-Modified RSS.
    pub fn refresh_subscriptions_rss(
        &self,
        targets: &[RssChannelTarget],
        mut batch_config: RssBatchConfig,
        on_progress: Option<&mut dyn FnMut(RssBatchProgress)>,
    ) -> RssBatchReport {
        if let Some(ref custom_base) = self.config.rss_base_url {
            batch_config.base_url = custom_base.clone();
        }
        let report =
            refresh_subscriptions_batched(&self.http_agent, targets, &batch_config, on_progress);
        self.record_source(ExtractionSourceKind::ConditionalRss);
        report
    }

    /// Fetches regional Explore discovery videos for `category` and `region` (`popular = true`
    /// orders by highest view count; `popular = false` interleaves regional trending hubs).
    ///
    /// # Errors
    /// Returns [`MediaError`] if all configured discovery backends fail.
    pub fn fetch_explore(
        &self,
        category: ExploreCategory,
        region: Option<&str>,
        popular: bool,
    ) -> Result<Vec<VideoSummary>, MediaError> {
        let reg_key = region
            .map(|r| r.trim().to_ascii_uppercase())
            .unwrap_or_default();
        let cache_key = format!(
            "{}:{reg_key}:{}",
            category.label(),
            if popular { "pop" } else { "trend" }
        );
        if self.config.enable_memory_cache
            && let Some(cached) = self.trending_cache.get(&cache_key)
        {
            return Ok(cached);
        }

        let mut last_err = None;
        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
            && category == ExploreCategory::All
        {
            let proxy_res = if popular {
                self.proxy_fetch_popular()
            } else {
                self.proxy_fetch_trending(region)
            };
            match proxy_res {
                Ok(items) if !items.is_empty() => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    if self.config.enable_memory_cache {
                        self.trending_cache.insert(cache_key, items.clone());
                    }
                    return Ok(items);
                }
                Ok(_) => {}
                Err(err) => last_err = Some(err),
            }
        }
        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_explore(category, region, popular) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    if self.config.enable_memory_cache && !items.is_empty() {
                        self.trending_cache.insert(cache_key, items.clone());
                    }
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }
        if self.has_active_proxy_instance() {
            let proxy_res = if popular {
                self.proxy_fetch_popular()
            } else {
                self.proxy_fetch_trending(region)
            };
            match proxy_res {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    if self.config.enable_memory_cache && !items.is_empty() {
                        self.trending_cache.insert(cache_key, items.clone());
                    }
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no regional discovery backend available".to_owned())
        }))
    }

    /// Fetches trending discovery videos across the configured regional backend chain.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all configured discovery backends fail.
    pub fn fetch_trending(&self, region: Option<&str>) -> Result<Vec<VideoSummary>, MediaError> {
        self.fetch_explore(ExploreCategory::All, region, false)
    }

    /// Fetches popular discovery videos from a configured self-hosted proxy or live regional hubs.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all configured discovery backends fail.
    pub fn fetch_popular(&self) -> Result<Vec<VideoSummary>, MediaError> {
        if self.has_active_proxy_instance()
            && let Ok(items) = self.proxy_fetch_popular()
            && !items.is_empty()
        {
            self.record_source(ExtractionSourceKind::SelfHostedProxy);
            return Ok(items);
        }
        self.fetch_explore(ExploreCategory::All, None, true)
    }

    /// Extracts metadata, playable streams, and optional podcast episodes from any supported URL
    /// across YouTube, PeerTube, Internet Archive, Vimeo, Dailymotion, Odysee, Podcast RSS/Atom
    /// feeds, direct media URLs, and optional sidecar-backed platforms.
    ///
    /// # Errors
    /// Returns [`ExtractError`] if the URL is invalid, unsupported, or extraction fails.
    pub fn extract_universal_url(
        &self,
        raw_url: &str,
    ) -> Result<UniversalMediaResult, ExtractError> {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            return Err(ExtractError::Media(MediaError::Unavailable(
                "media URL must not be empty".to_owned(),
            )));
        }

        if MediaPlatformKind::detect_from_input(trimmed) == Some(MediaPlatformKind::YouTube) {
            let video_id = extract_youtube_video_id(trimmed).ok_or_else(|| {
                ExtractError::Media(MediaError::Unavailable(format!(
                    "could not extract a YouTube video ID from `{trimmed}`"
                )))
            })?;
            let (details, manifest) = self
                .fetch_video_bundle(&video_id)
                .map_err(ExtractError::Media)?;
            return Ok(UniversalMediaResult {
                platform: MediaPlatformKind::YouTube,
                details,
                manifest,
                episodes: Vec::new(),
            });
        }

        let sidecar = self.config.allow_sidecar_fallback.then_some(&self.sidecar);
        extract_universal_media(&self.http_agent, trimmed, sidecar)
    }

    /// Fetches both [`VideoDetails`] and [`StreamManifest`] for `video_id` in one coordinated call
    /// with automatic multi-backend fallback so Watch loads metadata, duration, chapters, related
    /// recommendations, captions, and playable streams together.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all configured extraction backends fail.
    pub fn fetch_video_bundle(
        &self,
        video_id: &VideoId,
    ) -> Result<(VideoDetails, StreamManifest), MediaError> {
        if self.config.enable_memory_cache
            && let Some(details) = self.video_details_cache.get(video_id.as_str())
            && let Some(manifest) = self
                .stream_manifest_cache
                .get_if(video_id.as_str(), is_manifest_fresh)
        {
            return Ok((details, manifest));
        }

        let res = self.fetch_video_bundle_uncached(video_id)?;
        if self.config.enable_memory_cache {
            self.video_details_cache
                .insert(video_id.as_str().to_owned(), res.0.clone());
            if is_manifest_fresh(&res.1) {
                self.stream_manifest_cache
                    .insert(video_id.as_str().to_owned(), res.1.clone());
            }
        }
        Ok(res)
    }

    fn fetch_video_bundle_uncached(
        &self,
        video_id: &VideoId,
    ) -> Result<(VideoDetails, StreamManifest), MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match (
                self.proxy_fetch_video_details(video_id),
                self.proxy_resolve_streams(video_id),
            ) {
                (Ok(details), Ok(manifest)) if has_playable_streams(&manifest) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok((details, manifest));
                }
                (Err(err), _) | (_, Err(err)) if !should_fallback(&err) => return Err(err),
                (Err(err), _) | (_, Err(err)) => last_err = Some(err),
                _ => {}
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_video_bundle(video_id) {
                Ok((mut details, mut manifest)) => {
                    if !has_playable_streams(&manifest)
                        && self.config.allow_sidecar_fallback
                        && self.sidecar.is_available()
                        && let Ok((sidecar_details, sidecar_manifest)) =
                            self.sidecar.extract_video(video_id)
                        && has_playable_streams(&sidecar_manifest)
                    {
                        if details.summary.duration_secs.is_none() {
                            details.summary.duration_secs = sidecar_details.summary.duration_secs;
                        }
                        if details.chapters.is_empty() && !sidecar_details.chapters.is_empty() {
                            details.chapters = sidecar_details.chapters;
                        }
                        manifest = sidecar_manifest;
                        self.record_source(ExtractionSourceKind::ManagedSidecar);
                        return Ok((details, manifest));
                    }
                    if !has_playable_streams(&manifest)
                        && self.has_active_proxy_instance()
                        && let Ok(proxy_manifest) = self.proxy_resolve_streams(video_id)
                        && has_playable_streams(&proxy_manifest)
                    {
                        manifest = proxy_manifest;
                        self.record_source(ExtractionSourceKind::SelfHostedProxy);
                        return Ok((details, manifest));
                    }
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok((details, manifest));
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.allow_sidecar_fallback && self.sidecar.is_available() {
            match self.sidecar.extract_video(video_id) {
                Ok((details, manifest)) => {
                    self.record_source(ExtractionSourceKind::ManagedSidecar);
                    return Ok((details, manifest));
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match (
                self.proxy_fetch_video_details(video_id),
                self.proxy_resolve_streams(video_id),
            ) {
                (Ok(details), Ok(manifest)) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok((details, manifest));
                }
                (Err(err), _) | (_, Err(err)) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no video bundle extractor available".to_owned())
        }))
    }

    /// Fetches live search query autocomplete suggestions using the 2-minute bounded TTL cache
    /// when `rustypipe` is enabled.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no suggestion backend is available or the request fails.
    pub fn search_suggestions(&self, query: &str) -> Result<Vec<String>, MediaError> {
        self.search_suggestions_cached(query)
    }

    /// Fetches search autocomplete suggestions backed by a 2-minute, 64-entry in-memory TTL cache.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no suggestion backend is available or the request fails.
    pub fn search_suggestions_cached(&self, query: &str) -> Result<Vec<String>, MediaError> {
        let normalized = query.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(Vec::new());
        }
        if self.config.enable_memory_cache
            && let Some(cached) = self.suggestions_cache.get(&normalized)
        {
            return Ok(cached);
        }
        if let Some(ref rp) = self.rustypipe {
            let items = rp.search_suggestions(query.trim())?;
            if self.config.enable_memory_cache {
                self.suggestions_cache.insert(normalized, items.clone());
            }
            return Ok(items);
        }
        if self.config.proxy_instance_protocol == ProxyInstanceProtocol::Piped
            && self.piped_instances.is_configured()
        {
            let items = self.piped_instances.search_suggestions(query.trim())?;
            if self.config.enable_memory_cache {
                self.suggestions_cache.insert(normalized, items.clone());
            }
            return Ok(items);
        }
        Err(MediaError::BackendUnavailable(
            "search suggestions require rustypipe or Piped backend".to_owned(),
        ))
    }

    /// Fetches public playlists created by `channel_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_playlists(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<PlaylistSummary>, MediaError> {
        Ok(self.fetch_channel_playlists_page(channel_id, None)?.items)
    }

    /// Fetches one paginated page of public playlists created by `channel_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_playlists_page(
        &self,
        channel_id: &ChannelId,
        continuation: Option<&str>,
    ) -> Result<ChannelPlaylistsPage, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let page = rp.fetch_channel_playlists_page(channel_id, continuation)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(page);
        }
        Err(MediaError::BackendUnavailable(
            "channel playlists require rustypipe backend".to_owned(),
        ))
    }

    /// Fetches featured videos, shorts, and playlists from `channel_id`'s Home tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_home(
        &self,
        channel_id: &ChannelId,
        channel_name_hint: Option<&str>,
    ) -> Result<ChannelHomeData, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let home = rp.fetch_channel_home(channel_id, channel_name_hint)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(home);
        }
        Err(MediaError::BackendUnavailable(
            "channel home requires rustypipe backend".to_owned(),
        ))
    }

    /// Fetches one paginated page of a channel's `Videos`, `Shorts`, or `Live` tab with
    /// continuation support (bypassing the 15-item Atom RSS cap).
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_tab_page(
        &self,
        channel_id: &ChannelId,
        channel_name_hint: Option<&str>,
        kind: FeedKind,
        continuation: Option<&str>,
    ) -> Result<ChannelVideosPage, MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && continuation.is_none()
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(ChannelVideosPage {
                        items,
                        continuation: None,
                    });
                }
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_channel_tab_page(channel_id, channel_name_hint, kind, continuation) {
                Ok(page) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(page);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if continuation.is_none() && self.config.prefer_rss_for_feeds && kind != FeedKind::Posts {
            match self.try_rss_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::ConditionalRss);
                    return Ok(ChannelVideosPage {
                        items,
                        continuation: None,
                    });
                }
                Err(err) => last_err = Some(err),
            }
        }

        if continuation.is_none()
            && self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(ChannelVideosPage {
                        items,
                        continuation: None,
                    });
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no channel tab backend available".to_owned())
        }))
    }

    /// Fetches one paginated page of a remote public playlist (`VL<playlistId>`).
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_playlist_page(
        &self,
        playlist_id: &PlaylistId,
        continuation: Option<&str>,
        start_index: usize,
    ) -> Result<RemotePlaylistPage, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let page = rp.fetch_playlist_page(playlist_id, continuation, start_index)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(page);
        }
        if continuation.is_none() {
            let (summary, entries) = self.fetch_playlist(playlist_id)?;
            return Ok(RemotePlaylistPage {
                summary,
                entries,
                continuation: None,
            });
        }
        Err(MediaError::BackendUnavailable(
            "playlist pagination requires rustypipe backend".to_owned(),
        ))
    }

    /// Searches uploads within `channel_id` for `query`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn search_channel(
        &self,
        channel_id: &ChannelId,
        query: &str,
    ) -> Result<Vec<VideoSummary>, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let items = rp.search_channel(channel_id, query)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(items);
        }
        Err(MediaError::BackendUnavailable(
            "channel search requires rustypipe backend".to_owned(),
        ))
    }

    /// Fetches nested reply comments using the reply continuation token.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_comment_replies(
        &self,
        reply_continuation: &str,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let res = rp.fetch_comment_replies(reply_continuation)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(res);
        }
        Err(MediaError::BackendUnavailable(
            "comment replies require rustypipe backend".to_owned(),
        ))
    }

    /// Fetches live chat messages or archived VOD live-chat replay entries for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_live_chat(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
        mode_hint: LiveChatMode,
    ) -> Result<LiveChatPage, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let page = rp.fetch_live_chat(video_id, continuation, mode_hint)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(page);
        }
        Err(MediaError::BackendUnavailable(
            "live chat requires rustypipe backend".to_owned(),
        ))
    }

    /// Fetches Most-Replayed seekbar heatmap intensity buckets for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_video_heatmap(
        &self,
        video_id: &VideoId,
    ) -> Result<Vec<HeatmapBucket>, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let buckets = rp.fetch_video_heatmap(video_id)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(buckets);
        }
        Err(MediaError::BackendUnavailable(
            "video heatmap requires rustypipe backend".to_owned(),
        ))
    }

    /// Fetches public community posts from `channel_id`'s Posts/Community tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_posts(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<CommunityPost>, MediaError> {
        Ok(self.fetch_channel_posts_page(channel_id, None)?.items)
    }

    /// Fetches one paginated page of public community posts from `channel_id`'s Posts tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_posts_page(
        &self,
        channel_id: &ChannelId,
        continuation: Option<&str>,
    ) -> Result<ChannelPostsPage, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let page = rp.fetch_channel_posts_page(channel_id, continuation)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(page);
        }
        Err(MediaError::BackendUnavailable(
            "community posts require rustypipe backend".to_owned(),
        ))
    }

    /// Fetches a single community post by `post_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the post cannot be found.
    pub fn fetch_community_post(&self, post_id: &str) -> Result<CommunityPost, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let post = rp.fetch_community_post(post_id)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(post);
        }
        Err(MediaError::BackendUnavailable(
            "community post lookup requires rustypipe backend".to_owned(),
        ))
    }

    /// Fetches videos tagged with `hashtag` (with or without a leading `#`).
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_hashtag_videos(&self, hashtag: &str) -> Result<Vec<VideoSummary>, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let videos = rp.fetch_hashtag_videos(hashtag)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(videos);
        }
        Err(MediaError::BackendUnavailable(
            "hashtag feeds require rustypipe backend".to_owned(),
        ))
    }

    /// Fetches album/single collections from `channel_id`'s Releases tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_releases(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<PlaylistSummary>, MediaError> {
        Ok(self
            .fetch_channel_extended_tab_page(channel_id, ChannelExtendedTab::Releases, None)?
            .items)
    }

    /// Fetches podcast collections from `channel_id`'s Podcasts tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_podcasts(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<PlaylistSummary>, MediaError> {
        Ok(self
            .fetch_channel_extended_tab_page(channel_id, ChannelExtendedTab::Podcasts, None)?
            .items)
    }

    /// Fetches one paginated page of `Releases` or `Podcasts` collections for `channel_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_extended_tab_page(
        &self,
        channel_id: &ChannelId,
        tab: ChannelExtendedTab,
        continuation: Option<&str>,
    ) -> Result<ChannelPlaylistsPage, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let page = rp.fetch_channel_extended_tab_page(channel_id, tab, continuation)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(page);
        }
        Err(MediaError::BackendUnavailable(
            "channel extended tabs require rustypipe backend".to_owned(),
        ))
    }

    /// Fetches extended About metadata for `channel_id` (joined date, country, views, counts,
    /// and external links).
    ///
    /// # Errors
    /// Returns [`MediaError`] if no backend is available or the request fails.
    pub fn fetch_channel_about(
        &self,
        channel_id: &ChannelId,
    ) -> Result<ChannelAboutDetails, MediaError> {
        if let Some(ref rp) = self.rustypipe {
            let about = rp.fetch_channel_about(channel_id)?;
            self.record_source(ExtractionSourceKind::RustyPipe);
            return Ok(about);
        }
        Err(MediaError::BackendUnavailable(
            "channel about details require rustypipe backend".to_owned(),
        ))
    }

    fn has_active_proxy_instance(&self) -> bool {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.is_configured(),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.is_configured(),
        }
    }

    fn proxy_fetch_trending(&self, region: Option<&str>) -> Result<Vec<VideoSummary>, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.fetch_trending(region),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.fetch_trending(region),
        }
    }

    fn proxy_fetch_popular(&self) -> Result<Vec<VideoSummary>, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.fetch_popular(),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.fetch_popular(),
        }
    }

    fn proxy_fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.fetch_video_details(video_id),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.fetch_video_details(video_id),
        }
    }

    fn proxy_resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.resolve_streams(video_id),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.resolve_streams(video_id),
        }
    }

    fn proxy_fetch_channel_details(
        &self,
        channel_id: &ChannelId,
    ) -> Result<ChannelDetails, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.fetch_channel_details(channel_id),
            ProxyInstanceProtocol::Invidious => {
                self.proxy_instances.fetch_channel_details(channel_id)
            }
        }
    }

    fn proxy_fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => {
                self.piped_instances.fetch_channel_feed(channel_id, kind)
            }
            ProxyInstanceProtocol::Invidious => {
                self.proxy_instances.fetch_channel_feed(channel_id, kind)
            }
        }
    }

    fn proxy_search(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => {
                self.piped_instances.search(query, filters, continuation)
            }
            ProxyInstanceProtocol::Invidious => {
                self.proxy_instances.search(query, filters, continuation)
            }
        }
    }

    fn proxy_fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => self.piped_instances.fetch_playlist(playlist_id),
            ProxyInstanceProtocol::Invidious => self.proxy_instances.fetch_playlist(playlist_id),
        }
    }

    fn proxy_fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        match self.config.proxy_instance_protocol {
            ProxyInstanceProtocol::Piped => {
                self.piped_instances.fetch_comments(video_id, continuation)
            }
            ProxyInstanceProtocol::Invidious => {
                self.proxy_instances.fetch_comments(video_id, continuation)
            }
        }
    }

    fn record_source(&self, kind: ExtractionSourceKind) {
        if let Ok(mut guard) = self.last_source.lock() {
            *guard = Some(kind);
        }
    }

    fn try_rss_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        if kind == FeedKind::Posts {
            return Err(MediaError::BackendUnavailable(
                "rss does not provide community posts".to_owned(),
            ));
        }
        let base = self
            .config
            .rss_base_url
            .as_deref()
            .unwrap_or(crate::rss::DEFAULT_RSS_BASE_URL);
        let url = build_rss_feed_url(base, channel_id, kind);
        let outcome = fetch_rss_conditional(&self.http_agent, &url, None, None)
            .map_err(extract_err_to_media)?;
        match outcome {
            ConditionalRssResult::NotModified => Ok(Vec::new()),
            ConditionalRssResult::Updated { xml, .. } => {
                parse_atom_feed(channel_id, channel_id.as_str(), kind, &xml)
                    .map_err(extract_err_to_media)
            }
        }
    }
}

impl MediaSource for ExtractionRouter {
    fn source_name(&self) -> &'static str {
        "extraction-router"
    }

    fn fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        if self.config.enable_memory_cache
            && let Some(cached) = self.video_details_cache.get(video_id.as_str())
        {
            return Ok(cached);
        }
        let details = self.fetch_video_details_uncached(video_id)?;
        if self.config.enable_memory_cache {
            self.video_details_cache
                .insert(video_id.as_str().to_owned(), details.clone());
        }
        Ok(details)
    }

    fn resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        if self.config.enable_memory_cache {
            if let Some(cached) = self
                .stream_manifest_cache
                .get_if(video_id.as_str(), is_manifest_fresh)
            {
                return Ok(cached);
            }
            if let Some(prefetched) = self
                .prefetch
                .await_in_flight(video_id.as_str(), IN_FLIGHT_PREFETCH_WAIT_TIMEOUT)
                && is_manifest_fresh(&prefetched)
            {
                return Ok(prefetched);
            }
            if let Some(cached) = self
                .stream_manifest_cache
                .get_if(video_id.as_str(), is_manifest_fresh)
            {
                return Ok(cached);
            }
        }
        let manifest = self.resolve_streams_uncached(video_id)?;
        if self.config.enable_memory_cache && is_manifest_fresh(&manifest) {
            self.stream_manifest_cache
                .insert(video_id.as_str().to_owned(), manifest.clone());
        }
        Ok(manifest)
    }

    fn fetch_channel_details(&self, channel_id: &ChannelId) -> Result<ChannelDetails, MediaError> {
        if self.config.enable_memory_cache
            && let Some(cached) = self.channel_details_cache.get(channel_id.as_str())
        {
            return Ok(cached);
        }
        let details = self.fetch_channel_details_uncached(channel_id)?;
        if self.config.enable_memory_cache {
            self.channel_details_cache
                .insert(channel_id.as_str().to_owned(), details.clone());
        }
        Ok(details)
    }

    fn fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        let mut last_err = None;

        // Honor custom RSS endpoints or RSS-only backend mode first; otherwise prefer full
        // paginated InnerTube channel tabs over YouTube's 15-item Atom RSS feed cap.
        let use_rss_first = self.config.prefer_rss_for_feeds
            && kind != FeedKind::Posts
            && (self.config.rss_base_url.is_some()
                || self.config.primary_mode == PrimaryBackendMode::ProxyAndSidecarOnly);
        if use_rss_first {
            match self.try_rss_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::ConditionalRss);
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if !use_rss_first && self.config.prefer_rss_for_feeds && kind != FeedKind::Posts {
            match self.try_rss_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::ConditionalRss);
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_feed(channel_id, kind) {
                Ok(items) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(items);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no channel feed backend available".to_owned())
        }))
    }

    fn search(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        let cache_key = build_search_cache_key(query, filters, continuation);
        if self.config.enable_memory_cache
            && let Some(cached) = self.search_cache.get(&cache_key)
        {
            return Ok(cached);
        }
        let res = self.search_uncached(query, filters, continuation)?;
        if self.config.enable_memory_cache && !res.items.is_empty() {
            self.search_cache.insert(cache_key, res.clone());
        }
        Ok(res)
    }

    fn fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_playlist(playlist_id) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_playlist(playlist_id) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(res);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.allow_sidecar_fallback && self.sidecar.is_available() {
            match self.sidecar.extract_playlist(playlist_id) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::ManagedSidecar);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_playlist(playlist_id) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no playlist extractor available".to_owned())
        }))
    }

    fn fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_comments(video_id, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_comments(video_id, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_comments(video_id, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no comments backend available".to_owned())
        }))
    }
}

fn should_fallback(err: &MediaError) -> bool {
    !matches!(err, MediaError::NotFound(_) | MediaError::Unavailable(_))
}

fn is_manifest_fresh(manifest: &StreamManifest) -> bool {
    if !has_playable_streams(manifest) {
        return false;
    }
    let Some(expires_at) = manifest.expires_at_unix else {
        return true;
    };
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    expires_at > now_unix.saturating_add(STREAM_EXPIRY_SAFETY_MARGIN_SECS)
}

fn build_search_cache_key(
    query: &str,
    filters: &SearchFilters,
    continuation: Option<&str>,
) -> String {
    let normalized = query.trim().to_ascii_lowercase();
    let encoded = build_proxy_search_path(&normalized, filters, 1);
    let safe = u8::from(filters.family_safe_only);
    match continuation {
        Some(tok) if !tok.is_empty() => format!("{encoded}|safe={safe}|c={tok}"),
        _ => format!("{encoded}|safe={safe}"),
    }
}

impl ExtractionRouter {
    fn fetch_video_details_uncached(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_video_details(video_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(details);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_video_details(video_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(details);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.allow_sidecar_fallback && self.sidecar.is_available() {
            match self.sidecar.extract_video(video_id) {
                Ok((details, _)) => {
                    self.record_source(ExtractionSourceKind::ManagedSidecar);
                    return Ok(details);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_video_details(video_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(details);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no video details extractor available".to_owned())
        }))
    }

    fn resolve_streams_uncached(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        let mut last_err = None;
        let mut empty_candidate: Option<(ExtractionSourceKind, StreamManifest)> = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_resolve_streams(video_id) {
                Ok(manifest) if has_playable_streams(&manifest) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(manifest);
                }
                Ok(manifest) => {
                    empty_candidate = Some((ExtractionSourceKind::SelfHostedProxy, manifest));
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.resolve_streams(video_id) {
                Ok(manifest) if has_playable_streams(&manifest) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(manifest);
                }
                Ok(manifest) => {
                    if empty_candidate.is_none() {
                        empty_candidate = Some((ExtractionSourceKind::RustyPipe, manifest));
                    }
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.allow_sidecar_fallback && self.sidecar.is_available() {
            match self.sidecar.extract_video(video_id) {
                Ok((_, manifest)) if has_playable_streams(&manifest) => {
                    self.record_source(ExtractionSourceKind::ManagedSidecar);
                    return Ok(manifest);
                }
                Ok((_, manifest)) => {
                    if empty_candidate.is_none() {
                        empty_candidate = Some((ExtractionSourceKind::ManagedSidecar, manifest));
                    }
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_resolve_streams(video_id) {
                Ok(manifest) if has_playable_streams(&manifest) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(manifest);
                }
                Ok(manifest) => {
                    if empty_candidate.is_none() {
                        empty_candidate = Some((ExtractionSourceKind::SelfHostedProxy, manifest));
                    }
                }
                Err(err) => last_err = Some(err),
            }
        }

        if let Some((source, manifest)) = empty_candidate {
            self.record_source(source);
            return Ok(manifest);
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no stream resolver available".to_owned())
        }))
    }

    fn fetch_channel_details_uncached(
        &self,
        channel_id: &ChannelId,
    ) -> Result<ChannelDetails, MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_details(channel_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(details);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.fetch_channel_details(channel_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(details);
                }
                Err(err) if !should_fallback(&err) => return Err(err),
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_fetch_channel_details(channel_id) {
                Ok(details) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(details);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no channel details backend available".to_owned())
        }))
    }

    fn search_uncached(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        let mut last_err = None;

        if self.config.primary_mode == PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_search(query, filters, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if let Some(ref rp) = self.rustypipe {
            match rp.search(query, filters, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::RustyPipe);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        if self.config.primary_mode != PrimaryBackendMode::ProxyInstancePrimary
            && self.has_active_proxy_instance()
        {
            match self.proxy_search(query, filters, continuation) {
                Ok(res) => {
                    self.record_source(ExtractionSourceKind::SelfHostedProxy);
                    return Ok(res);
                }
                Err(err) => last_err = Some(err),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no search backend available".to_owned())
        }))
    }
}

fn extract_err_to_media(err: ExtractError) -> MediaError {
    match err {
        ExtractError::Media(m) => m,
        ExtractError::Xml(xml) => MediaError::Parse(xml.to_string()),
        ExtractError::RustyPipe(msg) => MediaError::Network(msg),
    }
}
