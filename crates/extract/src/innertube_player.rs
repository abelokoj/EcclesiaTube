//! Direct InnerTube `/youtubei/v1/player` stream resolver using unrestricted non-PO-token
//! client profiles (`VISIONOS` and `IOS_PRODUCER`) with sticky verified `visitorData` and fast
//! 1-byte mid-stream HTTP `Range` probing.
//!
//! Avoids the ~60-second / 1 MiB Google Video Server PO-token HTTP 403 cap affecting legacy
//! mobile clients while keeping full 4K/AV1/VP9/H.264/multi-audio/captions/storyboards on
//! `VISIONOS` and 100%-reliable 1080p60 H.264/AAC (including Made-for-Kids and live HLS) fallback
//! on `IOS_PRODUCER`, with zero external JavaScript runtime dependencies.

use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelId, FeedKind, MediaError, StoryboardSpec, StreamManifest,
    VideoDetails, VideoId, VideoPlayability, VideoStream, VideoSummary,
};
use serde_json::Value;

use crate::rustypipe_client::{
    has_playable_streams, infer_fps_from_label, normalize_thumbnail_url,
};

/// Default YouTube InnerTube API host.
pub const DEFAULT_INNERTUBE_BASE_URL: &str = "https://www.youtube.com";

/// HTTP `User-Agent` matching the `VISIONOS` InnerTube player client.
pub const VISIONOS_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// HTTP `User-Agent` matching the `IOS_PRODUCER` InnerTube player client.
pub const IOS_PRODUCER_USER_AGENT: &str =
    "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";

/// Maximum `VISIONOS` fresh-`visitorData` attempts when an A/B experiment bucket returns HTTP 403.
const MAX_VISIONOS_ATTEMPTS: usize = 3;

/// Default stream expiry lifetime when `streamingData.expiresInSeconds` is absent (5 hours).
const DEFAULT_EXPIRES_IN_SECS: i64 = 5 * 3600;

/// InnerTube client profile supported by [`DirectInnerTubePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectClientKind {
    /// Apple visionOS client (`clientName = "VISIONOS"`, ID `101`): up to 4K60 AV1/VP9/H.264,
    /// multi-language audio, captions, storyboards, and live HLS.
    VisionOs,
    /// iOS Producer client (`clientName = "IOS_PRODUCER"`, ID `92`): unrestricted 1080p60 H.264 +
    /// original AAC and live HLS across all VODs including Made-for-Kids.
    IosProducer,
}

impl DirectClientKind {
    /// Returns the InnerTube `clientName` value.
    #[must_use]
    pub const fn client_name(self) -> &'static str {
        match self {
            Self::VisionOs => "VISIONOS",
            Self::IosProducer => "IOS_PRODUCER",
        }
    }

    /// Returns the InnerTube `clientVersion` string.
    #[must_use]
    pub const fn client_version(self) -> &'static str {
        match self {
            Self::VisionOs => "1.02",
            Self::IosProducer => "0.147.945",
        }
    }

    /// Returns the numeric `X-YouTube-Client-Name` header ID.
    #[must_use]
    pub const fn client_id(self) -> &'static str {
        match self {
            Self::VisionOs => "101",
            Self::IosProducer => "92",
        }
    }

    /// Returns the matching HTTP `User-Agent` header for player and media CDN requests.
    #[must_use]
    pub const fn user_agent(self) -> &'static str {
        match self {
            Self::VisionOs => VISIONOS_USER_AGENT,
            Self::IosProducer => IOS_PRODUCER_USER_AGENT,
        }
    }

    fn build_client_json(self, visitor_data: Option<&str>) -> Value {
        let mut obj = match self {
            Self::VisionOs => serde_json::json!({
                "clientName": self.client_name(),
                "clientVersion": self.client_version(),
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1",
                "osName": "visionOS",
                "osVersion": "26.5.23O471",
                "hl": "en",
                "gl": "US",
            }),
            Self::IosProducer => serde_json::json!({
                "clientName": self.client_name(),
                "clientVersion": self.client_version(),
                "deviceMake": "Apple",
                "deviceModel": "iPhone16,2",
                "osName": "iPhone",
                "osVersion": "18.3.2.22D82",
                "hl": "en",
                "gl": "US",
            }),
        };
        if let Some(vis) = visitor_data
            && let Some(map) = obj.as_object_mut()
        {
            map.insert("visitorData".to_owned(), Value::String(vis.to_owned()));
        }
        obj
    }
}

/// Controls whether resolved adaptive streams undergo a 1-byte mid-stream HTTP `Range`
/// verification probe to reject PO-token-capped URLs before returning them to playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RangeVerificationMode {
    /// Probe top adaptive video and audio URLs at 75% offset (`Range: bytes=off-off`).
    #[default]
    VerifyMidStream,
    /// Skip the mid-stream HTTP range probe (intended for offline unit tests only).
    SkipProbe,
}

