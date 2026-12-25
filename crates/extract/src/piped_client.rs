//! Optional self-hosted Piped REST API client with multi-instance failover, latency health
//! probes, and full [`MediaSource`] implementation alongside Invidious [`crate::ProxyInstanceClient`].

use std::sync::Mutex;
use std::time::Instant;

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelDetails, ChannelId, ChannelSummary, Chapter, Comment,
    FeedItem, FeedKind, MediaError, MediaSource, PlaylistEntry, PlaylistId, PlaylistSummary,
    SearchFilters, SearchResultItem, SearchResults, SearchTypeFilter, StreamManifest, VideoDetails,
    VideoId, VideoPlayability, VideoStream, VideoSummary,
};
use serde_json::Value;

use crate::proxy_instance::InstanceHealth;
use crate::rustypipe_client::{infer_fps_from_label, normalize_thumbnail_url};

/// Self-hosted Piped REST API client supporting an ordered instance pool, latency ranking, and
/// automatic multi-instance failover.
#[derive(Debug)]
pub struct PipedInstanceClient {
    instances: Mutex<Vec<String>>,
    agent: ureq::Agent,
}

impl PipedInstanceClient {
    /// Creates a Piped client from one or more self-hosted Piped API base URLs.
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

    /// Returns the currently configured ordered list of Piped instance base URLs.
    #[must_use]
    pub fn instances(&self) -> Vec<String> {
        self.instances
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Creates a lightweight pool clone sharing the underlying keep-alive HTTP agent.
    #[must_use]
    pub fn clone_pool(&self) -> Self {
        Self::new(self.instances(), self.agent.clone())
    }

    /// Returns `true` when at least one Piped instance URL is configured.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        !self.instances().is_empty()
    }

    /// Probes every configured Piped instance's `/trending?region=US` endpoint, ranks healthy
    /// instances fastest-first inside the pool, and returns the complete health table.
    #[must_use]
    pub fn probe_and_rank_instances(&self) -> Vec<InstanceHealth> {
        let urls = self.instances();
        let mut results: Vec<InstanceHealth> = urls
            .into_iter()
            .map(|base_url| probe_single_piped_instance(&self.agent, base_url))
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

    /// Fetches trending discovery videos from Piped `/trending`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all instances fail or return malformed JSON.
    pub fn fetch_trending(&self, region: Option<&str>) -> Result<Vec<VideoSummary>, MediaError> {
        let reg = region
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or("US");
        let path = format!("/trending?region={}", percent_encode(reg));
        let body = self.get_with_failover(&path)?;
        parse_piped_video_list_json(&body)
    }

    /// Fetches popular discovery videos (Piped serves regional popular feeds via `/trending`).
    ///
    /// # Errors
    /// Returns [`MediaError`] if all instances fail or return malformed JSON.
    pub fn fetch_popular(&self) -> Result<Vec<VideoSummary>, MediaError> {
        self.fetch_trending(None)
    }

    /// Fetches search autocomplete suggestions from Piped `/suggestions?query=...`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if all instances fail or return malformed JSON.
    pub fn search_suggestions(&self, query: &str) -> Result<Vec<String>, MediaError> {
        let path = format!("/suggestions?query={}", percent_encode(query.trim()));
        let body = self.get_with_failover(&path)?;
        let parsed: Value = serde_json::from_str(&body)
            .map_err(|err| MediaError::Parse(format!("piped suggestions parse error: {err}")))?;
        let Some(arr) = parsed.as_array() else {
            return Ok(Vec::new());
        };
        Ok(arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect())
    }

    fn get_with_failover(&self, path: &str) -> Result<String, MediaError> {
        let instances = self.instances();
        if instances.is_empty() {
            return Err(MediaError::BackendUnavailable(
                "no Piped proxy instances configured".to_owned(),
            ));
        }

        let mut last_err = None;
        for base in instances {
            let url = format!("{base}{path}");
            match self.agent.get(&url).call() {
                Ok(mut resp) => match resp.body_mut().read_to_string() {
                    Ok(body) => return Ok(body),
                    Err(err) => {
                        last_err = Some(MediaError::Network(format!(
                            "piped read error from {base}: {err}"
                        )));
                    }
                },
                Err(ureq::Error::StatusCode(404)) => {
                    return Err(MediaError::NotFound(format!(
                        "resource not found on piped instance {base}{path}"
                    )));
                }
                Err(ureq::Error::StatusCode(429)) => {
                    last_err = Some(MediaError::RateLimited(format!(
                        "piped instance {base} rate limited"
                    )));
                }
                Err(err) => {
                    last_err = Some(MediaError::Network(format!(
                        "piped instance {base} failed: {err}"
                    )));
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("all Piped instances failed".to_owned())
        }))
    }
}

impl MediaSource for PipedInstanceClient {
    fn source_name(&self) -> &'static str {
        "piped-instance"
    }

