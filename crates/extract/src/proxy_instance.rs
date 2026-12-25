//! Optional self-hosted privacy proxy instance client (REST API v1 compatible) with
//! multi-instance list, latency health check, and automatic failover.

use std::sync::Mutex;
use std::time::Instant;

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelDetails, ChannelId, ChannelSummary, Comment, FeedItem,
    FeedKind, MediaError, MediaSource, PlaylistEntry, PlaylistId, PlaylistSummary,
    SearchDateFilter, SearchDurationFilter, SearchFeatureFilter, SearchFilters, SearchResultItem,
    SearchResults, SearchSortOrder, SearchTypeFilter, StreamManifest, VideoDetails, VideoId,
    VideoPlayability, VideoStream, VideoSummary,
};
use serde::{Deserialize, Serialize};

/// Health probe outcome for a single self-hosted proxy instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceHealth {
    /// Normalized instance base URL without trailing slash.
    pub base_url: String,
    /// Whether the instance answered `/api/v1/stats` cleanly.
    pub healthy: bool,
    /// Measured round-trip latency in milliseconds (`None` if unhealthy).
    pub latency_ms: Option<u64>,
    /// Optional software version or diagnostic error message.
    pub detail: Option<String>,
}

/// Self-hosted Invidious-compatible REST API v1 client supporting an ordered instance list,
/// latency health checks, and transparent failover across instances.
#[derive(Debug)]
pub struct ProxyInstanceClient {
    instances: Mutex<Vec<String>>,
    agent: ureq::Agent,
}

impl ProxyInstanceClient {
    /// Creates a client from one or more self-hosted instance base URLs.
    #[must_use]
    pub fn new(instance_urls: Vec<String>, agent: ureq::Agent) -> Self {
        let normalized: Vec<String> = instance_urls
            .into_iter()
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| !u.is_empty())
            .collect();
        Self {
            instances: Mutex::new(normalized),
            agent,
        }
    }

    /// Returns the currently configured ordered list of instance URLs.
    #[must_use]
    pub fn instances(&self) -> Vec<String> {
        self.instances
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Creates a lightweight pool handle sharing the underlying keep-alive HTTP agent.
    #[must_use]
    pub fn clone_pool(&self) -> Self {
        Self::new(self.instances(), self.agent.clone())
    }

    /// Returns `true` if at least one proxy instance URL is configured.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        !self.instances().is_empty()
    }

    /// Probes every configured instance's `/api/v1/stats` endpoint, sorts healthy instances by
    /// lowest latency first inside the pool, and returns the full health table.
    #[must_use]
    pub fn probe_and_rank_instances(&self) -> Vec<InstanceHealth> {
        let urls = self.instances();
        let mut results: Vec<InstanceHealth> = urls
            .into_iter()
            .map(|base_url| probe_single_instance(&self.agent, base_url))
            .collect();

        results.sort_by(|a, b| match (a.healthy, b.healthy) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (true, true) => a.latency_ms.cmp(&b.latency_ms),
            (false, false) => a.base_url.cmp(&b.base_url),
        });

        let ranked: Vec<String> = results.iter().map(|r| r.base_url.clone()).collect();
        if let Ok(mut guard) = self.instances.lock() {
            *guard = ranked;
        }
        results
    }

    /// Fetches trending videos from `/api/v1/trending`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all instances fail or return malformed JSON.
    pub fn fetch_trending(&self, region: Option<&str>) -> Result<Vec<VideoSummary>, MediaError> {
        let path = match region {
            Some(r) if !r.trim().is_empty() => format!("/api/v1/trending?region={}", r.trim()),
            _ => "/api/v1/trending".to_owned(),
        };
        let body = self.get_with_failover(&path)?;
        let items: Vec<WireVideoCard> = serde_json::from_str(&body)
            .map_err(|err| MediaError::Parse(format!("proxy trending parse error: {err}")))?;
        Ok(items.into_iter().filter_map(map_wire_video_card).collect())
    }

    /// Fetches popular discovery videos from `/api/v1/popular`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all instances fail or return malformed JSON.
    pub fn fetch_popular(&self) -> Result<Vec<VideoSummary>, MediaError> {
        let body = self.get_with_failover("/api/v1/popular")?;
        let items: Vec<WireVideoCard> = serde_json::from_str(&body)
            .map_err(|err| MediaError::Parse(format!("proxy popular parse error: {err}")))?;
        Ok(items.into_iter().filter_map(map_wire_video_card).collect())
    }

    fn get_with_failover(&self, path_and_query: &str) -> Result<String, MediaError> {
        let instances = self.instances();
        if instances.is_empty() {
            return Err(MediaError::BackendUnavailable(
                "no self-hosted proxy instance configured".to_owned(),
            ));
        }

        let mut last_error = None;
        for base in &instances {
            let url = format!("{base}{path_and_query}");
            match self.agent.get(&url).call() {
                Ok(mut resp) => {
                    return resp
                        .body_mut()
                        .read_to_string()
                        .map_err(|err| MediaError::Network(err.to_string()));
                }
                Err(ureq::Error::StatusCode(404)) => {
                    return Err(MediaError::NotFound(format!(
                        "resource not found at {path_and_query}"
                    )));
                }
                Err(ureq::Error::StatusCode(429)) => {
                    last_error = Some(MediaError::RateLimited(format!(
                        "instance {base} rate limited"
                    )));
                }
                Err(err) => {
                    last_error = Some(MediaError::Network(format!(
                        "instance {base} request failed: {err}"
                    )));
                }
            }
        }

        Err(last_error.unwrap_or_else(|| {
            MediaError::BackendUnavailable("all proxy instances failed".to_owned())
        }))
    }
}

