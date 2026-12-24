//! Privacy-preserving community enrichment clients (SponsorBlock k-anonymity hash prefix,
//! DeArrow titles and thumbnails, opt-in dislike statistics, 3-tier chapters, storyboard
//! sprite-sheet frame coordinates, and timed-text/WebVTT transcripts).

mod cache;
pub mod chapters;
pub mod dearrow;
pub mod dislikes;
pub mod sponsorblock;
pub mod storyboard;
pub mod transcript;

use std::sync::OnceLock;
use std::time::Duration;

use ecclesia_tube_core::{
    DeArrowBranding, DislikeStats, EnrichmentSettings, EnrichmentSource, MediaError, ProxyProtocol,
    ProxySettings, SponsorCategory, SponsorSegment, SponsorVoteKind, TranscriptCue, VideoId,
};
use thiserror::Error;

use crate::cache::TtlCache;

pub use chapters::{
    ChapterSourceKind, ResolvedChapters, active_chapter_index, extract_description_chapters,
    next_chapter_start, previous_chapter_start, resolve_chapters,
};
pub use dearrow::{
    DEFAULT_DEARROW_API_BASE_URL, DEFAULT_DEARROW_THUMB_BASE_URL, DeArrowClient,
    DeArrowDisplayMode, DeArrowScope, ResolvedVideoBranding, parse_dearrow_prefix_response,
};
pub use dislikes::{
    DEFAULT_DISLIKE_API_BASE_URL, DislikeClient, like_ratio_percent, parse_dislike_response,
};
pub use sponsorblock::{
    HASH_PREFIX_HEX_LEN, SkippedSegmentRecord, SponsorBlockClient, SponsorChapterSegment,
    SponsorDecision, SponsorPlaybackTracker, SponsorSegmentSubmission, SponsorSubmissionAction,
    SponsorVideoData, parse_prefix_response, video_hash_prefix,
};
pub use storyboard::{StoryboardCalculator, StoryboardFrame, parse_player_storyboard_spec};
pub use transcript::{
    Transcript, TranscriptSearchHit, fetch_transcript, parse_json3_transcript, parse_timedtext_xml,
    parse_transcript, parse_webvtt,
};

/// Default request timeout for enrichment API lookups.
const ENRICH_HTTP_TIMEOUT: Duration = Duration::from_secs(8);
/// Fast TCP/TLS connection timeout for enrichment API lookups.
const ENRICH_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// In-memory TTL for cached parsed transcripts (30 minutes).
const TRANSCRIPT_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// Maximum cached transcript entries per [`EnrichmentHub`].
const TRANSCRIPT_CACHE_CAPACITY: usize = 32;

/// Input parameters for [`EnrichmentHub::fetch_video_enrichment_parallel`].
#[derive(Debug, Clone)]
pub struct VideoEnrichmentRequest<'a> {
    /// Target video identifier.
    pub video_id: &'a VideoId,
    /// Creator's original title (used when DeArrow is disabled or unavailable).
    pub original_title: &'a str,
    /// Optional creator thumbnail URL.
    pub original_thumbnail_url: Option<&'a str>,
    /// Optional subtitle/transcript URL to download and parse concurrently.
    pub transcript_url: Option<&'a str>,
    /// SponsorBlock categories to query when SponsorBlock is enabled.
    pub sponsor_categories: &'a [SponsorCategory],
    /// Initial DeArrow display mode.
    pub dearrow_mode: DeArrowDisplayMode,
}

/// Aggregated enrichment result returned by [`EnrichmentHub::fetch_video_enrichment_parallel`].
#[derive(Debug, Clone, Default)]
pub struct VideoEnrichmentBundle {
    /// SponsorBlock segments and crowd-sourced chapters, when enabled and available.
    pub sponsor: Option<SponsorVideoData>,
    /// Resolved DeArrow title/thumbnail branding.
    pub branding: Option<ResolvedVideoBranding>,
    /// Opt-in community dislike statistics, when enabled and available.
    pub dislikes: Option<DislikeStats>,
    /// Parsed searchable transcript, when a transcript URL was provided and fetched cleanly.
    pub transcript: Option<Transcript>,
}

/// Error returned during community enrichment queries or transcript parsing.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum EnrichError {
    /// HTTP transport error.
    #[error("enrichment network error: {0}")]
    Network(String),
    /// JSON response deserialization error.
    #[error("enrichment parse error: {0}")]
    Parse(#[from] serde_json::Error),
    /// Malformed non-JSON enrichment document (for example XML or WebVTT).
    #[error("enrichment format error: {0}")]
    Format(String),
    /// Enrichment provider is disabled in settings.
    #[error("enrichment provider is disabled")]
    Disabled,
}

impl EnrichError {
    /// Converts this enrichment error into a canonical [`MediaError`].
    #[must_use]
    pub fn into_media_error(self) -> MediaError {
        match self {
            Self::Network(msg) => MediaError::Network(msg),
            Self::Parse(err) => MediaError::Parse(err.to_string()),
            Self::Format(msg) => MediaError::Parse(msg),
            Self::Disabled => {
                MediaError::BackendUnavailable("enrichment provider disabled".to_owned())
            }
        }
    }
}

/// Custom endpoint overrides for [`EnrichmentHub`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrichmentEndpoints {
    /// DeArrow branding JSON API base URL.
    pub dearrow_api_base_url: String,
    /// DeArrow thumbnail generator service base URL.
    pub dearrow_thumb_base_url: String,
    /// Return YouTube Dislike API base URL.
    pub dislike_api_base_url: String,
}