/// Supplementary video metadata extracted from a `/youtubei/v1/player` payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectPlayerMetadata {
    /// Video title, if present.
    pub title: Option<String>,
    /// Uploader channel ID, if present.
    pub channel_id: Option<String>,
    /// Uploader channel display name, if present.
    pub channel_name: Option<String>,
    /// Short video description, if present.
    pub description: Option<String>,
    /// Video duration in seconds.
    pub duration_secs: Option<u64>,
    /// Total view count, if reported.
    pub view_count: Option<u64>,
    /// Best available thumbnail URL.
    pub thumbnail_url: Option<String>,
    /// True when the broadcast is currently live.
    pub is_live: bool,
    /// Derived playability status.
    pub playability: VideoPlayability,
}

/// Byte-range verification target for a single adaptive media stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamProbeTarget {
    /// Direct media stream URL.
    pub url: String,
    /// Total media length in bytes.
    pub content_length: u64,
}

/// Parsed output of a single `/youtubei/v1/player` JSON response.
#[derive(Debug, Clone)]
pub struct ParsedInnerTubePlayer {
    /// Raw `playabilityStatus.status` string (for example `"OK"`, `"UNPLAYABLE"`, `"ERROR"`).
    pub playability_status: String,
    /// Human-readable `playabilityStatus.reason`, if present.
    pub playability_reason: Option<String>,
    /// Canonical stream manifest with matching `stream_user_agent`.
    pub manifest: StreamManifest,
    /// Supplementary `videoDetails` metadata.
    pub metadata: DirectPlayerMetadata,
    /// Primary adaptive video stream target for mid-stream HTTP `Range` verification.
    pub video_probe_target: Option<StreamProbeTarget>,
    /// Primary adaptive audio stream target for mid-stream HTTP `Range` verification.
    pub audio_probe_target: Option<StreamProbeTarget>,
}

/// Verified playable result returned by [`DirectInnerTubePlayer::resolve_player`].
#[derive(Debug, Clone)]
pub struct DirectPlayerResolution {
    /// InnerTube client profile that produced verified unrestricted streams.
    pub client_kind: DirectClientKind,
    /// Playable stream manifest with matching `stream_user_agent`.
    pub manifest: StreamManifest,
    /// Supplementary `videoDetails` metadata.
    pub metadata: DirectPlayerMetadata,
}

#[derive(Debug, Default)]
struct VisitorCache {
    visionos: Option<String>,
    ios_producer: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeProbeOutcome {
    Allowed,
    Forbidden(u16),
    TransportError,
}

/// Direct InnerTube `/youtubei/v1/player` resolver backed by a pooled, proxy-aware `ureq::Agent`.
#[derive(Debug, Clone)]
pub struct DirectInnerTubePlayer {
    base_url: String,
    agent: ureq::Agent,
    verification: RangeVerificationMode,
    visitors: Arc<Mutex<VisitorCache>>,
}

impl DirectInnerTubePlayer {
    /// Creates a new direct InnerTube player targeting `https://www.youtube.com`.
    #[must_use]
    pub fn new(agent: ureq::Agent) -> Self {
        Self {
            base_url: DEFAULT_INNERTUBE_BASE_URL.to_owned(),
            agent,
            verification: RangeVerificationMode::VerifyMidStream,
            visitors: Arc::new(Mutex::new(VisitorCache::default())),
        }
    }

    /// Overrides the InnerTube API base URL (primarily for loopback integration tests).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Configures whether resolved adaptive streams undergo mid-stream HTTP `Range` verification.
    #[must_use]
    pub const fn with_verification_mode(mut self, mode: RangeVerificationMode) -> Self {
        self.verification = mode;
        self
    }

    /// Pre-mints `visitorData` tokens for `VISIONOS` and `IOS_PRODUCER` so the first Watch click
    /// avoids cold `visitor_id` round-trips.
    pub fn warmup(&self) {
        let _ = self.ensure_visitor_data(DirectClientKind::VisionOs, false);
        let _ = self.ensure_visitor_data(DirectClientKind::IosProducer, false);
    }