impl MediaSource for ProxyInstanceClient {
    fn source_name(&self) -> &'static str {
        "self-hosted-proxy"
    }

    fn fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        let path = format!("/api/v1/videos/{}", video_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (details, _) = parse_proxy_video_json(&body, video_id)?;
        Ok(details)
    }

    fn resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        let path = format!("/api/v1/videos/{}", video_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (_, manifest) = parse_proxy_video_json(&body, video_id)?;
        Ok(manifest)
    }

    fn fetch_channel_details(&self, channel_id: &ChannelId) -> Result<ChannelDetails, MediaError> {
        let path = format!("/api/v1/channels/{}", channel_id.as_str());
        let body = self.get_with_failover(&path)?;
        parse_proxy_channel_json(&body, channel_id)
    }

    fn fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        let tab = match kind {
            FeedKind::Videos => "videos",
            FeedKind::Shorts => "shorts",
            FeedKind::Live => "streams",
            FeedKind::Posts => {
                return Err(MediaError::BackendUnavailable(
                    "proxy api v1 posts feed requires separate endpoint".to_owned(),
                ));
            }
        };
        let path = format!("/api/v1/channels/{}/{tab}", channel_id.as_str());
        let body = self.get_with_failover(&path)?;
        let cards = parse_proxy_channel_videos_json(&body)?;
        Ok(cards
            .into_iter()
            .filter_map(map_wire_video_card)
            .map(|mut video| {
                video.kind = kind;
                FeedItem {
                    video,
                    feed_kind: kind,
                }
            })
            .collect())
    }

    fn search(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        let page: u32 = continuation.and_then(|c| c.parse().ok()).unwrap_or(1);
        let path = build_proxy_search_path(query, filters, page);
        let body = self.get_with_failover(&path)?;
        let raw_items: Vec<serde_json::Value> = serde_json::from_str(&body)
            .map_err(|err| MediaError::Parse(format!("proxy search parse error: {err}")))?;

        let mut items = Vec::with_capacity(raw_items.len());
        for val in raw_items {
            match val.get("type").and_then(serde_json::Value::as_str) {
                Some("channel") => {
                    if let Ok(ch) = serde_json::from_value::<WireChannelCard>(val)
                        && let Some(summary) = map_wire_channel_card(ch)
                    {
                        items.push(SearchResultItem::Channel(summary));
                    }
                }
                Some("playlist") => {
                    if let Ok(pl) = serde_json::from_value::<WirePlaylistCard>(val)
                        && let Some(summary) = map_wire_playlist_card(pl)
                    {
                        items.push(SearchResultItem::Playlist(summary));
                    }
                }
                _ => {
                    if let Ok(v) = serde_json::from_value::<WireVideoCard>(val)
                        && let Some(summary) = map_wire_video_card(v)
                    {
                        items.push(SearchResultItem::Video(summary));
                    }
                }
            }
        }

        let next_cont = if items.is_empty() {
            None
        } else {
            Some((page + 1).to_string())
        };
        Ok(SearchResults {
            query: query.to_owned(),
            items,
            continuation: next_cont,
        })
    }

    fn fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        let path = format!("/api/v1/playlists/{}", playlist_id.as_str());
        let body = self.get_with_failover(&path)?;
        parse_proxy_playlist_json(&body, playlist_id)
    }

    fn fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        let path = match continuation {
            Some(c) if !c.trim().is_empty() => format!(
                "/api/v1/comments/{}?continuation={}",
                video_id.as_str(),
                percent_encode_query(c.trim())
            ),
            _ => format!("/api/v1/comments/{}", video_id.as_str()),
        };
        let body = self.get_with_failover(&path)?;
        parse_proxy_comments_json(&body)
    }
}