impl Default for EnrichmentEndpoints {
    fn default() -> Self {
        Self {
            dearrow_api_base_url: DEFAULT_DEARROW_API_BASE_URL.to_owned(),
            dearrow_thumb_base_url: DEFAULT_DEARROW_THUMB_BASE_URL.to_owned(),
            dislike_api_base_url: DEFAULT_DISLIKE_API_BASE_URL.to_owned(),
        }
    }
}

/// Stateful enrichment coordinator implementing [`EnrichmentSource`] with local TTL caches and
/// optional proxy/Tor routing.
#[derive(Debug)]
pub struct EnrichmentHub {
    settings: EnrichmentSettings,
    agent: ureq::Agent,
    sponsorblock: SponsorBlockClient,
    dearrow: DeArrowClient,
    dislikes: DislikeClient,
    transcripts: TtlCache<String, Transcript>,
}

impl EnrichmentHub {
    /// Creates an enrichment coordinator configured with `settings` and its configured endpoints,
    /// reusing the shared process-wide keep-alive HTTP connection pool.
    #[must_use]
    pub fn new(settings: EnrichmentSettings) -> Self {
        let agent = shared_default_agent();
        let endpoints = endpoints_from_settings(&settings);
        Self::with_agent_and_endpoints(settings, agent, endpoints)
    }

    /// Creates an enrichment coordinator routing requests through optional [`ProxySettings`].
    #[must_use]
    pub fn with_proxy(settings: EnrichmentSettings, proxy: &ProxySettings) -> Self {
        let agent = if proxy.enabled {
            build_http_agent(Some(proxy))
        } else {
            shared_default_agent()
        };
        let endpoints = endpoints_from_settings(&settings);
        Self::with_agent_and_endpoints(settings, agent, endpoints)
    }

    /// Creates an enrichment coordinator with an explicit `ureq::Agent` and custom endpoints.
    #[must_use]
    pub fn with_agent_and_endpoints(
        settings: EnrichmentSettings,
        agent: ureq::Agent,
        endpoints: EnrichmentEndpoints,
    ) -> Self {
        let sponsorblock =
            SponsorBlockClient::new(settings.sponsorblock_base_url.clone(), agent.clone());
        let dearrow = DeArrowClient::new(
            endpoints.dearrow_api_base_url,
            endpoints.dearrow_thumb_base_url,
            agent.clone(),
        );
        let dislikes = DislikeClient::new(endpoints.dislike_api_base_url, agent.clone());
        Self {
            settings,
            agent,
            sponsorblock,
            dearrow,
            dislikes,
            transcripts: TtlCache::new(TRANSCRIPT_CACHE_TTL, TRANSCRIPT_CACHE_CAPACITY),
        }
    }

    /// Clears all in-memory enrichment caches (SponsorBlock, DeArrow, Dislikes, and Transcripts).
    pub fn clear_caches(&self) {
        self.sponsorblock.clear_cache();
        self.dearrow.clear_cache();
        self.dislikes.clear_cache();
        self.transcripts.clear();
    }

    /// Returns the active [`EnrichmentSettings`].
    #[must_use]
    pub fn settings(&self) -> &EnrichmentSettings {
        &self.settings
    }

    /// Returns the underlying [`SponsorBlockClient`].
    #[must_use]
    pub fn sponsorblock(&self) -> &SponsorBlockClient {
        &self.sponsorblock
    }

    /// Returns the underlying [`DeArrowClient`].
    #[must_use]
    pub fn dearrow(&self) -> &DeArrowClient {
        &self.dearrow
    }

    /// Returns the underlying [`DislikeClient`].
    #[must_use]
    pub fn dislikes(&self) -> &DislikeClient {
        &self.dislikes
    }

    /// Queries the configured SponsorBlock k-anonymity endpoint for `video_id` and returns raw JSON.
    ///
    /// # Errors
    /// Returns [`EnrichError::Disabled`] when SponsorBlock is off, or [`EnrichError::Network`] /
    /// [`EnrichError::Parse`] on request failure.
    pub fn fetch_sponsor_prefix_json(
        &self,
        video_id: &VideoId,
    ) -> Result<serde_json::Value, EnrichError> {
        if !self.settings.sponsorblock_enabled {
            return Err(EnrichError::Disabled);
        }
        self.sponsorblock.fetch_prefix_raw_json(video_id)
    }

    /// Fetches SponsorBlock segments and chapter segments when enabled in settings.
    ///
    /// # Errors
    /// Returns [`EnrichError`] if disabled or if the network/JSON request fails.
    pub fn fetch_sponsor_bundle(
        &self,
        video_id: &VideoId,
        categories: &[SponsorCategory],
    ) -> Result<SponsorVideoData, EnrichError> {
        if !self.settings.sponsorblock_enabled {
            return Err(EnrichError::Disabled);
        }
        self.sponsorblock.fetch_video_data(video_id, categories)
    }

    /// Submits a new segment to the configured SponsorBlock server when SponsorBlock is enabled.
    ///
    /// # Errors
    /// Returns [`EnrichError::Disabled`] when SponsorBlock is off, or validation/network errors.
    pub fn submit_sponsor_segment(
        &self,
        user_id: &str,
        submission: &SponsorSegmentSubmission,
    ) -> Result<String, EnrichError> {
        if !self.settings.sponsorblock_enabled {
            return Err(EnrichError::Disabled);
        }
        self.sponsorblock.submit_segment(user_id, submission)
    }