    /// Resolves unrestricted playable streams for `video_id`, trying `VISIONOS` first (with sticky
    /// verified `visitorData` and up to 3 attempts on A/B POT 403 buckets) and falling back
    /// seamlessly to `IOS_PRODUCER` while preserving any captions and storyboards from `VISIONOS`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if both `VISIONOS` and `IOS_PRODUCER` fail to provide unrestricted
    /// playable streams.
    pub fn resolve_player(&self, video_id: &VideoId) -> Result<DirectPlayerResolution, MediaError> {
        let mut preserved_captions: Vec<CaptionTrack> = Vec::new();
        let mut preserved_storyboard: Option<StoryboardSpec> = None;
        let mut preserved_meta: Option<DirectPlayerMetadata> = None;
        let mut last_err: Option<MediaError> = None;
        let mut visionos_terminal_err: Option<MediaError> = None;

        // Stage 1: Try VISIONOS (4K60, AV1/VP9/H.264, multi-audio, captions, storyboards, live HLS).
        for attempt in 0..MAX_VISIONOS_ATTEMPTS {
            let force_refresh = attempt > 0;
            let visitor = match self.ensure_visitor_data(DirectClientKind::VisionOs, force_refresh)
            {
                Ok(v) => v,
                Err(err) => {
                    last_err = Some(err);
                    break;
                }
            };

            let parsed = match self.call_player(DirectClientKind::VisionOs, video_id, &visitor) {
                Ok(p) => p,
                Err(err) => {
                    last_err = Some(err);
                    break;
                }
            };

            if preserved_captions.is_empty() && !parsed.manifest.captions.is_empty() {
                preserved_captions = parsed.manifest.captions.clone();
            }
            if preserved_storyboard.is_none() && parsed.manifest.storyboard.is_some() {
                preserved_storyboard = parsed.manifest.storyboard.clone();
            }
            if preserved_meta.is_none() && parsed.metadata.title.is_some() {
                preserved_meta = Some(parsed.metadata.clone());
            }

            if parsed.playability_status == "OK" && has_playable_streams(&parsed.manifest) {
                match self.verify_parsed_streams(&parsed, DirectClientKind::VisionOs) {
                    RangeProbeOutcome::Allowed => {
                        return Ok(DirectPlayerResolution {
                            client_kind: DirectClientKind::VisionOs,
                            manifest: parsed.manifest,
                            metadata: parsed.metadata,
                        });
                    }
                    RangeProbeOutcome::Forbidden(code) => {
                        log::debug!(
                            "VISIONOS mid-stream probe returned HTTP {code} on attempt {} for {}; rotating visitorData",
                            attempt + 1,
                            video_id.as_str()
                        );
                        self.clear_visitor_data(DirectClientKind::VisionOs);
                        last_err = Some(MediaError::Network(format!(
                            "VISIONOS stream rejected mid-stream range with HTTP {code}"
                        )));
                        continue;
                    }
                    RangeProbeOutcome::TransportError => {
                        last_err = Some(MediaError::Network(
                            "VISIONOS mid-stream range probe failed".to_owned(),
                        ));
                        break;
                    }
                }
            }

            if is_bot_check_login_required(&parsed) {
                self.clear_visitor_data(DirectClientKind::VisionOs);
                last_err = Some(map_playability_error(&parsed));
                continue;
            }

            if is_hard_private_or_deleted(&parsed) {
                visionos_terminal_err = Some(map_playability_error(&parsed));
            } else {
                // Made-for-Kids videos return UNPLAYABLE on VISIONOS; proceed directly to IOS_PRODUCER.
                last_err = Some(map_playability_error(&parsed));
            }
            break;
        }

        // Stage 2: Fall back to IOS_PRODUCER (100% unrestricted 1080p60 H.264 + original AAC,
        // including Made-for-Kids and live HLS).
        for attempt in 0..2 {
            let force_refresh = attempt > 0;
            let visitor =
                match self.ensure_visitor_data(DirectClientKind::IosProducer, force_refresh) {
                    Ok(v) => v,
                    Err(err) => {
                        last_err = Some(err);
                        break;
                    }
                };

            let mut parsed =
                match self.call_player(DirectClientKind::IosProducer, video_id, &visitor) {
                    Ok(p) => p,
                    Err(err) => {
                        last_err = Some(err);
                        break;
                    }
                };

            if parsed.playability_status == "OK" && has_playable_streams(&parsed.manifest) {
                match self.verify_parsed_streams(&parsed, DirectClientKind::IosProducer) {
                    RangeProbeOutcome::Allowed => {
                        if parsed.manifest.captions.is_empty() && !preserved_captions.is_empty() {
                            parsed.manifest.captions = preserved_captions;
                        }
                        if parsed.manifest.storyboard.is_none() && preserved_storyboard.is_some() {
                            parsed.manifest.storyboard = preserved_storyboard;
                        }
                        merge_missing_metadata(&mut parsed.metadata, preserved_meta.as_ref());
                        return Ok(DirectPlayerResolution {
                            client_kind: DirectClientKind::IosProducer,
                            manifest: parsed.manifest,
                            metadata: parsed.metadata,
                        });
                    }
                    RangeProbeOutcome::Forbidden(code) => {
                        self.clear_visitor_data(DirectClientKind::IosProducer);
                        last_err = Some(MediaError::Network(format!(
                            "IOS_PRODUCER stream rejected mid-stream range with HTTP {code}"
                        )));
                        continue;
                    }
                    RangeProbeOutcome::TransportError => {
                        last_err = Some(MediaError::Network(
                            "IOS_PRODUCER mid-stream range probe failed".to_owned(),
                        ));
                        break;
                    }
                }
            }

            if is_bot_check_login_required(&parsed) {
                self.clear_visitor_data(DirectClientKind::IosProducer);
                last_err = Some(map_playability_error(&parsed));
                continue;
            }

            if let Some(err) = visionos_terminal_err {
                return Err(err);
            }
            return Err(map_playability_error(&parsed));
        }

        if let Some(err) = visionos_terminal_err {
            return Err(err);
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable(
                "direct InnerTube player could not resolve unrestricted streams".to_owned(),
            )
        }))
    }

    fn ensure_visitor_data(
        &self,
        client: DirectClientKind,
        force_refresh: bool,
    ) -> Result<String, MediaError> {
        if !force_refresh && let Ok(guard) = self.visitors.lock() {
            let cached = match client {
                DirectClientKind::VisionOs => guard.visionos.as_ref(),
                DirectClientKind::IosProducer => guard.ios_producer.as_ref(),
            };
            if let Some(existing) = cached {
                return Ok(existing.clone());
            }
        }

        let url = format!("{}/youtubei/v1/visitor_id?prettyPrint=false", self.base_url);
        let body = serde_json::json!({
            "context": {
                "client": client.build_client_json(None),
            }
        });
        let payload = serde_json::to_vec(&body)
            .map_err(|err| MediaError::Parse(format!("visitor_id encode error: {err}")))?;

        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("User-Agent", client.user_agent())
            .header("X-YouTube-Client-Name", client.client_id())
            .header("X-YouTube-Client-Version", client.client_version())
            .header("Origin", &self.base_url)
            .send(payload.as_slice())
            .map_err(|err| MediaError::Network(format!("visitor_id request failed: {err}")))?;

        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|err| MediaError::Network(format!("visitor_id body read failed: {err}")))?;
        let root: Value = serde_json::from_str(&text)
            .map_err(|err| MediaError::Parse(format!("invalid visitor_id json: {err}")))?;
        let visitor = root
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                MediaError::Parse("visitor_id response missing responseContext.visitorData".into())
            })?
            .to_owned();

        if let Ok(mut guard) = self.visitors.lock() {
            match client {
                DirectClientKind::VisionOs => guard.visionos = Some(visitor.clone()),
                DirectClientKind::IosProducer => guard.ios_producer = Some(visitor.clone()),
            }
        }
        Ok(visitor)
    }

    fn clear_visitor_data(&self, client: DirectClientKind) {
        if let Ok(mut guard) = self.visitors.lock() {
            match client {
                DirectClientKind::VisionOs => guard.visionos = None,
                DirectClientKind::IosProducer => guard.ios_producer = None,
            }
        }
    }

    fn call_player(
        &self,
        client: DirectClientKind,
        video_id: &VideoId,
        visitor_data: &str,
    ) -> Result<ParsedInnerTubePlayer, MediaError> {
        let url = format!("{}/youtubei/v1/player?prettyPrint=false", self.base_url);
        let body = serde_json::json!({
            "videoId": video_id.as_str(),
            "contentCheckOk": true,
            "racyCheckOk": true,
            "context": {
                "client": client.build_client_json(Some(visitor_data)),
            }
        });
        let payload = serde_json::to_vec(&body)
            .map_err(|err| MediaError::Parse(format!("player request encode error: {err}")))?;

        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("User-Agent", client.user_agent())
            .header("X-YouTube-Client-Name", client.client_id())
            .header("X-YouTube-Client-Version", client.client_version())
            .header("X-Goog-Visitor-Id", visitor_data)
            .header("Origin", &self.base_url)
            .send(payload.as_slice())
            .map_err(|err| match err {
                ureq::Error::StatusCode(404) => {
                    MediaError::NotFound(format!("video {} not found", video_id.as_str()))
                }
                ureq::Error::StatusCode(429) => {
                    MediaError::RateLimited("player endpoint rate limited".to_owned())
                }
                other => MediaError::Network(format!("player request failed: {other}")),
            })?;

        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|err| MediaError::Network(format!("player body read failed: {err}")))?;
        parse_innertube_player_json(&text, video_id, client)
    }

    fn verify_parsed_streams(
        &self,
        parsed: &ParsedInnerTubePlayer,
        client: DirectClientKind,
    ) -> RangeProbeOutcome {
        if self.verification == RangeVerificationMode::SkipProbe {
            return RangeProbeOutcome::Allowed;
        }
        // Active live streams use HLS playlists rather than fixed-length adaptive files.
        if parsed.metadata.is_live
            && parsed.manifest.hls_manifest_url.is_some()
            && parsed.video_probe_target.is_none()
            && parsed.audio_probe_target.is_none()
        {
            return RangeProbeOutcome::Allowed;
        }

        let ua = client.user_agent();
        let video_target = parsed.video_probe_target.as_ref();
        let audio_target = parsed.audio_probe_target.as_ref();

        match (video_target, audio_target) {
            (Some(v), Some(a)) => std::thread::scope(|scope| {
                let vh = scope.spawn(|| self.probe_stream_target(v, ua));
                let a_res = self.probe_stream_target(a, ua);
                let v_res = vh.join().unwrap_or(RangeProbeOutcome::TransportError);
                combine_probe_outcomes(v_res, a_res)
            }),
            (Some(v), None) => self.probe_stream_target(v, ua),
            (None, Some(a)) => self.probe_stream_target(a, ua),
            (None, None) => RangeProbeOutcome::Allowed,
        }
    }

    fn probe_stream_target(&self, target: &StreamProbeTarget, ua: &str) -> RangeProbeOutcome {
        let Some(offset) = compute_mid_stream_probe_offset(target.content_length) else {
            return RangeProbeOutcome::Allowed;
        };
        let range = format!("bytes={offset}-{offset}");
        match self
            .agent
            .get(&target.url)
            .header("User-Agent", ua)
            .header("Range", &range)
            .call()
        {
            Ok(mut resp) => {
                let code = resp.status().as_u16();
                // Drain the 1-byte body so the keep-alive socket returns cleanly to the pool.
                let mut reader = resp.body_mut().as_reader().take(64);
                let _ = std::io::copy(&mut reader, &mut std::io::sink());
                if matches!(code, 200 | 206) {
                    RangeProbeOutcome::Allowed
                } else if matches!(code, 401 | 403 | 410) {
                    RangeProbeOutcome::Forbidden(code)
                } else {
                    RangeProbeOutcome::TransportError
                }
            }
            Err(ureq::Error::StatusCode(code)) if matches!(code, 401 | 403 | 410) => {
                RangeProbeOutcome::Forbidden(code)
            }
            Err(_) => RangeProbeOutcome::TransportError,
        }
    }
}