fn probe_single_instance(agent: &ureq::Agent, base_url: String) -> InstanceHealth {
    let url = format!("{base_url}/api/v1/stats");
    let started = Instant::now();
    match agent.get(&url).call() {
        Ok(mut resp) => {
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let detail = resp
                .body_mut()
                .read_to_string()
                .ok()
                .and_then(|txt| serde_json::from_str::<serde_json::Value>(&txt).ok())
                .and_then(|v| {
                    v.get("software")
                        .and_then(|s| s.get("version"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                });
            InstanceHealth {
                base_url,
                healthy: true,
                latency_ms: Some(latency_ms),
                detail,
            }
        }
        Err(err) => InstanceHealth {
            base_url,
            healthy: false,
            latency_ms: None,
            detail: Some(err.to_string()),
        },
    }
}

/// Builds the REST API v1 search path and query parameters for `filters`.
#[must_use]
pub fn build_proxy_search_path(query: &str, filters: &SearchFilters, page: u32) -> String {
    let mut path = format!(
        "/api/v1/search?q={}&page={}",
        percent_encode_query(query),
        page.max(1)
    );
    let kind_str = match filters.kind {
        SearchTypeFilter::All => "all",
        SearchTypeFilter::Video | SearchTypeFilter::Shorts => "video",
        SearchTypeFilter::Channel => "channel",
        SearchTypeFilter::Playlist => "playlist",
    };
    path.push_str("&type=");
    path.push_str(kind_str);

    let sort_str = match filters.sort {
        SearchSortOrder::Relevance => "relevance",
        SearchSortOrder::UploadDate => "date",
        SearchSortOrder::ViewCount => "views",
        SearchSortOrder::Rating => "rating",
    };
    path.push_str("&sort=");
    path.push_str(sort_str);

    if let Some(date_str) = match filters.date {
        SearchDateFilter::Any => None,
        SearchDateFilter::LastHour => Some("hour"),
        SearchDateFilter::Today => Some("today"),
        SearchDateFilter::ThisWeek => Some("week"),
        SearchDateFilter::ThisMonth => Some("month"),
        SearchDateFilter::ThisYear => Some("year"),
    } {
        path.push_str("&date=");
        path.push_str(date_str);
    }

    if let Some(dur_str) = match filters.duration {
        SearchDurationFilter::Any => None,
        SearchDurationFilter::Short => Some("short"),
        SearchDurationFilter::Medium => Some("medium"),
        SearchDurationFilter::Long => Some("long"),
    } {
        path.push_str("&duration=");
        path.push_str(dur_str);
    }

    if !filters.features.is_empty() {
        let feats: Vec<&str> = filters
            .features
            .iter()
            .map(|f| match f {
                SearchFeatureFilter::Live => "live",
                SearchFeatureFilter::FourK => "4k",
                SearchFeatureFilter::Hd => "hd",
                SearchFeatureFilter::Subtitles => "subtitles",
                SearchFeatureFilter::CreativeCommons => "creative_commons",
                SearchFeatureFilter::Hdr => "hdr",
            })
            .collect();
        path.push_str("&features=");
        path.push_str(&feats.join(","));
    }

    path
}

#[derive(Debug, Deserialize)]
struct WireThumbnail {
    url: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

#[derive(Debug, Deserialize)]
struct WireVideoDetail {
    #[serde(rename = "videoId", default)]
    video_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(rename = "authorVerified", default)]
    author_verified: bool,
    #[serde(rename = "authorThumbnails", default)]
    author_thumbnails: Vec<WireThumbnail>,
    #[serde(rename = "videoThumbnails", default)]
    video_thumbnails: Vec<WireThumbnail>,
    #[serde(rename = "lengthSeconds", default)]
    length_seconds: Option<u64>,
    #[serde(rename = "viewCount", default)]
    view_count: Option<u64>,
    #[serde(rename = "likeCount", default)]
    like_count: Option<u64>,
    #[serde(default)]
    published: Option<i64>,
    #[serde(rename = "liveNow", default)]
    live_now: bool,
    #[serde(rename = "isUpcoming", default)]
    is_upcoming: bool,
    #[serde(rename = "hlsUrl", default)]
    hls_url: Option<String>,
    #[serde(rename = "formatStreams", default)]
    format_streams: Vec<WireFormatStream>,
    #[serde(rename = "adaptiveFormats", default)]
    adaptive_formats: Vec<WireAdaptiveFormat>,
    #[serde(default)]
    captions: Vec<WireCaption>,
    #[serde(rename = "recommendedVideos", default)]
    recommended_videos: Vec<WireVideoCard>,
}

#[derive(Debug, Deserialize)]
struct WireFormatStream {
    url: String,
    #[serde(rename = "type", default)]
    mime_type: String,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(rename = "qualityLabel", default)]
    quality_label: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    fps: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct WireAdaptiveFormat {
    url: String,
    #[serde(rename = "type", default)]
    mime_type: String,
    #[serde(default)]
    bitrate: Option<serde_json::Value>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(rename = "qualityLabel", default)]
    quality_label: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    fps: Option<serde_json::Value>,
    #[serde(rename = "audioQuality", default)]
    audio_quality: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireCaption {
    #[serde(default)]
    label: String,
    #[serde(rename = "language_code", alias = "languageCode", default)]
    language_code: String,
    #[serde(default)]
    url: String,
}

#[derive(Debug, Deserialize)]
struct WireVideoCard {
    #[serde(rename = "videoId", default)]
    video_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(rename = "lengthSeconds", default)]
    length_seconds: Option<u64>,
    #[serde(rename = "viewCount", default)]
    view_count: Option<u64>,
    #[serde(default)]
    published: Option<i64>,
    #[serde(rename = "liveNow", default)]
    live_now: bool,
    #[serde(rename = "isUpcoming", default)]
    is_upcoming: bool,
    #[serde(rename = "videoThumbnails", default)]
    video_thumbnails: Vec<WireThumbnail>,
}

#[derive(Debug, Deserialize)]
struct WireChannelCard {
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorHandle", default)]
    author_handle: Option<String>,
    #[serde(rename = "subCount", default)]
    sub_count: Option<u64>,
    #[serde(rename = "authorVerified", default)]
    author_verified: bool,
    #[serde(rename = "authorThumbnails", default)]
    author_thumbnails: Vec<WireThumbnail>,
}

#[derive(Debug, Deserialize)]
struct WireChannelDetail {
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "subCount", default)]
    sub_count: Option<u64>,
    #[serde(rename = "authorVerified", default)]
    author_verified: bool,
    #[serde(rename = "authorThumbnails", default)]
    author_thumbnails: Vec<WireThumbnail>,
    #[serde(rename = "authorBanners", default)]
    author_banners: Vec<WireThumbnail>,
}