    /// Casts a community vote (`Upvote`, `Downvote`, or `Undo`) on a SponsorBlock segment when
    /// SponsorBlock is enabled.
    ///
    /// # Errors
    /// Returns [`EnrichError::Disabled`] when SponsorBlock is off, or validation/network errors.
    pub fn vote_sponsor_segment(
        &self,
        user_id: &str,
        segment_uuid: &str,
        vote: SponsorVoteKind,
    ) -> Result<(), EnrichError> {
        if !self.settings.sponsorblock_enabled {
            return Err(EnrichError::Disabled);
        }
        self.sponsorblock.vote_segment(user_id, segment_uuid, vote)
    }

    /// Resolves consistent DeArrow branding for both feed cards and Watch views.
    ///
    /// When both DeArrow title and thumbnail replacements are disabled, returns original metadata
    /// without making any network request.
    ///
    /// # Errors
    /// Returns [`EnrichError`] if DeArrow is enabled and the network request fails.
    pub fn resolve_video_branding(
        &self,
        video_id: &VideoId,
        original_title: impl Into<String>,
        original_thumbnail_url: Option<String>,
        mode: DeArrowDisplayMode,
    ) -> Result<ResolvedVideoBranding, EnrichError> {
        let scope = DeArrowScope::from_settings(&self.settings);
        let dearrow = if scope != DeArrowScope::Disabled {
            self.dearrow.fetch_branding(video_id)?
        } else {
            None
        };
        Ok(ResolvedVideoBranding::new(
            video_id.clone(),
            original_title,
            original_thumbnail_url,
            dearrow,
            mode,
            scope,
        ))
    }

    /// Fetches crowdsourced DeArrow branding for a batch of feed or search cards in parallel,
    /// returning an empty map without network I/O when DeArrow is disabled in settings.
    #[must_use]
    pub fn fetch_dearrow_batch(
        &self,
        video_ids: &[VideoId],
    ) -> std::collections::HashMap<VideoId, DeArrowBranding> {
        if DeArrowScope::from_settings(&self.settings) == DeArrowScope::Disabled {
            return std::collections::HashMap::new();
        }
        self.dearrow.fetch_dearrow_batch(video_ids)
    }

    /// Downloads and parses a subtitle/transcript track URL into a searchable [`Transcript`],
    /// serving repeated lookups from the bounded in-memory TTL cache.
    ///
    /// # Errors
    /// Returns [`EnrichError`] on network or format failure.
    pub fn fetch_transcript_url(&self, url: &str) -> Result<Transcript, EnrichError> {
        let key = url.trim().to_owned();
        if let Some(cached) = self.transcripts.get(&key) {
            return Ok(cached);
        }
        let parsed = fetch_transcript(&self.agent, &key)?;
        self.transcripts.insert(key, parsed.clone());
        Ok(parsed)
    }

    /// Downloads and parses a caption/transcript URL (WebVTT, timed-text XML, or `json3`) into
    /// owned [`TranscriptCue`] entries, optionally routing through `proxy` and reusing the
    /// bounded in-memory transcript cache.
    ///
    /// # Errors
    /// Returns [`EnrichError`] on HTTP transport or transcript parsing failure.
    pub fn fetch_transcript_from_url(
        &self,
        url: &str,
        proxy: Option<&ProxySettings>,
    ) -> Result<Vec<TranscriptCue>, EnrichError> {
        let key = url.trim().to_owned();
        if let Some(cached) = self.transcripts.get(&key) {
            return Ok(cached.into_cues());
        }
        let parsed = match proxy {
            Some(cfg) if cfg.enabled => {
                let agent = build_http_agent(Some(cfg));
                fetch_transcript(&agent, &key)?
            }
            _ => fetch_transcript(&self.agent, &key)?,
        };
        self.transcripts.insert(key, parsed.clone());
        Ok(parsed.into_cues())
    }

    /// Fetches all enabled enrichment providers (SponsorBlock, DeArrow, Return YouTube Dislike,
    /// and optional Transcript) concurrently over the shared keep-alive HTTP pool.
    #[must_use]
    pub fn fetch_video_enrichment_parallel(
        &self,
        req: &VideoEnrichmentRequest<'_>,
    ) -> VideoEnrichmentBundle {
        let mut bundle = VideoEnrichmentBundle::default();
        let run_sponsor = self.settings.sponsorblock_enabled;
        let run_dearrow = DeArrowScope::from_settings(&self.settings) != DeArrowScope::Disabled;
        let run_dislikes = self.settings.return_dislikes_enabled;
        let transcript_url = req.transcript_url.map(str::trim).filter(|u| !u.is_empty());

        std::thread::scope(|scope| {
            let sponsor_handle = run_sponsor.then(|| {
                scope.spawn(|| {
                    self.fetch_sponsor_bundle(req.video_id, req.sponsor_categories)
                        .ok()
                })
            });
            let dearrow_handle = run_dearrow.then(|| {
                scope.spawn(|| {
                    self.resolve_video_branding(
                        req.video_id,
                        req.original_title,
                        req.original_thumbnail_url.map(str::to_owned),
                        req.dearrow_mode,
                    )
                    .ok()
                })
            });
            let dislikes_handle = run_dislikes
                .then(|| scope.spawn(|| self.dislikes.fetch_stats(req.video_id).ok().flatten()));
            let transcript_handle =
                transcript_url.map(|url| scope.spawn(move || self.fetch_transcript_url(url).ok()));

            if let Some(h) = sponsor_handle {
                bundle.sponsor = h.join().ok().flatten();
            }
            if let Some(h) = dearrow_handle {
                bundle.branding = h.join().ok().flatten();
            }
            if let Some(h) = dislikes_handle {
                bundle.dislikes = h.join().ok().flatten();
            }
            if let Some(h) = transcript_handle {
                bundle.transcript = h.join().ok().flatten();
            }
        });

        bundle
    }
}