fn combine_probe_outcomes(a: RangeProbeOutcome, b: RangeProbeOutcome) -> RangeProbeOutcome {
    match (a, b) {
        (RangeProbeOutcome::Forbidden(code), _) | (_, RangeProbeOutcome::Forbidden(code)) => {
            RangeProbeOutcome::Forbidden(code)
        }
        (RangeProbeOutcome::TransportError, _) | (_, RangeProbeOutcome::TransportError) => {
            RangeProbeOutcome::TransportError
        }
        (RangeProbeOutcome::Allowed, RangeProbeOutcome::Allowed) => RangeProbeOutcome::Allowed,
    }
}

/// Computes the 75%-offset byte position used for a 1-byte mid-stream HTTP `Range` probe.
///
/// Probing at 75% sits safely past the ~1 MiB audio / ~15 MiB video GVS PO-token cap on both
/// short (~2 minute) and multi-hour videos while staying strictly within `0..content_length`.
#[must_use]
pub fn compute_mid_stream_probe_offset(content_length: u64) -> Option<u64> {
    if content_length < 2 {
        return None;
    }
    let three_quarters = content_length.saturating_mul(3) / 4;
    Some(three_quarters.clamp(1, content_length - 1))
}

/// Parses a raw YouTube InnerTube `/youtubei/v1/player` JSON document into a canonical
/// [`ParsedInnerTubePlayer`] with sorted video/audio streams, captions, storyboard, and
/// mid-stream probe targets.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_innertube_player_json(
    json: &str,
    fallback_id: &VideoId,
    client_kind: DirectClientKind,
) -> Result<ParsedInnerTubePlayer, MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube player json: {err}")))?;

    let playability_status = root
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("ERROR")
        .to_owned();
    let playability_reason = extract_playability_reason(&root);

    let vd = root.get("videoDetails");
    let resolved_id = vd
        .and_then(|v| v.get("videoId"))
        .and_then(Value::as_str)
        .and_then(|s| VideoId::try_new(s).ok())
        .unwrap_or_else(|| fallback_id.clone());
    let duration_secs = vd
        .and_then(|v| parse_u64_field(v, "lengthSeconds"))
        .filter(|&d| d > 0);
    let view_count = vd.and_then(|v| parse_u64_field(v, "viewCount"));
    let is_live = vd
        .and_then(|v| v.get("isLive"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let thumbnail_url = vd
        .and_then(|v| v.pointer("/thumbnail/thumbnails"))
        .and_then(Value::as_array)
        .and_then(|arr| pick_best_thumbnail_json(arr));

    let sd = root.get("streamingData");
    let expires_in = sd
        .and_then(|s| parse_u64_field(s, "expiresInSeconds"))
        .and_then(|v| i64::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_EXPIRES_IN_SECS);
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let expires_at_unix = Some(now_unix.saturating_add(expires_in));

    let hls_manifest_url = sd
        .and_then(|s| s.get("hlsManifestUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut parsed_videos: Vec<(VideoStream, Option<u64>)> = Vec::new();
    let mut parsed_audios: Vec<(u8, bool, u8, AudioStream, Option<u64>)> = Vec::new();

    if let Some(adaptive) = sd
        .and_then(|s| s.get("adaptiveFormats"))
        .and_then(Value::as_array)
    {
        for fmt in adaptive {
            collect_format_json(fmt, false, &mut parsed_videos, &mut parsed_audios);
        }
    }
    if let Some(progressive) = sd.and_then(|s| s.get("formats")).and_then(Value::as_array) {
        for fmt in progressive {
            collect_format_json(fmt, true, &mut parsed_videos, &mut parsed_audios);
        }
    }

    parsed_videos.sort_by(|(a, _), (b, _)| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
    });
    parsed_audios.sort_by_key(|(priority, is_default, mp4_rank, stream, _)| {
        (
            *priority,
            std::cmp::Reverse(*is_default),
            *mp4_rank,
            std::cmp::Reverse(stream.bitrate_bps),
        )
    });

    // Prefer probing the highest adaptive stream at or below 1080p (matching Auto quality cap),
    // falling back to the highest available stream with known content length.
    let video_probe_target = parsed_videos
        .iter()
        .find(|(s, clen)| !s.has_audio && s.height <= 1080 && clen.is_some_and(|c| c >= 2))
        .or_else(|| {
            parsed_videos
                .iter()
                .find(|(_, clen)| clen.is_some_and(|c| c >= 2))
        })
        .and_then(|(s, clen)| {
            clen.map(|content_length| StreamProbeTarget {
                url: s.url.clone(),
                content_length,
            })
        });

    let audio_probe_target = parsed_audios
        .iter()
        .find(|(_, _, _, _, clen)| clen.is_some_and(|c| c >= 2))
        .and_then(|(_, _, _, s, clen)| {
            clen.map(|content_length| StreamProbeTarget {
                url: s.url.clone(),
                content_length,
            })
        });

    let video_streams: Vec<VideoStream> = parsed_videos.into_iter().map(|(s, _)| s).collect();
    let audio_streams: Vec<AudioStream> =
        parsed_audios.into_iter().map(|(_, _, _, s, _)| s).collect();

    let captions = parse_captions_json(&root);
    let storyboard = root
        .pointer("/storyboards/playerStoryboardSpecRenderer/spec")
        .and_then(Value::as_str)
        .and_then(|raw| parse_storyboard_spec(raw, duration_secs));

    let playability = derive_playability(
        &playability_status,
        playability_reason.as_deref(),
        &video_streams,
        &audio_streams,
        hls_manifest_url.is_some(),
        sd,
    );

    let metadata = DirectPlayerMetadata {
        title: vd
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        channel_id: vd
            .and_then(|v| v.get("channelId"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        channel_name: vd
            .and_then(|v| v.get("author"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        description: vd
            .and_then(|v| v.get("shortDescription"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        duration_secs,
        view_count,
        thumbnail_url,
        is_live,
        playability,
    };

    let manifest = StreamManifest {
        video_id: resolved_id,
        video_streams,
        audio_streams,
        hls_manifest_url,
        captions,
        storyboard,
        expires_at_unix,
        stream_user_agent: Some(client_kind.user_agent().to_owned()),
    };

    Ok(ParsedInnerTubePlayer {
        playability_status,
        playability_reason,
        manifest,
        metadata,
        video_probe_target,
        audio_probe_target,
    })
}

/// Merges supplementary metadata from a [`DirectPlayerMetadata`] payload into an existing
/// [`VideoDetails`] struct (filling missing duration, verified thumbnail URL, live status, and
/// playability).
pub fn merge_direct_metadata_into_details(details: &mut VideoDetails, meta: &DirectPlayerMetadata) {
    if details.summary.duration_secs.is_none() && meta.duration_secs.is_some() {
        details.summary.duration_secs = meta.duration_secs;
    }
    if let Some(ref thumb) = meta.thumbnail_url {
        details.summary.thumbnail_url = Some(thumb.clone());
    }
    if meta.is_live {
        details.summary.is_live = true;
        details.summary.kind = FeedKind::Live;
    }
    if meta.playability != VideoPlayability::Playable {
        details.playability = meta.playability.clone();
    }
}

/// Builds a fallback [`VideoDetails`] record directly from [`DirectPlayerMetadata`] when the
/// separate `/next` metadata endpoint is unavailable.
///
/// # Errors
/// Returns [`MediaError::Parse`] if a valid channel ID cannot be constructed.
pub fn details_from_direct_metadata(
    meta: &DirectPlayerMetadata,
    video_id: &VideoId,
) -> Result<VideoDetails, MediaError> {
    let channel_id = meta
        .channel_id
        .as_deref()
        .and_then(|id| ChannelId::try_new(id).ok())
        .or_else(|| ChannelId::try_new("UCunknown").ok())
        .ok_or_else(|| MediaError::Parse("invalid fallback channel id".to_owned()))?;
    let thumbnail_url = meta.thumbnail_url.clone().or_else(|| {
        Some(format!(
            "https://i.ytimg.com/vi/{}/hqdefault.jpg",
            video_id.as_str()
        ))
    });

    Ok(VideoDetails {
        summary: VideoSummary {
            id: video_id.clone(),
            title: meta
                .title
                .clone()
                .unwrap_or_else(|| video_id.as_str().to_owned()),
            channel_id,
            channel_name: meta
                .channel_name
                .clone()
                .unwrap_or_else(|| "Unknown Channel".to_owned()),
            duration_secs: meta.duration_secs,
            view_count: meta.view_count,
            published_unix: None,
            thumbnail_url,
            kind: if meta.is_live {
                FeedKind::Live
            } else {
                FeedKind::Videos
            },
            is_live: meta.is_live,
            is_upcoming: false,
        },
        description: meta.description.clone().unwrap_or_default(),
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability: meta.playability.clone(),
        related: Vec::new(),
    })
}

fn collect_format_json(
    fmt: &Value,
    has_audio: bool,
    videos: &mut Vec<(VideoStream, Option<u64>)>,
    audios: &mut Vec<(u8, bool, u8, AudioStream, Option<u64>)>,
) {
    let Some(url) = fmt
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    let Some(mime_raw) = fmt
        .get("mimeType")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
    else {
        return;
    };

    let content_length =
        parse_u64_field(fmt, "contentLength").or_else(|| extract_clen_from_url(url));
    let bitrate_bps = parse_u64_field(fmt, "averageBitrate")
        .unwrap_or(0)
        .max(parse_u64_field(fmt, "bitrate").unwrap_or(0));

    let lower_mime = mime_raw.to_ascii_lowercase();
    if lower_mime.starts_with("video/") {
        let height = fmt
            .get("height")
            .and_then(Value::as_u64)
            .and_then(|h| u32::try_from(h).ok())
            .unwrap_or(0);
        if height == 0 {
            return;
        }
        let explicit_fps = fmt
            .get("fps")
            .and_then(Value::as_u64)
            .and_then(|f| u32::try_from(f).ok())
            .unwrap_or(0);
        let quality_label = fmt
            .get("qualityLabel")
            .and_then(Value::as_str)
            .unwrap_or("");
        let fps = infer_fps_from_label(explicit_fps, quality_label);
        let transfer = fmt
            .pointer("/colorInfo/transferCharacteristics")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_hdr = quality_label.to_ascii_uppercase().contains("HDR")
            || transfer.contains("SMPTEST2084")
            || transfer.contains("ARIB_STD_B67");

        videos.push((
            VideoStream {
                url: url.to_owned(),
                mime_type: mime_raw.to_owned(),
                height,
                fps,
                bitrate_bps,
                is_hdr,
                has_audio,
            },
            content_length,
        ));
    } else if lower_mime.starts_with("audio/") && !has_audio {
        let (priority, is_default, language, track_name) = parse_audio_track_info(fmt);
        let mp4_rank: u8 = if lower_mime.contains("audio/mp4") || lower_mime.contains("mp4a") {
            0
        } else {
            1
        };
        audios.push((
            priority,
            is_default,
            mp4_rank,
            AudioStream {
                url: url.to_owned(),
                mime_type: mime_raw.to_owned(),
                bitrate_bps,
                language,
                track_name,
            },
            content_length,
        ));
    }
}

fn parse_audio_track_info(fmt: &Value) -> (u8, bool, Option<String>, Option<String>) {
    let Some(track) = fmt.get("audioTrack") else {
        return (0, true, None, None);
    };
    let raw_id = track
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let (lang_part, role_suffix) = match raw_id.split_once('.') {
        Some((l, s)) => (l.trim(), Some(s.trim())),
        None => (raw_id, None),
    };
    let language = (!lang_part.is_empty()).then(|| lang_part.to_owned());

    let display_name = track
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let lower_name = display_name.to_ascii_lowercase();
    let is_default = track
        .get("audioIsDefault")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let priority: u8 = if lower_name.contains("original") || role_suffix == Some("4") {
        0
    } else if lower_name.contains("descriptive") || role_suffix == Some("3") {
        5
    } else if lower_name.contains("auto-dub")
        || lower_name.contains("auto dub")
        || lower_name.contains("dubbedauto")
        || role_suffix == Some("10")
    {
        4
    } else if lower_name.contains("dubbed") || role_suffix == Some("2") {
        3
    } else if is_default {
        1
    } else {
        2
    };

    let formatted_name = match priority {
        0 if !lower_name.contains("original") => {
            if display_name.is_empty() {
                Some("Original".to_owned())
            } else {
                Some(format!("{display_name} (Original)"))
            }
        }
        4 if !lower_name.contains("auto") && !lower_name.contains("dub") => {
            if display_name.is_empty() {
                Some("Auto-dubbed".to_owned())
            } else {
                Some(format!("{display_name} (Auto-dubbed)"))
            }
        }
        3 if !lower_name.contains("dub") => {
            if display_name.is_empty() {
                Some("Dubbed".to_owned())
            } else {
                Some(format!("{display_name} (Dubbed)"))
            }
        }
        5 if !lower_name.contains("descriptive") => {
            if display_name.is_empty() {
                Some("Descriptive".to_owned())
            } else {
                Some(format!("{display_name} (Descriptive)"))
            }
        }
        _ => (!display_name.is_empty()).then(|| display_name.to_owned()),
    };

    (priority, is_default, language, formatted_name)
}

fn parse_captions_json(root: &Value) -> Vec<CaptionTrack> {
    let Some(tracks) = root
        .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(tracks.len());
    for tr in tracks {
        let Some(url) = tr
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
        else {
            continue;
        };
        let lang_code = tr
            .get("languageCode")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("und");
        let label = tr
            .get("name")
            .map(extract_yt_text_json)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| lang_code.to_owned());
        let is_auto_generated = tr.get("kind").and_then(Value::as_str) == Some("asr");
        out.push(CaptionTrack {
            language_code: lang_code.to_owned(),
            label,
            url: url.to_owned(),
            is_auto_generated,
        });
    }
    out
}

/// Parses a pipe-delimited YouTube `playerStoryboardSpecRenderer.spec` string into the
/// highest-resolution [`StoryboardSpec`].
#[must_use]
pub fn parse_storyboard_spec(raw: &str, duration_secs: Option<u64>) -> Option<StoryboardSpec> {
    let mut parts = raw.split('|');
    let base_url = parts.next()?.trim();
    if base_url.is_empty() {
        return None;
    }

    let mut best: Option<(u32, StoryboardSpec)> = None;
    for (level_idx, level) in parts.enumerate() {
        let fields: Vec<&str> = level.split('#').collect();
        if fields.len() < 8 {
            continue;
        }
        let Ok(frame_width) = fields[0].parse::<u32>() else {
            continue;
        };
        let Ok(frame_height) = fields[1].parse::<u32>() else {
            continue;
        };
        let Ok(frame_count) = fields[2].parse::<u32>() else {
            continue;
        };
        let Ok(cols) = fields[3].parse::<u32>() else {
            continue;
        };
        let Ok(rows) = fields[4].parse::<u32>() else {
            continue;
        };
        let parsed_interval = fields[5].parse::<u32>().unwrap_or(0);
        let name = fields[6];
        let sigh = fields[7];

        let interval_ms = if parsed_interval > 0 {
            parsed_interval
        } else if let Some(dur) = duration_secs.filter(|&d| d > 0 && frame_count > 0) {
            u32::try_from(dur.saturating_mul(1000) / u64::from(frame_count))
                .unwrap_or(1_000)
                .max(1)
        } else {
            2_000
        };

        let mut template = base_url.replace("$L", &level_idx.to_string());
        template = template.replace("$N", name);
        if !sigh.is_empty() {
            let sep = if template.contains('?') { '&' } else { '?' };
            template.push(sep);
            template.push_str("sigh=");
            template.push_str(sigh);
        }

        let spec = StoryboardSpec {
            template_url: template,
            frame_width,
            frame_height,
            cols,
            rows,
            interval_ms,
        };
        let area = frame_width.saturating_mul(frame_height);
        if best
            .as_ref()
            .is_none_or(|(best_area, _)| area >= *best_area)
        {
            best = Some((area, spec));
        }
    }
    best.map(|(_, spec)| spec)
}

fn extract_clen_from_url(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "clen"
            && let Ok(val) = v.parse::<u64>()
        {
            return Some(val);
        }
    }
    None
}

fn parse_u64_field(obj: &Value, key: &str) -> Option<u64> {
    let val = obj.get(key)?;
    val.as_u64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn extract_yt_text_json(val: &Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(Value::as_str) {
        return simple.to_owned();
    }
    if let Some(runs) = val.get("runs").and_then(Value::as_array) {
        let mut out = String::new();
        for run in runs {
            if let Some(text) = run.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        return out;
    }
    String::new()
}

fn pick_best_thumbnail_json(thumbs: &[Value]) -> Option<String> {
    thumbs
        .iter()
        .filter_map(|t| {
            let url = t
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| !u.is_empty())?;
            let w = t.get("width").and_then(Value::as_u64).unwrap_or(0);
            let h = t.get("height").and_then(Value::as_u64).unwrap_or(0);
            Some((w.saturating_mul(h), normalize_thumbnail_url(url)))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, url)| url)
}

fn extract_playability_reason(root: &Value) -> Option<String> {
    root.pointer("/playabilityStatus/reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let msg = root
                .pointer("/playabilityStatus/errorScreen/playerErrorMessageRenderer/reason")
                .map(extract_yt_text_json)
                .unwrap_or_default();
            (!msg.trim().is_empty()).then_some(msg)
        })
}

fn derive_playability(
    status: &str,
    reason: Option<&str>,
    video_streams: &[VideoStream],
    audio_streams: &[AudioStream],
    has_hls: bool,
    sd: Option<&Value>,
) -> VideoPlayability {
    let has_streams = !video_streams.is_empty() || !audio_streams.is_empty() || has_hls;
    if status == "OK" {
        if !has_streams
            && sd
                .and_then(|s| s.get("drmFamilies"))
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty())
        {
            return VideoPlayability::DrmProtected;
        }
        return VideoPlayability::Playable;
    }
    let reason_lower = reason.unwrap_or("").to_ascii_lowercase();
    if reason_lower.contains("private") {
        VideoPlayability::Private
    } else if reason_lower.contains("member") || reason_lower.contains("paid") {
        VideoPlayability::MembersOnly
    } else {
        VideoPlayability::Unavailable {
            reason: reason.unwrap_or(status).to_owned(),
        }
    }
}

fn is_bot_check_login_required(parsed: &ParsedInnerTubePlayer) -> bool {
    if parsed.playability_status != "LOGIN_REQUIRED" {
        return false;
    }
    let lower = parsed
        .playability_reason
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    lower.contains("not a bot") || lower.contains("confirm you")
}

fn is_hard_private_or_deleted(parsed: &ParsedInnerTubePlayer) -> bool {
    let lower = parsed
        .playability_reason
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    lower.contains("private video")
        || lower.contains("this video is private")
        || lower.contains("has been removed")
        || lower.contains("members-only")
        || lower.contains("channel's members")
}

fn map_playability_error(parsed: &ParsedInnerTubePlayer) -> MediaError {
    let detail = parsed
        .playability_reason
        .as_deref()
        .unwrap_or(&parsed.playability_status);
    let lower = detail.to_ascii_lowercase();
    if lower.contains("not a bot") || lower.contains("too many requests") {
        MediaError::RateLimited(detail.to_owned())
    } else if lower.contains("unavailable") && lower.contains("anymore") {
        MediaError::NotFound(detail.to_owned())
    } else {
        MediaError::Unavailable(detail.to_owned())
    }
}

fn merge_missing_metadata(
    target: &mut DirectPlayerMetadata,
    source: Option<&DirectPlayerMetadata>,
) {
    let Some(src) = source else {
        return;
    };
    if target.title.is_none() {
        target.title = src.title.clone();
    }
    if target.channel_id.is_none() {
        target.channel_id = src.channel_id.clone();
    }
    if target.channel_name.is_none() {
        target.channel_name = src.channel_name.clone();
    }
    if target.description.is_none() {
        target.description = src.description.clone();
    }
    if target.duration_secs.is_none() {
        target.duration_secs = src.duration_secs;
    }
    if target.view_count.is_none() {
        target.view_count = src.view_count;
    }
    if target.thumbnail_url.is_none() {
        target.thumbnail_url = src.thumbnail_url.clone();
    }
}