#[derive(Debug, Deserialize)]
struct WirePlaylistCard {
    #[serde(rename = "playlistId", default)]
    playlist_id: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "videoCount", default)]
    video_count: usize,
    #[serde(rename = "playlistThumbnail", default)]
    playlist_thumbnail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WirePlaylistDetail {
    #[serde(rename = "playlistId", default)]
    playlist_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "videoCount", default)]
    video_count: usize,
    #[serde(rename = "playlistThumbnail", default)]
    playlist_thumbnail: Option<String>,
    #[serde(default)]
    videos: Vec<WireVideoCard>,
}

#[derive(Debug, Deserialize)]
struct WireCommentsResponse {
    #[serde(default)]
    comments: Vec<WireComment>,
    #[serde(default)]
    continuation: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireComment {
    #[serde(rename = "commentId", default)]
    comment_id: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorId", default)]
    author_id: Option<String>,
    #[serde(rename = "authorThumbnails", default)]
    author_thumbnails: Vec<WireThumbnail>,
    #[serde(default)]
    content: String,
    #[serde(rename = "publishedText", default)]
    published_text: String,
    #[serde(rename = "likeCount", default)]
    like_count: u64,
    #[serde(rename = "isPinned", default)]
    is_pinned: bool,
    #[serde(rename = "creatorHeart", default)]
    creator_heart: Option<serde_json::Value>,
    #[serde(default)]
    replies: Option<WireCommentReplies>,
}

#[derive(Debug, Deserialize)]
struct WireCommentReplies {
    #[serde(rename = "replyCount", default)]
    reply_count: u64,
}

/// Parses a REST API v1 `/api/v1/videos/{id}` JSON response into canonical models.
///
/// # Errors
/// Returns [`MediaError::Parse`] if JSON decoding fails.
pub fn parse_proxy_video_json(
    json: &str,
    fallback_id: &VideoId,
) -> Result<(VideoDetails, StreamManifest), MediaError> {
    let doc: WireVideoDetail = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("proxy video json error: {err}")))?;

    let video_id = VideoId::try_new(&doc.video_id).unwrap_or_else(|_| fallback_id.clone());
    let channel_id = ChannelId::try_new(&doc.author_id)
        .map_err(|err| MediaError::Parse(format!("proxy video missing channel id: {err}")))?;

    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();

    for fmt in doc.format_streams {
        let label = fmt.quality_label.as_deref().or(fmt.resolution.as_deref());
        let is_hdr = label.is_some_and(|l| l.to_ascii_uppercase().contains("HDR"));
        video_streams.push(VideoStream {
            url: fmt.url,
            mime_type: enrich_proxy_video_mime(fmt.mime_type, fmt.encoding.as_deref()),
            height: parse_resolution_height(label),
            fps: parse_json_fps(fmt.fps.as_ref(), label),
            bitrate_bps: 0,
            is_hdr,
            has_audio: true,
        });
    }

    for fmt in doc.adaptive_formats {
        let bitrate = parse_json_u64(fmt.bitrate.as_ref());
        if fmt.mime_type.starts_with("audio/") || fmt.audio_quality.is_some() {
            audio_streams.push(AudioStream {
                url: fmt.url,
                mime_type: fmt.mime_type,
                bitrate_bps: bitrate,
                language: None,
                track_name: fmt.audio_quality,
            });
        } else {
            let label = fmt.quality_label.as_deref().or(fmt.resolution.as_deref());
            let is_hdr = label.is_some_and(|l| l.to_ascii_uppercase().contains("HDR"));
            video_streams.push(VideoStream {
                url: fmt.url,
                mime_type: enrich_proxy_video_mime(fmt.mime_type, fmt.encoding.as_deref()),
                height: parse_resolution_height(label),
                fps: parse_json_fps(fmt.fps.as_ref(), label),
                bitrate_bps: bitrate,
                is_hdr,
                has_audio: false,
            });
        }
    }

    video_streams.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
    });
    audio_streams.sort_by_key(|a| std::cmp::Reverse(a.bitrate_bps));

    let captions = doc
        .captions
        .into_iter()
        .filter(|c| !c.url.trim().is_empty())
        .map(|c| CaptionTrack {
            language_code: c.language_code,
            label: c.label,
            url: c.url,
            is_auto_generated: false,
        })
        .collect();

    let summary = VideoSummary {
        id: video_id.clone(),
        title: doc.title,
        channel_id,
        channel_name: doc.author,
        duration_secs: doc.length_seconds,
        view_count: doc.view_count,
        published_unix: doc.published,
        thumbnail_url: best_wire_thumb(&doc.video_thumbnails),
        kind: if doc.live_now {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live: doc.live_now,
        is_upcoming: doc.is_upcoming,
    };

    let details = VideoDetails {
        summary,
        description: doc.description,
        like_count: doc.like_count,
        channel_verified: doc.author_verified,
        channel_avatar_url: best_wire_thumb(&doc.author_thumbnails),
        chapters: Vec::new(),
        playability: if doc.is_upcoming {
            VideoPlayability::UpcomingPremiere {
                scheduled_unix: doc.published,
            }
        } else {
            VideoPlayability::Playable
        },
        related: doc
            .recommended_videos
            .into_iter()
            .filter_map(map_wire_video_card)
            .collect(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url: doc.hls_url,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    Ok((details, manifest))
}

fn parse_proxy_channel_json(
    json: &str,
    fallback_id: &ChannelId,
) -> Result<ChannelDetails, MediaError> {
    let doc: WireChannelDetail = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("proxy channel json error: {err}")))?;
    let id = ChannelId::try_new(&doc.author_id).unwrap_or_else(|_| fallback_id.clone());
    Ok(ChannelDetails {
        summary: ChannelSummary {
            id,
            name: doc.author,
            handle: None,
            avatar_url: best_wire_thumb(&doc.author_thumbnails),
            subscriber_count: doc.sub_count,
            is_verified: doc.author_verified,
        },
        description: doc.description,
        banner_url: best_wire_thumb(&doc.author_banners),
        country: None,
    })
}