    fn fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        let path = format!("/streams/{}", video_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (details, _) = parse_piped_streams_json(&body, video_id)?;
        Ok(details)
    }

    fn resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        let path = format!("/streams/{}", video_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (_, manifest) = parse_piped_streams_json(&body, video_id)?;
        Ok(manifest)
    }

    fn fetch_channel_details(&self, channel_id: &ChannelId) -> Result<ChannelDetails, MediaError> {
        let path = format!("/channel/{}", channel_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (details, _) = parse_piped_channel_json(&body, channel_id, FeedKind::Videos)?;
        Ok(details)
    }

    fn fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        if kind == FeedKind::Posts {
            return Err(MediaError::BackendUnavailable(
                "piped API does not expose community posts tab".to_owned(),
            ));
        }
        let path = format!("/channel/{}", channel_id.as_str());
        let body = self.get_with_failover(&path)?;
        let (_, items) = parse_piped_channel_json(&body, channel_id, kind)?;
        Ok(items)
    }

    fn search(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        let filter_param = piped_search_filter(filters.kind);
        let path = match continuation.map(str::trim).filter(|c| !c.is_empty()) {
            Some(nextpage) => format!(
                "/nextpage/search?nextpage={}&q={}&filter={filter_param}",
                percent_encode(nextpage),
                percent_encode(query.trim())
            ),
            None => format!(
                "/search?q={}&filter={filter_param}",
                percent_encode(query.trim())
            ),
        };
        let body = self.get_with_failover(&path)?;
        parse_piped_search_json(&body, query)
    }

    fn fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        let path = format!("/playlists/{}", playlist_id.as_str());
        let body = self.get_with_failover(&path)?;
        parse_piped_playlist_json(&body, playlist_id)
    }

    fn fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        let path = match continuation.map(str::trim).filter(|c| !c.is_empty()) {
            Some(nextpage) => format!(
                "/nextpage/comments/{}?nextpage={}",
                video_id.as_str(),
                percent_encode(nextpage)
            ),
            None => format!("/comments/{}", video_id.as_str()),
        };
        let body = self.get_with_failover(&path)?;
        parse_piped_comments_json(&body)
    }
}