/// Standalone helper that downloads and parses a caption/transcript URL (WebVTT, timed-text XML,
/// or `json3`) into [`TranscriptCue`] entries with optional [`ProxySettings`] routing.
///
/// Reuses the shared process-wide keep-alive HTTP client when no custom proxy is enabled.
///
/// # Errors
/// Returns [`EnrichError`] on HTTP transport or transcript parsing failure.
pub fn fetch_transcript_from_url(
    url: &str,
    proxy: Option<&ProxySettings>,
) -> Result<Vec<TranscriptCue>, EnrichError> {
    let agent = match proxy {
        Some(cfg) if cfg.enabled => build_http_agent(Some(cfg)),
        _ => shared_default_agent(),
    };
    fetch_transcript(&agent, url).map(Transcript::into_cues)
}

impl EnrichmentSource for EnrichmentHub {
    fn fetch_sponsor_segments(
        &self,
        video_id: &VideoId,
        categories: &[SponsorCategory],
    ) -> Result<Vec<SponsorSegment>, MediaError> {
        if !self.settings.sponsorblock_enabled {
            return Ok(Vec::new());
        }
        self.sponsorblock.fetch_segments(video_id, categories)
    }

    fn fetch_dearrow_branding(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<DeArrowBranding>, MediaError> {
        if !self.settings.dearrow_titles_enabled && !self.settings.dearrow_thumbnails_enabled {
            return Ok(None);
        }
        self.dearrow.fetch_branding_media(video_id)
    }

    fn fetch_dislike_stats(&self, video_id: &VideoId) -> Result<Option<DislikeStats>, MediaError> {
        if !self.settings.return_dislikes_enabled {
            return Ok(None);
        }
        self.dislikes.fetch_stats_media(video_id)
    }
}

fn endpoints_from_settings(settings: &EnrichmentSettings) -> EnrichmentEndpoints {
    EnrichmentEndpoints {
        dearrow_api_base_url: if settings.sponsorblock_base_url.trim().is_empty() {
            DEFAULT_DEARROW_API_BASE_URL.to_owned()
        } else {
            settings.sponsorblock_base_url.clone()
        },
        dearrow_thumb_base_url: if settings.dearrow_thumbnail_base_url.trim().is_empty() {
            DEFAULT_DEARROW_THUMB_BASE_URL.to_owned()
        } else {
            settings.dearrow_thumbnail_base_url.clone()
        },
        dislike_api_base_url: if settings.return_dislikes_base_url.trim().is_empty() {
            DEFAULT_DISLIKE_API_BASE_URL.to_owned()
        } else {
            settings.return_dislikes_base_url.clone()
        },
    }
}

fn shared_default_agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| build_http_agent(None)).clone()
}