fn parse_proxy_channel_videos_json(json: &str) -> Result<Vec<WireVideoCard>, MediaError> {
    // Support both raw JSON arrays and `{ "videos": [...] }` wrappers returned by newer API v1 builds.
    if let Ok(direct) = serde_json::from_str::<Vec<WireVideoCard>>(json) {
        return Ok(direct);
    }
    #[derive(Deserialize)]
    struct Wrapped {
        #[serde(default)]
        videos: Vec<WireVideoCard>,
    }
    let wrapped: Wrapped = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("proxy channel feed json error: {err}")))?;
    Ok(wrapped.videos)
}

fn parse_proxy_playlist_json(
    json: &str,
    fallback_id: &PlaylistId,
) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
    let doc: WirePlaylistDetail = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("proxy playlist json error: {err}")))?;
    let entries: Vec<PlaylistEntry> = doc
        .videos
        .into_iter()
        .enumerate()
        .filter_map(|(idx, card)| {
            let video = map_wire_video_card(card)?;
            Some(PlaylistEntry {
                entry_id: format!("{}:{idx}", video.id.as_str()),
                video,
                position: idx,
                added_at_unix: 0,
            })
        })
        .collect();
    let thumbnail_url = doc
        .playlist_thumbnail
        .as_deref()
        .map(crate::rustypipe_client::normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| entries.first().and_then(|e| e.video.thumbnail_url.clone()));
    let summary = PlaylistSummary {
        id: PlaylistId::try_new(&doc.playlist_id).unwrap_or_else(|_| fallback_id.clone()),
        title: doc.title,
        description: doc.description,
        item_count: doc.video_count.max(entries.len()),
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    };
    Ok((summary, entries))
}