/// Parses a Piped `/streams/{videoId}` JSON payload into [`VideoDetails`] and [`StreamManifest`].
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_piped_streams_json(
    json: &str,
    fallback_id: &VideoId,
) -> Result<(VideoDetails, StreamManifest), MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped streams json parse error: {err}")))?;

    let title = root
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let channel_id = root
        .get("uploaderUrl")
        .and_then(Value::as_str)
        .and_then(extract_channel_id_from_path)
        .and_then(|id| ChannelId::try_new(&id).ok())
        .or_else(|| ChannelId::try_new("UCunknown").ok())
        .ok_or_else(|| MediaError::Parse("invalid fallback channel id".to_owned()))?;
    let channel_name = root
        .get("uploader")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unknown Channel")
        .to_owned();
    let duration_secs = root
        .get("duration")
        .and_then(Value::as_i64)
        .and_then(|d| u64::try_from(d).ok())
        .filter(|&d| d > 0);
    let view_count = root.get("views").and_then(Value::as_u64);
    let like_count = root
        .get("likes")
        .and_then(Value::as_i64)
        .and_then(|v| u64::try_from(v).ok());
    let is_live = root
        .get("livestream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let thumbnail_url = root
        .get("thumbnailUrl")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let channel_avatar_url = root
        .get("uploaderAvatar")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let channel_verified = root
        .get("uploaderVerified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let description = root
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let chapters = root
        .get("chapters")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let ch_title = c.get("title").and_then(Value::as_str)?.trim();
                    let start = c.get("start").and_then(Value::as_u64)?;
                    Some(Chapter {
                        title: ch_title.to_owned(),
                        start_secs: start,
                        thumbnail_url: c
                            .get("image")
                            .and_then(Value::as_str)
                            .map(normalize_thumbnail_url)
                            .filter(|u| !u.is_empty()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let related = root
        .get("relatedStreams")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(map_piped_video_item).collect())
        .unwrap_or_default();

    let mut video_streams: Vec<VideoStream> = root
        .get("videoStreams")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let url = v.get("url").and_then(Value::as_str)?.trim();
                    if url.is_empty() {
                        return None;
                    }
                    let height = v
                        .get("height")
                        .and_then(Value::as_u64)
                        .and_then(|h| u32::try_from(h).ok())
                        .unwrap_or(0);
                    if height == 0 {
                        return None;
                    }
                    let raw_mime = v
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("video/mp4");
                    let codec = v.get("codec").and_then(Value::as_str).unwrap_or("").trim();
                    let mime_type =
                        if raw_mime.to_ascii_lowercase().contains("codecs=") || codec.is_empty() {
                            raw_mime.to_owned()
                        } else {
                            format!("{raw_mime}; codecs=\"{codec}\"")
                        };
                    let quality = v.get("quality").and_then(Value::as_str).unwrap_or("");
                    let explicit_fps = v
                        .get("fps")
                        .and_then(Value::as_u64)
                        .and_then(|f| u32::try_from(f).ok())
                        .unwrap_or(0);
                    let video_only = v.get("videoOnly").and_then(Value::as_bool).unwrap_or(true);
                    Some(VideoStream {
                        url: url.to_owned(),
                        mime_type,
                        height,
                        fps: infer_fps_from_label(explicit_fps, quality),
                        bitrate_bps: v.get("bitrate").and_then(Value::as_u64).unwrap_or(0),
                        is_hdr: quality.to_ascii_uppercase().contains("HDR"),
                        has_audio: !video_only,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    video_streams.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
    });

    let mut audio_streams: Vec<AudioStream> = root
        .get("audioStreams")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let url = a.get("url").and_then(Value::as_str)?.trim();
                    if url.is_empty() {
                        return None;
                    }
                    let raw_mime = a
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("audio/mp4");
                    let codec = a.get("codec").and_then(Value::as_str).unwrap_or("").trim();
                    let mime_type =
                        if raw_mime.to_ascii_lowercase().contains("codecs=") || codec.is_empty() {
                            raw_mime.to_owned()
                        } else {
                            format!("{raw_mime}; codecs=\"{codec}\"")
                        };
                    Some(AudioStream {
                        url: url.to_owned(),
                        mime_type,
                        bitrate_bps: a.get("bitrate").and_then(Value::as_u64).unwrap_or(0),
                        language: a
                            .get("audioTrackLocale")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        track_name: a
                            .get("audioTrackName")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    audio_streams.sort_by_key(|a| std::cmp::Reverse(a.bitrate_bps));

    let captions = root
        .get("subtitles")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let url = s.get("url").and_then(Value::as_str)?.trim();
                    if url.is_empty() {
                        return None;
                    }
                    let code = s.get("code").and_then(Value::as_str).unwrap_or("und");
                    let label = s.get("name").and_then(Value::as_str).unwrap_or(code);
                    Some(CaptionTrack {
                        language_code: code.to_owned(),
                        label: label.to_owned(),
                        url: url.to_owned(),
                        is_auto_generated: s
                            .get("autoGenerated")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let hls_manifest_url = root
        .get("hls")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let details = VideoDetails {
        summary: VideoSummary {
            id: fallback_id.clone(),
            title,
            channel_id,
            channel_name,
            duration_secs,
            view_count,
            published_unix: None,
            thumbnail_url,
            kind: if is_live {
                FeedKind::Live
            } else {
                FeedKind::Videos
            },
            is_live,
            is_upcoming: false,
        },
        description,
        like_count,
        channel_verified,
        channel_avatar_url,
        chapters,
        playability: VideoPlayability::Playable,
        related,
    };

    let manifest = StreamManifest {
        video_id: fallback_id.clone(),
        video_streams,
        audio_streams,
        hls_manifest_url,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    Ok((details, manifest))
}

/// Parses a Piped `/channel/{channelId}` JSON payload into [`ChannelDetails`] and [`FeedItem`]s.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_piped_channel_json(
    json: &str,
    fallback_id: &ChannelId,
    kind: FeedKind,
) -> Result<(ChannelDetails, Vec<FeedItem>), MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped channel json parse error: {err}")))?;

    let id = root
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| ChannelId::try_new(s).ok())
        .unwrap_or_else(|| fallback_id.clone());
    let name = root
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Unknown Channel")
        .to_owned();
    let description = root
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let subscriber_count = root
        .get("subscriberCount")
        .and_then(Value::as_i64)
        .and_then(|v| u64::try_from(v).ok());
    let is_verified = root
        .get("verified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let avatar_url = root
        .get("avatarUrl")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let banner_url = root
        .get("bannerUrl")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());

    let items: Vec<FeedItem> = root
        .get("relatedStreams")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let mut video = map_piped_video_item(v)?;
                    if video.channel_id.as_str() == "UCunknown" {
                        video.channel_id = id.clone();
                        video.channel_name = name.clone();
                    }
                    let include = match kind {
                        FeedKind::Shorts => video.kind == FeedKind::Shorts,
                        FeedKind::Live => video.is_live,
                        FeedKind::Videos | FeedKind::Posts => true,
                    };
                    include.then_some(FeedItem {
                        video,
                        feed_kind: kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let details = ChannelDetails {
        summary: ChannelSummary {
            id,
            name,
            handle: None,
            avatar_url,
            subscriber_count,
            is_verified,
        },
        description,
        banner_url,
        country: None,
    };

    Ok((details, items))
}

/// Parses a Piped `/search` or `/nextpage/search` JSON response into [`SearchResults`].
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_piped_search_json(json: &str, query: &str) -> Result<SearchResults, MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped search json parse error: {err}")))?;
    let continuation = root
        .get("nextpage")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut items = Vec::new();
    if let Some(arr) = root.get("items").and_then(Value::as_array) {
        for entry in arr {
            let kind = entry
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("stream");
            match kind {
                "channel" => {
                    if let Some(ch) = map_piped_channel_item(entry) {
                        items.push(SearchResultItem::Channel(ch));
                    }
                }
                "playlist" => {
                    if let Some(pl) = map_piped_playlist_item(entry) {
                        items.push(SearchResultItem::Playlist(pl));
                    }
                }
                _ => {
                    if let Some(v) = map_piped_video_item(entry) {
                        items.push(SearchResultItem::Video(v));
                    }
                }
            }
        }
    }

    Ok(SearchResults {
        query: query.to_owned(),
        items,
        continuation,
    })
}

/// Parses a Piped `/playlists/{playlistId}` JSON response.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_piped_playlist_json(
    json: &str,
    fallback_id: &PlaylistId,
) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped playlist json parse error: {err}")))?;

    let entries: Vec<PlaylistEntry> = root
        .get("relatedStreams")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(idx, v)| {
                    let video = map_piped_video_item(v)?;
                    Some(PlaylistEntry {
                        entry_id: format!("{}:{idx}", video.id.as_str()),
                        video,
                        position: idx,
                        added_at_unix: 0,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let count = root
        .get("videos")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(entries.len());

    let thumbnail_url = root
        .get("thumbnailUrl")
        .or_else(|| root.get("thumbnail"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| entries.first().and_then(|e| e.video.thumbnail_url.clone()));

    let summary = PlaylistSummary {
        id: fallback_id.clone(),
        title: root
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Playlist")
            .to_owned(),
        description: root
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        item_count: count,
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    };

    Ok((summary, entries))
}

/// Parses a Piped `/comments/{videoId}` JSON response.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_piped_comments_json(json: &str) -> Result<(Vec<Comment>, Option<String>), MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped comments json parse error: {err}")))?;
    let next = root
        .get("nextpage")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let comments = root
        .get("comments")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let text = c.get("commentText").and_then(Value::as_str)?.to_owned();
                    if text.trim().is_empty() {
                        return None;
                    }
                    let id = c
                        .get("commentId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let author = c
                        .get("author")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Unknown")
                        .to_owned();
                    let author_channel_id = c
                        .get("commentorUrl")
                        .and_then(Value::as_str)
                        .and_then(extract_channel_id_from_path)
                        .and_then(|cid| ChannelId::try_new(&cid).ok());
                    let author_avatar_url = c
                        .get("thumbnail")
                        .and_then(Value::as_str)
                        .map(normalize_thumbnail_url)
                        .filter(|u| !u.is_empty());
                    let published_label = c
                        .get("commentedTime")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let like_count = c.get("likeCount").and_then(Value::as_u64).unwrap_or(0);
                    let reply_count = c
                        .get("replyCount")
                        .and_then(Value::as_i64)
                        .and_then(|v| u64::try_from(v).ok())
                        .unwrap_or(0);
                    Some(Comment {
                        id,
                        author,
                        author_channel_id,
                        author_avatar_url,
                        text,
                        published_label,
                        like_count,
                        is_pinned: c.get("pinned").and_then(Value::as_bool).unwrap_or(false),
                        is_hearted: c.get("hearted").and_then(Value::as_bool).unwrap_or(false),
                        reply_count,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok((comments, next))
}

fn parse_piped_video_list_json(json: &str) -> Result<Vec<VideoSummary>, MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("piped trending json parse error: {err}")))?;
    let Some(arr) = root.as_array() else {
        return Ok(Vec::new());
    };
    Ok(arr.iter().filter_map(map_piped_video_item).collect())
}

fn map_piped_video_item(v: &Value) -> Option<VideoSummary> {
    let url = v.get("url").and_then(Value::as_str)?;
    let id_str = extract_video_id_from_path(url)?;
    let id = VideoId::try_new(&id_str).ok()?;
    let title = v
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let channel_id = v
        .get("uploaderUrl")
        .and_then(Value::as_str)
        .and_then(extract_channel_id_from_path)
        .and_then(|cid| ChannelId::try_new(&cid).ok())
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    let channel_name = v
        .get("uploaderName")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unknown Channel")
        .to_owned();
    let raw_dur = v.get("duration").and_then(Value::as_i64);
    let is_live = raw_dur == Some(-1);
    let duration_secs = raw_dur
        .and_then(|d| u64::try_from(d).ok())
        .filter(|&d| d > 0);
    let is_short = v.get("isShort").and_then(Value::as_bool).unwrap_or(false);
    let kind = if is_live {
        FeedKind::Live
    } else if is_short {
        FeedKind::Shorts
    } else {
        FeedKind::Videos
    };
    let view_count = v
        .get("views")
        .and_then(Value::as_i64)
        .and_then(|n| u64::try_from(n).ok());
    let published_unix = v
        .get("uploaded")
        .and_then(Value::as_i64)
        .filter(|&ms| ms > 0)
        .map(|ms| ms / 1000);
    let thumbnail_url = v
        .get("thumbnail")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());

    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count,
        published_unix,
        thumbnail_url,
        kind,
        is_live,
        is_upcoming: false,
    })
}

fn map_piped_channel_item(v: &Value) -> Option<ChannelSummary> {
    let url = v.get("url").and_then(Value::as_str)?;
    let cid = extract_channel_id_from_path(url)?;
    let id = ChannelId::try_new(&cid).ok()?;
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Unknown Channel")
        .to_owned();
    let avatar_url = v
        .get("thumbnail")
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let subscriber_count = v
        .get("subscribers")
        .and_then(Value::as_i64)
        .and_then(|n| u64::try_from(n).ok());
    Some(ChannelSummary {
        id,
        name,
        handle: None,
        avatar_url,
        subscriber_count,
        is_verified: v.get("verified").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn map_piped_playlist_item(v: &Value) -> Option<PlaylistSummary> {
    let url = v.get("url").and_then(Value::as_str)?;
    let list_id = extract_playlist_id_from_path(url)?;
    let id = PlaylistId::try_new(&list_id).ok()?;
    let title = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Playlist")
        .to_owned();
    let count = v
        .get("videos")
        .and_then(Value::as_i64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let thumbnail_url = v
        .get("thumbnail")
        .or_else(|| v.get("thumbnailUrl"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    Some(PlaylistSummary {
        id,
        title,
        description: String::new(),
        item_count: count,
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn probe_single_piped_instance(agent: &ureq::Agent, base_url: String) -> InstanceHealth {
    let url = format!("{base_url}/trending?region=US");
    let started = Instant::now();
    match agent.get(&url).call() {
        Ok(mut resp) => {
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let ok_json = resp
                .body_mut()
                .read_to_string()
                .ok()
                .and_then(|txt| serde_json::from_str::<Value>(&txt).ok())
                .is_some_and(|v| v.is_array());
            InstanceHealth {
                base_url,
                healthy: ok_json,
                latency_ms: ok_json.then_some(latency_ms),
                detail: Some(if ok_json {
                    "piped-ok".to_owned()
                } else {
                    "unexpected non-array trending response".to_owned()
                }),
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

fn piped_search_filter(kind: SearchTypeFilter) -> &'static str {
    match kind {
        SearchTypeFilter::All => "all",
        SearchTypeFilter::Video | SearchTypeFilter::Shorts => "videos",
        SearchTypeFilter::Channel => "channels",
        SearchTypeFilter::Playlist => "playlists",
    }
}

fn extract_video_id_from_path(raw: &str) -> Option<String> {
    if let Some((_, query)) = raw.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "v"
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_owned());
            }
        }
    }
    raw.trim()
        .strip_prefix("/shorts/")
        .map(|s| s.split(['?', '/']).next().unwrap_or(s).to_owned())
        .filter(|s| !s.is_empty())
}

fn extract_channel_id_from_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let tail = trimmed
        .strip_prefix("/channel/")
        .or_else(|| trimmed.split("/channel/").nth(1))?;
    let id = tail.split(['?', '/']).next().unwrap_or(tail).trim();
    (!id.is_empty()).then(|| id.to_owned())
}

fn extract_playlist_id_from_path(raw: &str) -> Option<String> {
    if let Some((_, query)) = raw.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "list"
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_owned());
            }
        }
    }
    None
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