fn build_http_agent(proxy: Option<&ProxySettings>) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(ENRICH_HTTP_TIMEOUT))
        .timeout_connect(Some(ENRICH_CONNECT_TIMEOUT))
        .max_idle_connections(16)
        .max_idle_connections_per_host(6)
        .user_agent("EcclesiaTube/0.1");

    if let Some(cfg) = proxy
        && cfg.enabled
    {
        let proto = match cfg.protocol {
            ProxyProtocol::Socks5h => ureq::ProxyProtocol::Socks5h,
            ProxyProtocol::Http => ureq::ProxyProtocol::Http,
            ProxyProtocol::Https => ureq::ProxyProtocol::Https,
        };
        let mut pbuilder = ureq::Proxy::builder(proto).host(&cfg.host).port(cfg.port);
        if cfg.protocol == ProxyProtocol::Socks5h {
            pbuilder = pbuilder.resolve_target(false);
        }
        if let Some(ref user) = cfg.username {
            pbuilder = pbuilder.username(user);
            if let Some(ref pass) = cfg.password {
                pbuilder = pbuilder.password(pass);
            }
        }
        for host in &cfg.bypass_hosts {
            let trimmed = host.trim();
            if !trimmed.is_empty() {
                pbuilder = pbuilder.no_proxy(trimmed);
            }
        }
        if let Ok(built_proxy) = pbuilder.build() {
            builder = builder.proxy(Some(built_proxy));
        }
    }

    builder.build().into()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use ecclesia_tube_core::{
        ChannelId, Chapter, EnrichmentSource, SponsorAction, SponsorCategory, SponsorCategoryRule,
        StoryboardSpec,
    };

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<EnrichmentHub>();
        assert_send_sync::<SponsorBlockClient>();
        assert_send_sync::<DeArrowClient>();
        assert_send_sync::<DislikeClient>();
        assert_send_sync::<Transcript>();
    };

    fn spawn_single_response_server(
        status: &'static str,
        body: String,
    ) -> (String, Arc<AtomicUsize>, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let mut req_buf = [0u8; 4096];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req_line = String::from_utf8_lossy(&req_buf[..n])
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).expect("write response");
            stream.flush().expect("flush");
            req_line
        });

        (format!("http://{addr}"), hits, handle)
    }

    #[test]
    fn hash_prefix_is_four_lowercase_hex_chars() {
        let id = VideoId::try_new("dQw4w9WgXcQ").expect("valid id");
        let prefix = video_hash_prefix(&id);
        assert_eq!(prefix.len(), HASH_PREFIX_HEX_LEN);
        assert!(
            prefix
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );
    }

    #[test]
    fn sponsorblock_client_uses_hash_prefix_filters_exact_video_and_caches() {
        let target = VideoId::try_new("dQw4w9WgXcQ").expect("valid id");
        let prefix = video_hash_prefix(&target);
        let payload = serde_json::json!([
            {
                "videoID": "OTHER_VIDEO",
                "segments": [
                    { "UUID": "u-other", "category": "sponsor", "segment": [1.0, 9.0], "votes": 5 }
                ]
            },
            {
                "videoID": "dQw4w9WgXcQ",
                "segments": [
                    { "UUID": "u-sponsor", "category": "sponsor", "segment": [10.0, 25.0], "votes": 12 },
                    { "UUID": "u-poi", "category": "poi_highlight", "segment": [42.0, 42.0], "votes": 8 },
                    { "UUID": "u-chap", "category": "chapter", "segment": [0.0, 60.0], "votes": 4, "description": "Opening Song" }
                ]
            }
        ])
        .to_string();

        let (base_url, hits, server) = spawn_single_response_server("200 OK", payload);
        let settings = EnrichmentSettings {
            sponsorblock_enabled: true,
            sponsorblock_base_url: base_url,
            ..EnrichmentSettings::default()
        };

        let hub = EnrichmentHub::new(settings);
        let bundle = hub
            .fetch_sponsor_bundle(&target, &SponsorCategory::ALL)
            .expect("fetch sponsor bundle");
        assert_eq!(bundle.segments.len(), 2);
        assert_eq!(bundle.segments[0].uuid, "u-sponsor");
        assert_eq!(bundle.segments[1].category, SponsorCategory::PoiHighlight);
        assert_eq!(bundle.chapters.len(), 1);
        assert_eq!(bundle.chapters[0].title, "Opening Song");

        // Second lookup is served from TTL cache (server receives only 1 request).
        let cached_segments = hub
            .fetch_sponsor_segments(&target, &SponsorCategory::ALL)
            .expect("cached fetch");
        assert_eq!(cached_segments.len(), 2);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let request_line = server.join().expect("server");
        assert!(request_line.contains(&format!("/api/skipSegments/{prefix}")));
        assert!(!request_line.contains(target.as_str()));
    }

    #[test]
    fn sponsor_playback_tracker_handles_coalesce_exclusions_prompt_unskip_reskip() {
        let excluded = ChannelId::try_new("UC_EXCLUDED").expect("channel id");
        let regular = ChannelId::try_new("UC_REGULAR").expect("channel id");
        let settings = EnrichmentSettings {
            excluded_channels: vec![excluded.as_str().to_owned()],
            sponsor_rules: vec![
                SponsorCategoryRule {
                    category: SponsorCategory::Sponsor,
                    action: SponsorAction::AutoSkip,
                    color_hex: None,
                },
                SponsorCategoryRule {
                    category: SponsorCategory::Intro,
                    action: SponsorAction::PromptToSkip,
                    color_hex: None,
                },
                SponsorCategoryRule {
                    category: SponsorCategory::Filler,
                    action: SponsorAction::MuteAudio,
                    color_hex: None,
                },
            ],
            ..EnrichmentSettings::default()
        };

        let segments = vec![
            SponsorSegment {
                uuid: "s1".to_owned(),
                category: SponsorCategory::Sponsor,
                start_secs: 10.0,
                end_secs: 20.0,
                votes: 10,
            },
            SponsorSegment {
                uuid: "s2".to_owned(),
                category: SponsorCategory::Sponsor,
                start_secs: 20.1,
                end_secs: 30.0,
                votes: 10,
            },
            SponsorSegment {
                uuid: "intro1".to_owned(),
                category: SponsorCategory::Intro,
                start_secs: 2.0,
                end_secs: 6.0,
                votes: 5,
            },
            SponsorSegment {
                uuid: "fill1".to_owned(),
                category: SponsorCategory::Filler,
                start_secs: 50.0,
                end_secs: 60.0,
                votes: 3,
            },
        ];

        let mut tracker = SponsorPlaybackTracker::from_settings(&settings, segments);

        // Excluded channel never skips.
        assert_eq!(
            tracker.evaluate(12.0, Some(&excluded)),
            SponsorDecision::None
        );

        // Adjacent sponsor segments within 150ms coalesce to 30.0.
        match tracker.evaluate(11.0, Some(&regular)) {
            SponsorDecision::AutoSkip { target_secs, .. } => {
                assert!((target_secs - 30.0).abs() < 1e-6);
            }
            other => panic!("expected AutoSkip, got {other:?}"),
        }

        // Unskip returns to 11.0 and prevents re-skipping s1.
        let back = tracker.unskip_last().expect("unskip");
        assert!((back - 11.0).abs() < 1e-6);
        assert!(matches!(
            tracker.evaluate(11.5, Some(&regular)),
            SponsorDecision::OverlayOnly { .. }
        ));

        // Reskip jumps back to s1 end.
        let forward = tracker.reskip("s1", 12.0).expect("reskip");
        assert!((forward - 20.0).abs() < 1e-6);

        // Prompt category prompts and accepts cleanly.
        assert!(matches!(
            tracker.evaluate(3.0, Some(&regular)),
            SponsorDecision::PromptToSkip { .. }
        ));
        assert_eq!(tracker.accept_prompt("intro1", 3.0), Some(6.0));

        // MuteAudio category returns MuteAudio.
        assert!(matches!(
            tracker.evaluate(52.0, Some(&regular)),
            SponsorDecision::MuteAudio { .. }
        ));
    }

    #[test]
    fn dearrow_client_and_resolved_branding_toggle_consistently() {
        let vid = VideoId::try_new("abc123XYZ00").expect("id");
        let prefix = video_hash_prefix(&vid);
        let payload = serde_json::json!({
            "abc123XYZ00": {
                "titles": [
                    { "title": ">Rust Systems Architecture Overview", "original": false, "votes": 14, "locked": false }
                ],
                "thumbnails": [
                    { "timestamp": 125.5, "original": false, "votes": 9, "locked": false }
                ]
            }
        })
        .to_string();

        let (base_url, _, server) = spawn_single_response_server("200 OK", payload);
        let settings = EnrichmentSettings {
            dearrow_titles_enabled: true,
            dearrow_thumbnails_enabled: true,
            ..EnrichmentSettings::default()
        };

        let hub = EnrichmentHub::with_agent_and_endpoints(
            settings,
            ureq::Agent::new_with_defaults(),
            EnrichmentEndpoints {
                dearrow_api_base_url: base_url,
                dearrow_thumb_base_url: "https://thumbs.example".to_owned(),
                dislike_api_base_url: DEFAULT_DISLIKE_API_BASE_URL.to_owned(),
            },
        );

        let mut branding = hub
            .resolve_video_branding(
                &vid,
                "YOU WONT BELIEVE THIS!!!",
                Some("https://orig.example/thumb.jpg".to_owned()),
                DeArrowDisplayMode::UseCrowdsourced,
            )
            .expect("resolve branding");

        assert!(branding.has_replacement());
        assert_eq!(
            branding.effective_title(),
            "Rust Systems Architecture Overview"
        );
        assert_eq!(
            branding.effective_thumbnail_url(),
            Some("https://thumbs.example/api/v1/getThumbnail?videoID=abc123XYZ00&time=125.50")
        );

        branding.toggle_mode();
        assert_eq!(branding.effective_title(), "YOU WONT BELIEVE THIS!!!");
        assert_eq!(
            branding.effective_thumbnail_url(),
            Some("https://orig.example/thumb.jpg")
        );

        let req_line = server.join().expect("server");
        assert!(req_line.contains(&format!("/api/branding/{prefix}")));
    }

    #[test]
    fn dislike_client_is_opt_in_and_parses_loopback_votes() {
        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("id");

        // Disabled by default: never contacts network.
        let default_hub = EnrichmentHub::new(EnrichmentSettings::default());
        assert_eq!(
            default_hub
                .fetch_dislike_stats(&vid)
                .expect("disabled returns None"),
            None
        );

        let payload = r#"{"likes": 800, "dislikes": 200, "rating": 4.2}"#.to_owned();
        let (base_url, _, server) = spawn_single_response_server("200 OK", payload);
        let settings = EnrichmentSettings {
            return_dislikes_enabled: true,
            ..EnrichmentSettings::default()
        };
        let hub = EnrichmentHub::with_agent_and_endpoints(
            settings,
            ureq::Agent::new_with_defaults(),
            EnrichmentEndpoints {
                dislike_api_base_url: base_url,
                ..EnrichmentEndpoints::default()
            },
        );
        let stats = hub
            .fetch_dislike_stats(&vid)
            .expect("fetch dislikes")
            .expect("some stats");
        server.join().expect("server");
        assert_eq!(stats.likes, 800);
        assert_eq!(stats.dislikes, 200);
        assert!((like_ratio_percent(&stats).expect("ratio") - 80.0).abs() < 0.01);
    }

    #[test]
    fn three_tier_chapters_and_navigation_work() {
        let native = vec![Chapter {
            title: "Native Intro".to_owned(),
            start_secs: 0,
            thumbnail_url: None,
        }];
        let desc = "0:00 Intro\n01:25 - Architecture\nDeep Dive - 1:02:03\nNot a chapter";
        let sb = vec![SponsorChapterSegment {
            uuid: "c1".to_owned(),
            title: "Community Part 1".to_owned(),
            start_secs: 0.0,
            end_secs: 90.0,
            votes: 5,
        }];

        let tier1 = resolve_chapters(&native, desc, &sb);
        assert_eq!(tier1.source, ChapterSourceKind::Native);
        assert_eq!(tier1.chapters.len(), 1);

        let tier2 = resolve_chapters(&[], desc, &sb);
        assert_eq!(tier2.source, ChapterSourceKind::DescriptionTimestamps);
        assert_eq!(tier2.chapters.len(), 3);
        assert_eq!(tier2.chapters[0].start_secs, 0);
        assert_eq!(tier2.chapters[1].start_secs, 85);
        assert_eq!(tier2.chapters[2].start_secs, 3723);
        assert_eq!(active_chapter_index(&tier2.chapters, 90), Some(1));
        assert_eq!(next_chapter_start(&tier2.chapters, 90), Some(3723));
        assert_eq!(previous_chapter_start(&tier2.chapters, 86), Some(0));
        assert_eq!(previous_chapter_start(&tier2.chapters, 95), Some(85));

        let tier3 = resolve_chapters(&[], "No timestamps here", &sb);
        assert_eq!(tier3.source, ChapterSourceKind::SponsorBlockChapters);
        assert_eq!(tier3.chapters[0].title, "Community Part 1");
    }

    #[test]
    fn storyboard_calculator_and_spec_parser_compute_exact_coordinates() {
        let calc = StoryboardCalculator::new(StoryboardSpec {
            template_url: "https://img.example/M$M.jpg".to_owned(),
            frame_width: 160,
            frame_height: 90,
            cols: 5,
            rows: 5,
            interval_ms: 2_000,
        });
        // 54s -> frame 27 -> sheet 1 (25 per sheet), index 2 in sheet -> col 2, row 0.
        let frame = calc.frame_at(54.0).expect("frame");
        assert_eq!(frame.sheet_index, 1);
        assert_eq!(frame.sheet_url, "https://img.example/M1.jpg");
        assert_eq!(frame.src_x, 320);
        assert_eq!(frame.src_y, 0);

        let parsed = parse_player_storyboard_spec(
            "https://img.example/sb/L$L/$N.jpg|48#27#100#10#10#0#M$M#abc|160#90#100#5#5#2000#M$M#xyz",
            Some(200),
        )
        .expect("parse storyboard spec");
        assert_eq!(parsed.frame_width, 160);
        assert_eq!(parsed.frame_height, 90);
        assert_eq!(
            parsed.template_url,
            "https://img.example/sb/L1/M$M.jpg?sigh=xyz"
        );
    }

    #[test]
    fn transcript_parses_vtt_xml_and_json3_with_binary_search_and_query() {
        let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:04.500 align:start\n<c>Hello &amp; welcome</c>\n\n00:00:05.000 --> 00:00:09.000\nDeep dive into Rust\n";
        let t_vtt = parse_transcript(vtt).expect("parse vtt");
        assert_eq!(t_vtt.len(), 2);
        assert_eq!(t_vtt.cues()[0].text, "Hello & welcome");
        assert_eq!(t_vtt.active_cue_index(2.5), Some(0));
        assert_eq!(t_vtt.active_cue_index(4.8), None);
        assert_eq!(t_vtt.active_cue_index(6.0), Some(1));
        let hits = t_vtt.search("rust");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].cue_index, 1);

        let srv1 = r#"<?xml version="1.0"?><transcript><text start="0.5" dur="2.0">First &amp;amp; line</text><text start="3.0" dur="1.5">Second &#39;cue&#39;</text></transcript>"#;
        let t_srv1 = parse_transcript(srv1).expect("parse srv1");
        assert_eq!(t_srv1.len(), 2);
        assert_eq!(t_srv1.cues()[1].text, "Second 'cue'");

        let srv3 = r#"<timedtext format="3"><body><p t="1200" d="1800"><s>Hello </s><s>world</s></p></body></timedtext>"#;
        let t_srv3 = parse_transcript(srv3).expect("parse srv3");
        assert_eq!(t_srv3.len(), 1);
        assert!((t_srv3.cues()[0].start_secs - 1.2).abs() < 1e-6);
        assert_eq!(t_srv3.cues()[0].text, "Hello world");

        let json3 = r#"{"events":[{"tStartMs":500,"dDurationMs":2000,"segs":[{"utf8":"JSON "},{"utf8":"cue"}]}]}"#;
        let t_json3 = parse_transcript(json3).expect("parse json3");
        assert_eq!(t_json3.len(), 1);
        assert_eq!(t_json3.cues()[0].text, "JSON cue");
    }

    #[test]
    fn fetch_transcript_from_url_downloads_and_parses_loopback_xml_and_vtt() {
        let xml_body = r#"<?xml version="1.0" encoding="utf-8"?><transcript><text start="1.25" dur="2.50">Welcome to the lecture</text><text start="4.00" dur="3.00">Second point</text></transcript>"#.to_owned();
        let (base_url, hits, server) = spawn_single_response_server("200 OK", xml_body);
        let hub = EnrichmentHub::new(EnrichmentSettings::default());
        let url = format!("{base_url}/api/timedtext?lang=en");
        let cues = hub
            .fetch_transcript_from_url(&url, None)
            .expect("fetch transcript cues");
        // Second call must hit the in-memory transcript cache with zero extra network requests.
        let cached_cues = hub
            .fetch_transcript_from_url(&url, None)
            .expect("fetch cached transcript cues");
        server.join().expect("server");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(cues.len(), 2);
        assert_eq!(cached_cues, cues);
        assert!((cues[0].start_secs - 1.25).abs() < 1e-6);
        assert_eq!(cues[0].text, "Welcome to the lecture");
        assert_eq!(cues[1].text, "Second point");

        // Parallel enrichment helper skips disabled providers with zero network I/O and reuses
        // cached transcript entries instantaneously.
        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let bundle = hub.fetch_video_enrichment_parallel(&VideoEnrichmentRequest {
            video_id: &vid,
            original_title: "Lecture",
            original_thumbnail_url: None,
            transcript_url: Some(&url),
            sponsor_categories: &SponsorCategory::ALL,
            dearrow_mode: DeArrowDisplayMode::UseCrowdsourced,
        });
        assert!(bundle.sponsor.is_none());
        assert!(bundle.branding.is_none());
        assert!(bundle.dislikes.is_none());
        assert_eq!(bundle.transcript.as_ref().map(Transcript::len), Some(2));
        hub.clear_caches();
    }

    #[test]
    fn sponsorblock_submit_and_vote_respect_opt_in_and_hit_expected_endpoints() {
        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let submission = SponsorSegmentSubmission {
            video_id: vid.clone(),
            start_secs: 12.5,
            end_secs: 45.0,
            category: SponsorCategory::Sponsor,
            action_type: SponsorSubmissionAction::Skip,
            description: None,
            video_duration_secs: Some(212.0),
        };

        // Disabled SponsorBlock rejects submissions and votes with zero network I/O.
        let disabled_hub = EnrichmentHub::new(EnrichmentSettings::default());
        assert!(matches!(
            disabled_hub.submit_sponsor_segment("private-local-user-id-123456", &submission),
            Err(EnrichError::Disabled)
        ));
        assert!(matches!(
            disabled_hub.vote_sponsor_segment(
                "private-local-user-id-123456",
                "seg-uuid-1",
                SponsorVoteKind::Upvote,
            ),
            Err(EnrichError::Disabled)
        ));

        // Loopback server receives both POST /api/skipSegments and POST /api/voteOnSponsorTime.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            let mut recorded = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().expect("accept");
                let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut raw = Vec::with_capacity(2048);
                let mut buf = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_len: usize = 0;
                loop {
                    match std::io::Read::read(&mut s, &mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            if header_end.is_none()
                                && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                let end = pos + 4;
                                header_end = Some(end);
                                let headers = String::from_utf8_lossy(&raw[..end]);
                                for line in headers.lines() {
                                    if let Some((k, v)) = line.split_once(':')
                                        && k.trim().eq_ignore_ascii_case("content-length")
                                    {
                                        content_len = v.trim().parse::<usize>().unwrap_or(0);
                                    }
                                }
                            }
                            if let Some(end) = header_end
                                && raw.len() >= end + content_len
                            {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(e) => panic!("read: {e}"),
                    }
                }
                let req = String::from_utf8_lossy(&raw).into_owned();
                let first_line = req.lines().next().unwrap_or("").to_owned();
                let body = if first_line.starts_with("POST /api/skipSegments") {
                    r#"[{"UUID":"new-uuid-42"}]"#.to_owned()
                } else {
                    "OK".to_owned()
                };
                recorded.push(first_line);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = std::io::Write::write_all(&mut s, resp.as_bytes());
                let _ = std::io::Write::flush(&mut s);
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
            recorded
        });

        let settings = EnrichmentSettings {
            sponsorblock_enabled: true,
            sponsorblock_base_url: format!("http://{addr}"),
            ..EnrichmentSettings::default()
        };
        let hub = EnrichmentHub::new(settings);

        let uuid = hub
            .submit_sponsor_segment("private-local-user-id-123456", &submission)
            .expect("submit segment");
        assert_eq!(uuid, "new-uuid-42");

        hub.vote_sponsor_segment(
            "private-local-user-id-123456",
            "new-uuid-42",
            SponsorVoteKind::Upvote,
        )
        .expect("vote segment");

        let reqs = server.join().expect("server");
        assert!(reqs[0].starts_with("POST /api/skipSegments"));
        assert!(reqs[1].contains("POST /api/voteOnSponsorTime"));
        assert!(reqs[1].contains("UUID=new-uuid-42"));
        assert!(reqs[1].contains("type=1"));
    }

    #[test]
    fn dearrow_batch_fetch_deduplicates_and_reuses_ttl_cache() {
        let vid_a = VideoId::try_new("dQw4w9WgXcQ").expect("vid a");
        let vid_b = VideoId::try_new("jNQXAC9IVRw").expect("vid b");

        // Disabled DeArrow returns empty immediately without touching network.
        let disabled_hub = EnrichmentHub::new(EnrichmentSettings::default());
        assert!(
            disabled_hub
                .fetch_dearrow_batch(&[vid_a.clone(), vid_b.clone()])
                .is_empty()
        );

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = std::sync::Arc::clone(&hits);
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().expect("accept");
                hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let n = std::io::Read::read(&mut s, &mut buf).expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let prefix_a = video_hash_prefix(&VideoId::try_new("dQw4w9WgXcQ").expect("a"));
                let (status, body) = if first_line.contains(&prefix_a) {
                    (
                        "200 OK",
                        r#"{"dQw4w9WgXcQ":{"titles":[{"title":">Clean Music Video","votes":5,"original":false}],"thumbnails":[]}}"#.to_owned(),
                    )
                } else {
                    ("404 Not Found", String::new())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = std::io::Write::write_all(&mut s, resp.as_bytes());
            }
        });

        let settings = EnrichmentSettings {
            dearrow_titles_enabled: true,
            sponsorblock_base_url: format!("http://{addr}"),
            ..EnrichmentSettings::default()
        };
        let hub = EnrichmentHub::new(settings);

        let batch = hub.fetch_dearrow_batch(&[vid_a.clone(), vid_a.clone(), vid_b.clone()]);
        assert_eq!(batch.len(), 1);
        assert_eq!(
            batch.get(&vid_a).and_then(|b| b.title.as_deref()),
            Some("Clean Music Video")
        );

        // Second call serves completely from cache (zero additional HTTP requests).
        let cached = hub.fetch_dearrow_batch(&[vid_a.clone(), vid_b.clone()]);
        assert_eq!(cached.len(), 1);
        server.join().expect("server");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