fn parse_proxy_comments_json(json: &str) -> Result<(Vec<Comment>, Option<String>), MediaError> {
    let doc: WireCommentsResponse = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("proxy comments json error: {err}")))?;
    let comments = doc
        .comments
        .into_iter()
        .map(|c| Comment {
            id: c.comment_id,
            author: c.author,
            author_channel_id: c.author_id.and_then(|id| ChannelId::try_new(id).ok()),
            author_avatar_url: best_wire_thumb(&c.author_thumbnails),
            text: c.content,
            published_label: c.published_text,
            like_count: c.like_count,
            is_pinned: c.is_pinned,
            is_hearted: c.creator_heart.is_some(),
            reply_count: c.replies.map_or(0, |r| r.reply_count),
        })
        .collect();
    Ok((comments, doc.continuation))
}

fn map_wire_video_card(card: WireVideoCard) -> Option<VideoSummary> {
    let id = VideoId::try_new(&card.video_id).ok()?;
    let channel_id = ChannelId::try_new(&card.author_id)
        .ok()
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    Some(VideoSummary {
        id,
        title: card.title,
        channel_id,
        channel_name: card.author,
        duration_secs: card.length_seconds,
        view_count: card.view_count,
        published_unix: card.published,
        thumbnail_url: best_wire_thumb(&card.video_thumbnails),
        kind: if card.live_now {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live: card.live_now,
        is_upcoming: card.is_upcoming,
    })
}

fn map_wire_channel_card(card: WireChannelCard) -> Option<ChannelSummary> {
    let id = ChannelId::try_new(&card.author_id).ok()?;
    Some(ChannelSummary {
        id,
        name: card.author,
        handle: card.author_handle,
        avatar_url: best_wire_thumb(&card.author_thumbnails),
        subscriber_count: card.sub_count,
        is_verified: card.author_verified,
    })
}

fn map_wire_playlist_card(card: WirePlaylistCard) -> Option<PlaylistSummary> {
    let id = PlaylistId::try_new(&card.playlist_id).ok()?;
    let thumbnail_url = card
        .playlist_thumbnail
        .as_deref()
        .map(crate::rustypipe_client::normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    Some(PlaylistSummary {
        id,
        title: card.title,
        description: String::new(),
        item_count: card.video_count,
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn best_wire_thumb(thumbs: &[WireThumbnail]) -> Option<String> {
    thumbs
        .iter()
        .filter(|t| !t.url.trim().is_empty())
        .max_by_key(|t| t.width.saturating_mul(t.height))
        .map(|t| crate::rustypipe_client::normalize_thumbnail_url(&t.url))
}

fn enrich_proxy_video_mime(mime_type: String, encoding: Option<&str>) -> String {
    let trimmed = mime_type.trim();
    if trimmed.to_ascii_lowercase().contains("codecs=") {
        return trimmed.to_owned();
    }
    let Some(enc) = encoding.map(str::trim).filter(|e| !e.is_empty()) else {
        return trimmed.to_owned();
    };
    let lower = enc.to_ascii_lowercase();
    let canonical = if lower.contains("av1") || lower.contains("av01") {
        "av01"
    } else if lower.contains("vp9") || lower.contains("vp09") {
        "vp9"
    } else if lower.contains("h264") || lower.contains("h.264") || lower.contains("avc") {
        "avc1"
    } else {
        enc
    };
    let container = if trimmed.is_empty() {
        "video/mp4"
    } else {
        trimmed
    };
    format!("{container}; codecs=\"{canonical}\"")
}

fn parse_json_fps(val: Option<&serde_json::Value>, label: Option<&str>) -> u32 {
    let explicit = match val {
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite() && *f > 0.0)
                    .map(|f| f.round() as u32)
            })
            .unwrap_or(0),
        Some(serde_json::Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite() && *f > 0.0)
            .map_or(0, |f| f.round() as u32),
        _ => 0,
    };
    crate::rustypipe_client::infer_fps_from_label(explicit, label.unwrap_or(""))
}

fn parse_resolution_height(raw: Option<&str>) -> u32 {
    let Some(res) = raw else {
        return 0;
    };
    let digits: String = res.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

fn parse_json_u64(val: Option<&serde_json::Value>) -> u64 {
    match val {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}
