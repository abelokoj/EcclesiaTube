//! Pure-Rust zero-account extractors for federated, open, podcast, and direct media URLs:
//! PeerTube, Internet Archive, Vimeo, Dailymotion, Odysee, Podcast RSS/Atom XML, direct
//! HLS/DASH/progressive media URLs, and optional sidecar-backed platforms (Twitch, Rumble).

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelId, FeedKind, MediaError, MediaPlatformKind, StreamManifest,
    VideoDetails, VideoId, VideoPlayability, VideoStream, VideoSummary,
};
use quick_xml::events::{BytesRef, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ExtractError;
use crate::rss::parse_rfc3339_unix;
use crate::rustypipe_client::has_playable_streams;
use crate::sidecar::SidecarExtractor;

/// Extracted metadata, playable streams, and optional episode catalog for any supported media URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniversalMediaResult {
    /// Detected source platform for the resolved media item.
    pub platform: MediaPlatformKind,
    /// Full metadata for the primary media item or latest podcast episode.
    pub details: VideoDetails,
    /// Playable video, audio, HLS, and caption streams for the primary item.
    pub manifest: StreamManifest,
    /// Episode catalog populated when extracting a Podcast RSS or Atom feed.
    pub episodes: Vec<VideoSummary>,
}

/// Extracts metadata and playable streams for a non-YouTube URL using pure-Rust HTTP parsers
/// and optional `yt-dlp` sidecar fallback for live or DRM-protected platforms.
///
/// # Errors
/// Returns [`ExtractError`] if the URL is invalid, unsupported, unreachable, or lacks playable
/// streams.
pub fn extract_universal_media(
    agent: &ureq::Agent,
    raw_url: &str,
    sidecar: Option<&SidecarExtractor>,
) -> Result<UniversalMediaResult, ExtractError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "media URL must not be empty".to_owned(),
        )));
    }

    let platform = MediaPlatformKind::detect_from_input(trimmed).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "unsupported media URL: {trimmed}"
        )))
    })?;

    match platform {
        MediaPlatformKind::DirectStream => build_direct_stream_result(trimmed),
        MediaPlatformKind::PeerTube => extract_peertube(agent, trimmed),
        MediaPlatformKind::InternetArchive => extract_internet_archive(agent, trimmed),
        MediaPlatformKind::Vimeo => extract_vimeo(agent, trimmed, sidecar),
        MediaPlatformKind::Dailymotion => extract_dailymotion(agent, trimmed),
        MediaPlatformKind::Odysee => extract_odysee(agent, trimmed, sidecar),
        MediaPlatformKind::PodcastRss => extract_podcast_feed(agent, trimmed),
        MediaPlatformKind::Twitch | MediaPlatformKind::Rumble => {
            extract_sidecar_only_platform(platform, trimmed, sidecar)
        }
        MediaPlatformKind::YouTube => {
            if let Some(sc) = sidecar.filter(|s| s.is_available()) {
                let fallback_id = extract_youtube_video_id(trimmed)
                    .unwrap_or_else(|| make_fallback_video_id("yt", trimmed));
                let (details, manifest) = sc
                    .extract_url(trimmed, &fallback_id)
                    .map_err(ExtractError::Media)?;
                return Ok(UniversalMediaResult {
                    platform,
                    details,
                    manifest,
                    episodes: Vec::new(),
                });
            }
            Err(ExtractError::Media(MediaError::BackendUnavailable(
                "use ExtractionRouter::extract_universal_url for YouTube URLs".to_owned(),
            )))
        }
        MediaPlatformKind::LocalFile => Err(ExtractError::Media(MediaError::Unavailable(
            "local filesystem paths must be opened via the local media player".to_owned(),
        ))),
    }
}

/// Extracts a YouTube [`VideoId`] from standard watch, short, Shorts, Live, or embed URLs.
#[must_use]
pub fn extract_youtube_video_id(raw_url: &str) -> Option<VideoId> {
    let trimmed = raw_url.trim();
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);

    if let Some((_, query)) = without_frag.split_once("/watch?") {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("v=")
                && let Ok(id) = VideoId::try_new(val)
            {
                return Some(id);
            }
        }
    }

    if let Some(rest) = strip_http_host_prefix(without_frag, "youtu.be/") {
        let id_part = rest.split(['/', '?']).next().unwrap_or("");
        if let Ok(id) = VideoId::try_new(id_part) {
            return Some(id);
        }
    }

    for marker in ["/shorts/", "/live/", "/embed/"] {
        if let Some((_, rest)) = without_frag.split_once(marker) {
            let id_part = rest.split(['/', '?']).next().unwrap_or("");
            if let Ok(id) = VideoId::try_new(id_part) {
                return Some(id);
            }
        }
    }

    None
}

/// Builds a playable [`UniversalMediaResult`] immediately for direct media or live stream URLs
/// (`.m3u8`, `.mpd`, `.mp4`, `.mkv`, `.webm`, `.mp3`, `.flac`, `.opus`, `.ogg`, `.wav`, `.aac`,
/// `.m4a`) with zero network requests.
///
/// # Errors
/// Returns [`ExtractError::Media`] if `raw_url` does not have a recognized direct media extension.
pub fn build_direct_stream_result(raw_url: &str) -> Result<UniversalMediaResult, ExtractError> {
    let trimmed = raw_url.trim();
    let path_only = strip_query_and_fragment(trimmed);
    let ext = path_extension_lower(path_only).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "direct stream URL has no recognized media extension: {trimmed}"
        )))
    })?;

    let video_id = make_fallback_video_id("direct", trimmed);
    let host = extract_host(trimmed).unwrap_or_else(|| "Direct Stream".to_owned());
    let channel_id = make_fallback_channel_id("direct", &host);
    let title = derive_title_from_url(path_only, &host);

    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut hls_manifest_url = None;
    let mut feed_kind = FeedKind::Videos;

    match ext.as_str() {
        "m3u8" => {
            hls_manifest_url = Some(trimmed.to_owned());
            feed_kind = FeedKind::Live;
        }
        "mpd" => {
            video_streams.push(VideoStream {
                url: trimmed.to_owned(),
                mime_type: "application/dash+xml".to_owned(),
                height: 0,
                fps: 0,
                bitrate_bps: 0,
                is_hdr: false,
                has_audio: true,
            });
        }
        "mp4" | "mkv" | "webm" => {
            video_streams.push(VideoStream {
                url: trimmed.to_owned(),
                mime_type: mime_for_media_extension(&ext).to_owned(),
                height: 0,
                fps: 0,
                bitrate_bps: 0,
                is_hdr: false,
                has_audio: true,
            });
        }
        "mp3" | "flac" | "opus" | "ogg" | "wav" | "aac" | "m4a" => {
            audio_streams.push(AudioStream {
                url: trimmed.to_owned(),
                mime_type: mime_for_media_extension(&ext).to_owned(),
                bitrate_bps: 0,
                language: None,
                track_name: Some(ext.to_ascii_uppercase()),
            });
        }
        _ => {
            return Err(ExtractError::Media(MediaError::Unavailable(format!(
                "unsupported direct media extension `.{ext}`"
            ))));
        }
    }

    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name: host,
        duration_secs: None,
        view_count: None,
        published_unix: None,
        thumbnail_url: None,
        kind: feed_kind,
        is_live: false,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description: trimmed.to_owned(),
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url,
        captions: Vec::new(),
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::DirectStream,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn extract_peertube(
    agent: &ureq::Agent,
    raw_url: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let (origin, video_key) = parse_peertube_origin_and_id(raw_url).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "could not parse PeerTube instance and video ID from `{raw_url}`"
        )))
    })?;

    let api_url = format!("{origin}/api/v1/videos/{video_key}");
    let body = http_get_text(agent, &api_url, &[("Accept", "application/json")])?;
    let mut result = parse_peertube_video_json(&origin, &body)?;

    if result.manifest.captions.is_empty() {
        let captions_url = format!("{origin}/api/v1/videos/{video_key}/captions");
        if let Ok(captions_json) =
            http_get_text(agent, &captions_url, &[("Accept", "application/json")])
        {
            result.manifest.captions = parse_peertube_captions_json(&origin, &captions_json);
        }
    }

    Ok(result)
}

/// Parses a PeerTube `/api/v1/videos/<id>` JSON document into a [`UniversalMediaResult`].
///
/// # Errors
/// Returns [`ExtractError::Media`] if the JSON is malformed or contains no playable streams.
pub fn parse_peertube_video_json(
    origin: &str,
    json: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| ExtractError::Media(MediaError::Parse(format!("peertube json: {err}"))))?;

    let raw_id = json_str(&root, "shortUUID")
        .or_else(|| json_str(&root, "uuid"))
        .or_else(|| {
            root.get("id")
                .and_then(Value::as_u64)
                .map(|n| n.to_string())
        })
        .unwrap_or_else(|| "peertube".to_owned());
    let video_id = make_fallback_video_id("pt", &raw_id);
    let title = json_str(&root, "name").unwrap_or_else(|| raw_id.clone());
    let description = json_str(&root, "description")
        .or_else(|| json_str(&root, "truncatedDescription"))
        .unwrap_or_default();
    let duration_secs = json_u64(root.get("duration"));
    let view_count = json_u64(root.get("views"));
    let like_count = json_u64(root.get("likes"));
    let is_live = root.get("isLive").and_then(Value::as_bool).unwrap_or(false);
    let published_unix = json_str(&root, "publishedAt")
        .or_else(|| json_str(&root, "originallyPublishedAt"))
        .and_then(|ts| parse_rfc3339_unix(&ts));

    let channel_obj = root.get("channel").or_else(|| root.get("account"));
    let channel_name = channel_obj
        .and_then(|c| json_str(c, "displayName").or_else(|| json_str(c, "name")))
        .unwrap_or_else(|| extract_host(origin).unwrap_or_else(|| "PeerTube Channel".to_owned()));
    let channel_key = channel_obj
        .and_then(|c| {
            let name = json_str(c, "name")?;
            let host = json_str(c, "host").unwrap_or_default();
            Some(if host.is_empty() {
                name
            } else {
                format!("{name}@{host}")
            })
        })
        .unwrap_or_else(|| channel_name.clone());
    let channel_id = make_fallback_channel_id("pt", &channel_key);
    let channel_avatar_url = channel_obj
        .and_then(|c| {
            c.get("avatar")
                .and_then(|a| json_str(a, "path"))
                .or_else(|| {
                    c.get("avatars")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(|a| json_str(a, "path"))
                })
        })
        .map(|p| resolve_relative_url(origin, &p));

    let thumbnail_url = json_str(&root, "previewUrl")
        .or_else(|| json_str(&root, "thumbnailUrl"))
        .or_else(|| json_str(&root, "previewPath"))
        .or_else(|| json_str(&root, "thumbnailPath"))
        .map(|p| resolve_relative_url(origin, &p));

    let mut video_streams: Vec<VideoStream> = Vec::new();
    let mut hls_manifest_url: Option<String> = None;

    if let Some(files) = root.get("files").and_then(Value::as_array) {
        collect_peertube_files(origin, files, duration_secs, &mut video_streams);
    }

    if let Some(playlists) = root.get("streamingPlaylists").and_then(Value::as_array) {
        for pl in playlists {
            if hls_manifest_url.is_none()
                && let Some(pl_url) = json_str(pl, "playlistUrl")
            {
                hls_manifest_url = Some(resolve_relative_url(origin, &pl_url));
            }
            if let Some(files) = pl.get("files").and_then(Value::as_array) {
                collect_peertube_files(origin, files, duration_secs, &mut video_streams);
            }
        }
    }

    dedup_and_sort_video_streams(&mut video_streams);

    let captions = root
        .get("captions")
        .and_then(Value::as_array)
        .map(|arr| parse_peertube_caption_array(origin, arr))
        .unwrap_or_default();

    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count,
        published_unix,
        thumbnail_url,
        kind: if is_live {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description,
        like_count,
        channel_verified: false,
        channel_avatar_url,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams: Vec::new(),
        hls_manifest_url,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    if !has_playable_streams(&manifest) {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "PeerTube video response contained no playable MP4 or HLS streams".to_owned(),
        )));
    }

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::PeerTube,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn collect_peertube_files(
    origin: &str,
    files: &[Value],
    duration_secs: Option<u64>,
    out: &mut Vec<VideoStream>,
) {
    for file in files {
        let Some(raw_url) = json_str(file, "fileUrl").or_else(|| json_str(file, "fileDownloadUrl"))
        else {
            continue;
        };
        let url = resolve_relative_url(origin, &raw_url);
        let height = file
            .get("resolution")
            .and_then(|r| json_u64(r.get("id")))
            .and_then(|h| u32::try_from(h).ok())
            .unwrap_or(0);
        let fps = json_u64(file.get("fps"))
            .and_then(|f| u32::try_from(f).ok())
            .unwrap_or(30);
        let size = json_u64(file.get("size")).unwrap_or(0);
        let bitrate_bps = match duration_secs {
            Some(dur) if dur > 0 && size > 0 => size.saturating_mul(8) / dur,
            _ => 0,
        };
        let ext = path_extension_lower(strip_query_and_fragment(&url)).unwrap_or_default();
        let mime_type = if ext.is_empty() {
            "video/mp4".to_owned()
        } else {
            mime_for_media_extension(&ext).to_owned()
        };
        out.push(VideoStream {
            url,
            mime_type,
            height,
            fps,
            bitrate_bps,
            is_hdr: false,
            has_audio: true,
        });
    }
}

fn parse_peertube_captions_json(origin: &str, json: &str) -> Vec<CaptionTrack> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let arr = root
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| root.as_array());
    match arr {
        Some(list) => parse_peertube_caption_array(origin, list),
        None => Vec::new(),
    }
}

fn parse_peertube_caption_array(origin: &str, items: &[Value]) -> Vec<CaptionTrack> {
    let mut captions = Vec::new();
    for item in items {
        let Some(raw_path) = json_str(item, "fileUrl").or_else(|| json_str(item, "captionPath"))
        else {
            continue;
        };
        let lang_code = item
            .get("language")
            .and_then(|l| json_str(l, "id"))
            .unwrap_or_else(|| "und".to_owned());
        let label = item
            .get("language")
            .and_then(|l| json_str(l, "label"))
            .unwrap_or_else(|| lang_code.clone());
        captions.push(CaptionTrack {
            language_code: lang_code,
            label,
            url: resolve_relative_url(origin, &raw_path),
            is_auto_generated: false,
        });
    }
    captions
}

fn extract_internet_archive(
    agent: &ureq::Agent,
    raw_url: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let item_id = parse_internet_archive_id(raw_url).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "could not parse Internet Archive item identifier from `{raw_url}`"
        )))
    })?;

    let api_url = format!(
        "https://archive.org/metadata/{}",
        percent_encode_component(&item_id)
    );
    let body = http_get_text(agent, &api_url, &[("Accept", "application/json")])?;
    parse_internet_archive_metadata_json(&item_id, &body)
}

/// Parses an Internet Archive `https://archive.org/metadata/<id>` JSON document into a
/// [`UniversalMediaResult`] with direct `https://archive.org/download/<id>/<file>` streams.
///
/// # Errors
/// Returns [`ExtractError::Media`] if the JSON is malformed or contains no supported audio/video
/// files.
pub fn parse_internet_archive_metadata_json(
    fallback_item_id: &str,
    json: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let root: Value = serde_json::from_str(json).map_err(|err| {
        ExtractError::Media(MediaError::Parse(format!("internet archive json: {err}")))
    })?;

    let meta = root.get("metadata");
    let identifier = meta
        .and_then(|m| json_str_or_first(m.get("identifier")))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_item_id.to_owned());
    let title = meta
        .and_then(|m| json_str_or_first(m.get("title")))
        .unwrap_or_else(|| identifier.clone());
    let description = meta
        .and_then(|m| json_str_or_first(m.get("description")))
        .map(|raw| strip_html_tags(&raw))
        .unwrap_or_default();
    let creator = meta
        .and_then(|m| json_str_or_first(m.get("creator")))
        .or_else(|| meta.and_then(|m| json_str_or_first(m.get("uploader"))))
        .unwrap_or_else(|| "Internet Archive".to_owned());
    let published_unix = meta
        .and_then(|m| {
            json_str_or_first(m.get("publicdate")).or_else(|| json_str_or_first(m.get("date")))
        })
        .and_then(|ts| parse_ia_timestamp(&ts));
    let mut duration_secs = meta
        .and_then(|m| json_str_or_first(m.get("runtime")))
        .and_then(|r| parse_podcast_duration_secs(&r));

    let mut video_candidates: Vec<(u8, u64, VideoStream)> = Vec::new();
    let mut audio_candidates: Vec<(u8, u64, AudioStream)> = Vec::new();
    let mut captions: Vec<CaptionTrack> = Vec::new();
    let mut thumbnail_url: Option<String> = None;

    if let Some(files) = root.get("files").and_then(Value::as_array) {
        for file in files {
            let Some(name) = json_str(file, "name") else {
                continue;
            };
            let ext = path_extension_lower(&name).unwrap_or_default();
            let format_label = json_str(file, "format").unwrap_or_default();
            let format_lower = format_label.to_ascii_lowercase();
            let size = json_u64(file.get("size")).unwrap_or(0);
            let file_dur = file.get("length").and_then(|v| {
                json_f64(Some(v))
                    .filter(|d| d.is_finite() && *d >= 0.0)
                    .map(|d| d.round() as u64)
                    .or_else(|| v.as_str().and_then(parse_podcast_duration_secs))
            });
            let download_url = format!(
                "https://archive.org/download/{}/{}",
                percent_encode_component(&identifier),
                percent_encode_path(&name)
            );

            if matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "m4v" | "ogv") {
                if duration_secs.is_none() {
                    duration_secs = file_dur;
                }
                let height = json_u64(file.get("height"))
                    .and_then(|h| u32::try_from(h).ok())
                    .unwrap_or(0);
                let bitrate_bps = match file_dur {
                    Some(d) if d > 0 && size > 0 => size.saturating_mul(8) / d,
                    _ => 0,
                };
                let priority = match ext.as_str() {
                    "mp4" => 0,
                    "webm" => 1,
                    "mkv" => 2,
                    _ => 3,
                };
                video_candidates.push((
                    priority,
                    size,
                    VideoStream {
                        url: download_url,
                        mime_type: mime_for_media_extension(&ext).to_owned(),
                        height,
                        fps: 30,
                        bitrate_bps,
                        is_hdr: false,
                        has_audio: true,
                    },
                ));
            } else if matches!(
                ext.as_str(),
                "flac" | "mp3" | "ogg" | "opus" | "m4a" | "wav" | "aac"
            ) {
                if duration_secs.is_none() {
                    duration_secs = file_dur;
                }
                let bitrate_bps = match file_dur {
                    Some(d) if d > 0 && size > 0 => size.saturating_mul(8) / d,
                    _ => 0,
                };
                let priority = match ext.as_str() {
                    "flac" => 0,
                    "opus" => 1,
                    "m4a" => 2,
                    "mp3" => 3,
                    "ogg" => 4,
                    "wav" => 5,
                    _ => 6,
                };
                audio_candidates.push((
                    priority,
                    size,
                    AudioStream {
                        url: download_url,
                        mime_type: mime_for_media_extension(&ext).to_owned(),
                        bitrate_bps,
                        language: None,
                        track_name: if format_label.is_empty() {
                            Some(ext.to_ascii_uppercase())
                        } else {
                            Some(format_label)
                        },
                    },
                ));
            } else if matches!(ext.as_str(), "vtt" | "srt") {
                captions.push(CaptionTrack {
                    language_code: "und".to_owned(),
                    label: name.clone(),
                    url: download_url,
                    is_auto_generated: false,
                });
            } else if thumbnail_url.is_none()
                && matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
                && (format_lower.contains("thumb")
                    || format_lower.contains("item tile")
                    || name.ends_with("__ia_thumb.jpg"))
            {
                thumbnail_url = Some(download_url);
            }
        }
    }

    video_candidates.sort_by(|a, b| {
        b.2.height
            .cmp(&a.2.height)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| b.1.cmp(&a.1))
    });
    audio_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

    let video_streams: Vec<VideoStream> = video_candidates.into_iter().map(|(_, _, s)| s).collect();
    let audio_streams: Vec<AudioStream> = audio_candidates.into_iter().map(|(_, _, s)| s).collect();

    let video_id = make_fallback_video_id("ia", &identifier);
    let channel_id = make_fallback_channel_id("ia", &creator);
    let resolved_thumb = thumbnail_url.or_else(|| {
        Some(format!(
            "https://archive.org/services/img/{}",
            percent_encode_component(&identifier)
        ))
    });

    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name: creator,
        duration_secs,
        view_count: None,
        published_unix,
        thumbnail_url: resolved_thumb,
        kind: FeedKind::Videos,
        is_live: false,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description,
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url: None,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    if !has_playable_streams(&manifest) {
        return Err(ExtractError::Media(MediaError::Unavailable(format!(
            "Internet Archive item `{identifier}` has no playable video or audio files"
        ))));
    }

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::InternetArchive,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn extract_vimeo(
    agent: &ureq::Agent,
    raw_url: &str,
    sidecar: Option<&SidecarExtractor>,
) -> Result<UniversalMediaResult, ExtractError> {
    let vimeo_id = parse_vimeo_id(raw_url).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "could not parse numeric Vimeo video ID from `{raw_url}`"
        )))
    })?;

    let oembed_url = format!(
        "https://vimeo.com/api/oembed.json?url={}",
        percent_encode_component(raw_url)
    );
    let oembed_json = http_get_text(agent, &oembed_url, &[("Accept", "application/json")]).ok();

    let config_url = format!("https://player.vimeo.com/video/{vimeo_id}/config");
    let config_json = http_get_text(
        agent,
        &config_url,
        &[
            ("Accept", "application/json"),
            ("Referer", "https://vimeo.com/"),
        ],
    )
    .ok();

    if let Some(ref cfg) = config_json
        && let Ok(result) = parse_vimeo_config_json(&vimeo_id, cfg, oembed_json.as_deref())
    {
        return Ok(result);
    }

    if let Some(sc) = sidecar.filter(|s| s.is_available()) {
        let fallback_id = make_fallback_video_id("vimeo", &vimeo_id);
        let (details, manifest) = sc
            .extract_url(raw_url, &fallback_id)
            .map_err(ExtractError::Media)?;
        return Ok(UniversalMediaResult {
            platform: MediaPlatformKind::Vimeo,
            details,
            manifest,
            episodes: Vec::new(),
        });
    }

    Err(ExtractError::Media(MediaError::Unavailable(format!(
        "Vimeo video `{vimeo_id}` did not expose public player streams; install the optional yt-dlp pack for restricted embeds"
    ))))
}

/// Parses a Vimeo `player.vimeo.com/video/<id>/config` JSON document (optionally merged with
/// oEmbed metadata) into a [`UniversalMediaResult`].
///
/// # Errors
/// Returns [`ExtractError::Media`] if JSON decoding fails or no playable streams are present.
pub fn parse_vimeo_config_json(
    vimeo_id: &str,
    config_json: &str,
    oembed_json: Option<&str>,
) -> Result<UniversalMediaResult, ExtractError> {
    let root: Value = serde_json::from_str(config_json).map_err(|err| {
        ExtractError::Media(MediaError::Parse(format!("vimeo config json: {err}")))
    })?;
    let oembed = oembed_json.and_then(|raw| serde_json::from_str::<Value>(raw).ok());

    let video_obj = root.get("video");
    let title = video_obj
        .and_then(|v| json_str(v, "title"))
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "title")))
        .unwrap_or_else(|| format!("Vimeo {vimeo_id}"));
    let description = oembed
        .as_ref()
        .and_then(|o| json_str(o, "description"))
        .unwrap_or_default();
    let duration_secs = video_obj
        .and_then(|v| json_u64(v.get("duration")))
        .or_else(|| oembed.as_ref().and_then(|o| json_u64(o.get("duration"))));
    let channel_name = video_obj
        .and_then(|v| v.get("owner"))
        .and_then(|o| json_str(o, "name"))
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "author_name")))
        .unwrap_or_else(|| "Vimeo Creator".to_owned());
    let channel_avatar_url = video_obj
        .and_then(|v| v.get("owner"))
        .and_then(|o| json_str(o, "img_2x").or_else(|| json_str(o, "img")));
    let thumbnail_url = video_obj
        .and_then(|v| v.get("thumbs"))
        .and_then(|t| {
            json_str(t, "1280")
                .or_else(|| json_str(t, "960"))
                .or_else(|| json_str(t, "640"))
                .or_else(|| json_str(t, "base"))
        })
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "thumbnail_url")));

    let mut video_streams = Vec::new();
    let mut hls_manifest_url = None;

    if let Some(files) = root.get("request").and_then(|r| r.get("files")) {
        if let Some(progressive) = files.get("progressive").and_then(Value::as_array) {
            for item in progressive {
                let Some(url) = json_str(item, "url") else {
                    continue;
                };
                let height = json_u64(item.get("height"))
                    .and_then(|h| u32::try_from(h).ok())
                    .unwrap_or(0);
                let fps = json_f64(item.get("fps"))
                    .filter(|f| f.is_finite() && *f > 0.0)
                    .map_or(30, |f| f.round() as u32);
                let mime_type = json_str(item, "mime").unwrap_or_else(|| "video/mp4".to_owned());
                video_streams.push(VideoStream {
                    url,
                    mime_type,
                    height,
                    fps,
                    bitrate_bps: 0,
                    is_hdr: false,
                    has_audio: true,
                });
            }
        }

        if let Some(hls) = files.get("hls") {
            let default_cdn = json_str(hls, "default_cdn");
            if let Some(cdns) = hls.get("cdns").and_then(Value::as_object) {
                hls_manifest_url = default_cdn
                    .as_deref()
                    .and_then(|key| cdns.get(key))
                    .and_then(|entry| json_str(entry, "url"))
                    .or_else(|| cdns.values().find_map(|entry| json_str(entry, "url")));
            }
        }
    }

    dedup_and_sort_video_streams(&mut video_streams);

    let mut captions = Vec::new();
    if let Some(tracks) = root
        .get("request")
        .and_then(|r| r.get("text_tracks"))
        .and_then(Value::as_array)
    {
        for track in tracks {
            let Some(raw_track_url) = json_str(track, "url") else {
                continue;
            };
            let lang = json_str(track, "lang").unwrap_or_else(|| "und".to_owned());
            let label = json_str(track, "label").unwrap_or_else(|| lang.clone());
            captions.push(CaptionTrack {
                language_code: lang,
                label,
                url: resolve_relative_url("https://player.vimeo.com", &raw_track_url),
                is_auto_generated: false,
            });
        }
    }

    let video_id = make_fallback_video_id("vimeo", vimeo_id);
    let channel_id = make_fallback_channel_id("vimeo", &channel_name);
    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count: None,
        published_unix: None,
        thumbnail_url,
        kind: FeedKind::Videos,
        is_live: false,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description,
        like_count: None,
        channel_verified: false,
        channel_avatar_url,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams: Vec::new(),
        hls_manifest_url,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    if !has_playable_streams(&manifest) {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "Vimeo player config contained no progressive or HLS streams".to_owned(),
        )));
    }

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::Vimeo,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn extract_dailymotion(
    agent: &ureq::Agent,
    raw_url: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let video_key = parse_dailymotion_id(raw_url).ok_or_else(|| {
        ExtractError::Media(MediaError::Unavailable(format!(
            "could not parse Dailymotion video ID from `{raw_url}`"
        )))
    })?;

    let api_url = format!(
        "https://www.dailymotion.com/player/metadata/video/{}",
        percent_encode_component(&video_key)
    );
    let body = http_get_text(agent, &api_url, &[("Accept", "application/json")])?;
    parse_dailymotion_metadata_json(&video_key, &body)
}

/// Parses a Dailymotion `/player/metadata/video/<id>` JSON document into a [`UniversalMediaResult`].
///
/// # Errors
/// Returns [`ExtractError::Media`] if JSON decoding fails or no playable streams are present.
pub fn parse_dailymotion_metadata_json(
    fallback_id: &str,
    json: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let root: Value = serde_json::from_str(json).map_err(|err| {
        ExtractError::Media(MediaError::Parse(format!("dailymotion json: {err}")))
    })?;

    if let Some(err_obj) = root.get("error") {
        let msg = json_str(err_obj, "raw_message")
            .or_else(|| json_str(err_obj, "title"))
            .unwrap_or_else(|| "Dailymotion video unavailable".to_owned());
        return Err(ExtractError::Media(MediaError::Unavailable(msg)));
    }

    let raw_id = json_str(&root, "id").unwrap_or_else(|| fallback_id.to_owned());
    let video_id = make_fallback_video_id("dm", &raw_id);
    let title = json_str(&root, "title").unwrap_or_else(|| raw_id.clone());
    let description = json_str(&root, "description").unwrap_or_default();
    let duration_secs = json_u64(root.get("duration"));
    let published_unix = root.get("created_time").and_then(Value::as_i64);
    let is_live = root
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|m| m.eq_ignore_ascii_case("live"));

    let owner = root.get("owner");
    let channel_name = owner
        .and_then(|o| json_str(o, "screenname").or_else(|| json_str(o, "username")))
        .unwrap_or_else(|| "Dailymotion".to_owned());
    let channel_key = owner
        .and_then(|o| json_str(o, "id").or_else(|| json_str(o, "username")))
        .unwrap_or_else(|| channel_name.clone());
    let channel_id = make_fallback_channel_id("dm", &channel_key);
    let channel_avatar_url = owner
        .and_then(|o| o.get("avatars"))
        .and_then(pick_highest_numeric_url);
    let thumbnail_url = root.get("posters").and_then(pick_highest_numeric_url);

    let mut hls_manifest_url: Option<String> = None;
    let mut video_streams: Vec<VideoStream> = Vec::new();

    if let Some(qualities) = root.get("qualities").and_then(Value::as_object) {
        for (q_key, entries_val) in qualities {
            let Some(entries) = entries_val.as_array() else {
                continue;
            };
            let parsed_height = q_key
                .split('@')
                .next()
                .and_then(|h| h.parse::<u32>().ok())
                .unwrap_or(0);
            for entry in entries {
                let Some(url) = json_str(entry, "url") else {
                    continue;
                };
                let mime = json_str(entry, "type").unwrap_or_else(|| "video/mp4".to_owned());
                let is_hls = mime.to_ascii_lowercase().contains("mpegurl")
                    || strip_query_and_fragment(&url)
                        .to_ascii_lowercase()
                        .ends_with(".m3u8");
                if is_hls {
                    if hls_manifest_url.is_none() || q_key == "auto" {
                        hls_manifest_url = Some(url.clone());
                    }
                    if parsed_height > 0 {
                        video_streams.push(VideoStream {
                            url,
                            mime_type: mime,
                            height: parsed_height,
                            fps: 30,
                            bitrate_bps: 0,
                            is_hdr: false,
                            has_audio: true,
                        });
                    }
                } else {
                    video_streams.push(VideoStream {
                        url,
                        mime_type: mime,
                        height: parsed_height,
                        fps: 30,
                        bitrate_bps: 0,
                        is_hdr: false,
                        has_audio: true,
                    });
                }
            }
        }
    }

    dedup_and_sort_video_streams(&mut video_streams);

    let mut captions = Vec::new();
    if let Some(sub_data) = root
        .get("subtitles")
        .and_then(|s| s.get("data"))
        .and_then(Value::as_object)
    {
        for (lang, info) in sub_data {
            let label = json_str(info, "label").unwrap_or_else(|| lang.clone());
            if let Some(url) = info
                .get("urls")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)
                .filter(|u| !u.trim().is_empty())
            {
                captions.push(CaptionTrack {
                    language_code: lang.clone(),
                    label,
                    url: url.trim().to_owned(),
                    is_auto_generated: false,
                });
            }
        }
    }

    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count: None,
        published_unix,
        thumbnail_url,
        kind: if is_live {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description,
        like_count: None,
        channel_verified: false,
        channel_avatar_url,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams: Vec::new(),
        hls_manifest_url,
        captions,
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    if !has_playable_streams(&manifest) {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "Dailymotion metadata contained no playable HLS or video streams".to_owned(),
        )));
    }

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::Dailymotion,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn extract_odysee(
    agent: &ureq::Agent,
    raw_url: &str,
    sidecar: Option<&SidecarExtractor>,
) -> Result<UniversalMediaResult, ExtractError> {
    let oembed_url = format!(
        "https://odysee.com/$/oembed?url={}&format=json",
        percent_encode_component(raw_url)
    );
    let oembed_json = http_get_text(agent, &oembed_url, &[("Accept", "application/json")]).ok();
    let html = http_get_text(agent, raw_url, &[("Accept", "text/html")]).ok();

    if let Some(ref page_html) = html
        && let Ok(result) = parse_odysee_page(raw_url, page_html, oembed_json.as_deref())
    {
        return Ok(result);
    }

    if let Some(sc) = sidecar.filter(|s| s.is_available()) {
        let fallback_id = make_fallback_video_id("odysee", raw_url);
        let (details, manifest) = sc
            .extract_url(raw_url, &fallback_id)
            .map_err(ExtractError::Media)?;
        return Ok(UniversalMediaResult {
            platform: MediaPlatformKind::Odysee,
            details,
            manifest,
            episodes: Vec::new(),
        });
    }

    Err(ExtractError::Media(MediaError::Unavailable(
        "Odysee claim page did not expose a direct media stream URL; install the optional yt-dlp pack for fallback extraction".to_owned(),
    )))
}

/// Parses an Odysee claim HTML document (JSON-LD `VideoObject` + OpenGraph tags) and optional
/// oEmbed JSON into a [`UniversalMediaResult`].
///
/// # Errors
/// Returns [`ExtractError::Media`] if no playable media stream URL can be located.
pub fn parse_odysee_page(
    page_url: &str,
    html: &str,
    oembed_json: Option<&str>,
) -> Result<UniversalMediaResult, ExtractError> {
    let ld_obj = extract_json_ld_video_object(html);
    let oembed = oembed_json.and_then(|raw| serde_json::from_str::<Value>(raw).ok());

    let title = ld_obj
        .as_ref()
        .and_then(|ld| json_str(ld, "name"))
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "title")))
        .or_else(|| extract_meta_content(html, "og:title"))
        .unwrap_or_else(|| derive_title_from_url(strip_query_and_fragment(page_url), "Odysee"));
    let description = ld_obj
        .as_ref()
        .and_then(|ld| json_str(ld, "description"))
        .or_else(|| extract_meta_content(html, "og:description"))
        .unwrap_or_default();
    let channel_name = ld_obj
        .as_ref()
        .and_then(|ld| ld.get("author"))
        .and_then(|a| json_str(a, "name"))
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "author_name")))
        .or_else(|| extract_odysee_channel_from_url(page_url))
        .unwrap_or_else(|| "Odysee Creator".to_owned());
    let thumbnail_url = ld_obj
        .as_ref()
        .and_then(|ld| json_str_or_first(ld.get("thumbnailUrl")))
        .or_else(|| oembed.as_ref().and_then(|o| json_str(o, "thumbnail_url")))
        .or_else(|| extract_meta_content(html, "og:image"));
    let duration_secs = ld_obj
        .as_ref()
        .and_then(|ld| json_str(ld, "duration"))
        .and_then(|d| parse_iso8601_duration_secs(&d));
    let published_unix = ld_obj
        .as_ref()
        .and_then(|ld| json_str(ld, "uploadDate"))
        .and_then(|ts| parse_rfc3339_unix(&ts));

    let content_url = ld_obj
        .as_ref()
        .and_then(|ld| json_str(ld, "contentUrl"))
        .or_else(|| extract_meta_content(html, "og:video:secure_url"))
        .or_else(|| extract_meta_content(html, "og:video:url"))
        .or_else(|| extract_meta_content(html, "og:video"))
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));

    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut hls_manifest_url = None;

    if let Some(stream_url) = content_url {
        let clean = strip_query_and_fragment(&stream_url);
        let ext = path_extension_lower(clean).unwrap_or_default();
        if ext == "m3u8" {
            hls_manifest_url = Some(stream_url);
        } else if matches!(
            ext.as_str(),
            "mp3" | "flac" | "opus" | "ogg" | "wav" | "aac" | "m4a"
        ) {
            audio_streams.push(AudioStream {
                url: stream_url,
                mime_type: mime_for_media_extension(&ext).to_owned(),
                bitrate_bps: 0,
                language: None,
                track_name: None,
            });
        } else {
            let mime = if ext.is_empty() {
                "video/mp4".to_owned()
            } else {
                mime_for_media_extension(&ext).to_owned()
            };
            video_streams.push(VideoStream {
                url: stream_url,
                mime_type: mime,
                height: 0,
                fps: 30,
                bitrate_bps: 0,
                is_hdr: false,
                has_audio: true,
            });
        }
    }

    let video_id = make_fallback_video_id("odysee", page_url);
    let channel_id = make_fallback_channel_id("odysee", &channel_name);
    let summary = VideoSummary {
        id: video_id.clone(),
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count: None,
        published_unix,
        thumbnail_url,
        kind: FeedKind::Videos,
        is_live: false,
        is_upcoming: false,
    };

    let details = VideoDetails {
        summary,
        description,
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url,
        captions: Vec::new(),
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: None,
    };

    if !has_playable_streams(&manifest) {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "Odysee page contained no direct contentUrl stream".to_owned(),
        )));
    }

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::Odysee,
        details,
        manifest,
        episodes: Vec::new(),
    })
}

fn extract_podcast_feed(
    agent: &ureq::Agent,
    raw_url: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let xml = http_get_text(
        agent,
        raw_url,
        &[(
            "Accept",
            "application/rss+xml, application/atom+xml, application/xml, text/xml",
        )],
    )?;
    parse_podcast_feed_xml(raw_url, &xml)
}

#[derive(Default)]
struct PodcastEpisodeDraft {
    guid: String,
    title: String,
    description: String,
    pub_date: String,
    duration_raw: String,
    image_url: Option<String>,
    enclosure_url: Option<String>,
    enclosure_type: Option<String>,
    transcripts: Vec<CaptionTrack>,
}

#[derive(Default)]
struct PodcastFeedState {
    in_item: bool,
    in_channel_image: bool,
    in_author: bool,
    current_tag: String,
    feed_title: String,
    feed_author: String,
    feed_description: String,
    feed_image: Option<String>,
    current_episode: PodcastEpisodeDraft,
    episodes: Vec<PodcastEpisodeDraft>,
}

impl PodcastFeedState {
    fn begin_item(&mut self) {
        self.in_item = true;
        self.in_author = false;
        self.current_tag.clear();
        self.current_episode = PodcastEpisodeDraft::default();
    }

    fn finish_item(&mut self) {
        self.in_item = false;
        self.in_author = false;
        self.current_tag.clear();
        let draft = std::mem::take(&mut self.current_episode);
        if draft.enclosure_url.is_some() {
            self.episodes.push(draft);
        }
    }

    fn push_text(&mut self, text: &str) {
        if self.in_item {
            match self.current_tag.as_str() {
                "title" => self.current_episode.title.push_str(text),
                "description" | "itunes:summary" | "content:encoded" | "summary" => {
                    if self.current_episode.description.is_empty()
                        || self.current_tag == "description"
                    {
                        self.current_episode.description.push_str(text);
                    }
                }
                "guid" | "id" => self.current_episode.guid.push_str(text),
                "pubdate" | "published" | "updated" => self.current_episode.pub_date.push_str(text),
                "itunes:duration" => self.current_episode.duration_raw.push_str(text),
                _ => {}
            }
            return;
        }

        if self.in_channel_image && self.current_tag == "url" {
            let trimmed = text.trim();
            if !trimmed.is_empty() && self.feed_image.is_none() {
                self.feed_image = Some(trimmed.to_owned());
            }
            return;
        }

        match self.current_tag.as_str() {
            "title" if !self.in_author => self.feed_title.push_str(text),
            "itunes:author" => self.feed_author.push_str(text),
            "name" if self.in_author => self.feed_author.push_str(text),
            "description" | "itunes:summary" | "subtitle" => {
                self.feed_description.push_str(text);
            }
            _ => {}
        }
    }

    fn inspect_attrs(&mut self, e: &quick_xml::events::BytesStart<'_>, tag_lower: &str) {
        if !self.in_item {
            if tag_lower == "itunes:image"
                && self.feed_image.is_none()
                && let Some(href) = get_xml_attr(e, "href")
            {
                self.feed_image = Some(href);
            }
            return;
        }

        match tag_lower {
            "enclosure" => {
                if let Some(url) = get_xml_attr(e, "url") {
                    self.current_episode.enclosure_url = Some(url);
                    self.current_episode.enclosure_type = get_xml_attr(e, "type");
                }
            }
            "link" => {
                let rel = get_xml_attr(e, "rel").unwrap_or_default();
                if rel.eq_ignore_ascii_case("enclosure")
                    && let Some(href) = get_xml_attr(e, "href")
                {
                    self.current_episode.enclosure_url = Some(href);
                    self.current_episode.enclosure_type = get_xml_attr(e, "type");
                }
            }
            "media:content" => {
                if self.current_episode.enclosure_url.is_none()
                    && let Some(url) = get_xml_attr(e, "url")
                {
                    let mime = get_xml_attr(e, "type");
                    let is_media = mime
                        .as_deref()
                        .is_some_and(|m| m.starts_with("audio/") || m.starts_with("video/"))
                        || path_extension_lower(strip_query_and_fragment(&url)).is_some_and(
                            |ext| {
                                matches!(
                                    ext.as_str(),
                                    "mp3"
                                        | "m4a"
                                        | "ogg"
                                        | "opus"
                                        | "flac"
                                        | "wav"
                                        | "aac"
                                        | "mp4"
                                        | "webm"
                                        | "mkv"
                                        | "m3u8"
                                )
                            },
                        );
                    if is_media {
                        self.current_episode.enclosure_url = Some(url);
                        self.current_episode.enclosure_type = mime;
                    }
                }
            }
            "itunes:image" => {
                if let Some(href) = get_xml_attr(e, "href") {
                    self.current_episode.image_url = Some(href);
                }
            }
            "media:thumbnail" => {
                if self.current_episode.image_url.is_none()
                    && let Some(url) = get_xml_attr(e, "url")
                {
                    self.current_episode.image_url = Some(url);
                }
            }
            "podcast:transcript" => {
                if let Some(url) = get_xml_attr(e, "url") {
                    let lang = get_xml_attr(e, "language").unwrap_or_else(|| "und".to_owned());
                    let mime = get_xml_attr(e, "type").unwrap_or_default();
                    let label = if mime.is_empty() {
                        lang.clone()
                    } else {
                        format!("{lang} ({mime})")
                    };
                    self.current_episode.transcripts.push(CaptionTrack {
                        language_code: lang,
                        label,
                        url,
                        is_auto_generated: false,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Parses a Podcast RSS 2.0 or Atom XML feed into a [`UniversalMediaResult`], populating
/// `details` and `manifest` from the latest playable episode and `episodes` with every feed
/// episode.
///
/// # Errors
/// Returns [`ExtractError::Xml`] on malformed XML or [`ExtractError::Media`] if the feed contains
/// no playable `<enclosure>` entries.
pub fn parse_podcast_feed_xml(
    feed_url: &str,
    xml: &str,
) -> Result<UniversalMediaResult, ExtractError> {
    let mut reader = Reader::from_str(xml);
    let mut state = PodcastFeedState::default();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let tag_lower = e.name().as_ref().to_ascii_lowercase();
                if tag_lower == "item" || tag_lower == "entry" {
                    state.begin_item();
                } else if tag_lower == "image" && !state.in_item {
                    state.in_channel_image = true;
                } else if tag_lower == "author" {
                    state.in_author = true;
                } else {
                    state.inspect_attrs(e, &tag_lower);
                    state.current_tag = tag_lower;
                }
            }
            Ok(Event::Empty(ref e)) => {
                let tag_lower = e.name().as_ref().to_ascii_lowercase();
                state.inspect_attrs(e, &tag_lower);
            }
            Ok(Event::Text(ref e)) => {
                state.push_text(&e.xml10_content());
            }
            Ok(Event::CData(ref e)) => {
                state.push_text(&e.xml10_content());
            }
            Ok(Event::GeneralRef(ref e)) => {
                let resolved = resolve_xml_ref(e);
                state.push_text(&resolved);
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let tag_lower = qname.as_ref().to_ascii_lowercase();
                if (tag_lower == "item" || tag_lower == "entry") && state.in_item {
                    state.finish_item();
                } else if tag_lower == "image" && !state.in_item {
                    state.in_channel_image = false;
                } else if tag_lower == "author" {
                    state.in_author = false;
                } else if state.current_tag == tag_lower {
                    state.current_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(ExtractError::Xml(err)),
            _ => {}
        }
    }

    if state.episodes.is_empty() {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "podcast feed contained no playable media enclosures".to_owned(),
        )));
    }

    let host = extract_host(feed_url).unwrap_or_else(|| "Podcast".to_owned());
    let channel_name = non_empty_trimmed(&state.feed_title)
        .or_else(|| non_empty_trimmed(&state.feed_author))
        .unwrap_or(host);
    let channel_id = make_fallback_channel_id("pod", feed_url);
    let channel_avatar_url = state.feed_image.clone();
    let fallback_desc = strip_html_tags(state.feed_description.trim());

    let mut episodes = Vec::with_capacity(state.episodes.len());
    let mut primary_details: Option<VideoDetails> = None;
    let mut primary_manifest: Option<StreamManifest> = None;

    for (idx, draft) in state.episodes.into_iter().enumerate() {
        let Some(enclosure_url) = draft.enclosure_url else {
            continue;
        };
        let key_seed = non_empty_trimmed(&draft.guid).unwrap_or_else(|| enclosure_url.clone());
        let ep_id = make_fallback_video_id("pod", &key_seed);
        let ep_title = non_empty_trimmed(&draft.title)
            .unwrap_or_else(|| format!("{channel_name} Episode {}", idx + 1));
        let ep_duration = parse_podcast_duration_secs(draft.duration_raw.trim());
        let ep_published = parse_podcast_timestamp(draft.pub_date.trim());
        let ep_thumb = draft.image_url.or_else(|| state.feed_image.clone());

        let summary = VideoSummary {
            id: ep_id.clone(),
            title: ep_title,
            channel_id: channel_id.clone(),
            channel_name: channel_name.clone(),
            duration_secs: ep_duration,
            view_count: None,
            published_unix: ep_published,
            thumbnail_url: ep_thumb,
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        };

        if primary_details.is_none() {
            let desc = non_empty_trimmed(&strip_html_tags(draft.description.trim()))
                .unwrap_or_else(|| fallback_desc.clone());
            let mime = draft
                .enclosure_type
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    let ext = path_extension_lower(strip_query_and_fragment(&enclosure_url))
                        .unwrap_or_default();
                    mime_for_media_extension(&ext).to_owned()
                });
            let mime_lower = mime.to_ascii_lowercase();
            let mut video_streams = Vec::new();
            let mut audio_streams = Vec::new();
            let mut hls_manifest_url = None;

            if mime_lower.contains("mpegurl")
                || strip_query_and_fragment(&enclosure_url)
                    .to_ascii_lowercase()
                    .ends_with(".m3u8")
            {
                hls_manifest_url = Some(enclosure_url);
            } else if mime_lower.starts_with("video/") {
                video_streams.push(VideoStream {
                    url: enclosure_url,
                    mime_type: mime,
                    height: 0,
                    fps: 30,
                    bitrate_bps: 0,
                    is_hdr: false,
                    has_audio: true,
                });
            } else {
                audio_streams.push(AudioStream {
                    url: enclosure_url,
                    mime_type: mime,
                    bitrate_bps: 0,
                    language: None,
                    track_name: Some("Podcast Episode".to_owned()),
                });
            }

            primary_details = Some(VideoDetails {
                summary: summary.clone(),
                description: desc,
                like_count: None,
                channel_verified: false,
                channel_avatar_url: channel_avatar_url.clone(),
                chapters: Vec::new(),
                playability: VideoPlayability::Playable,
                related: Vec::new(),
            });
            primary_manifest = Some(StreamManifest {
                video_id: ep_id,
                video_streams,
                audio_streams,
                hls_manifest_url,
                captions: draft.transcripts,
                storyboard: None,
                expires_at_unix: None,
                stream_user_agent: None,
            });
        }

        episodes.push(summary);
    }

    let (Some(details), Some(manifest)) = (primary_details, primary_manifest) else {
        return Err(ExtractError::Media(MediaError::Unavailable(
            "podcast feed contained no playable media enclosures".to_owned(),
        )));
    };

    Ok(UniversalMediaResult {
        platform: MediaPlatformKind::PodcastRss,
        details,
        manifest,
        episodes,
    })
}

fn extract_sidecar_only_platform(
    platform: MediaPlatformKind,
    raw_url: &str,
    sidecar: Option<&SidecarExtractor>,
) -> Result<UniversalMediaResult, ExtractError> {
    if let Some(sc) = sidecar.filter(|s| s.is_available()) {
        let prefix = match platform {
            MediaPlatformKind::Twitch => "tw",
            MediaPlatformKind::Rumble => "rm",
            _ => "ext",
        };
        let fallback_id = make_fallback_video_id(prefix, raw_url);
        let (details, manifest) = sc
            .extract_url(raw_url, &fallback_id)
            .map_err(ExtractError::Media)?;
        return Ok(UniversalMediaResult {
            platform,
            details,
            manifest,
            episodes: Vec::new(),
        });
    }

    Err(ExtractError::Media(MediaError::BackendUnavailable(
        format!(
            "{} extraction requires the optional yt-dlp pack for live or DRM-protected streams. Install the Extractor and Downloads pack in Settings to play {} links.",
            platform.display_name(),
            platform.display_name()
        ),
    )))
}

fn http_get_text(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<String, ExtractError> {
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut response = req.call().map_err(|err| match err {
        ureq::Error::StatusCode(404) => {
            ExtractError::Media(MediaError::NotFound(format!("resource not found: {url}")))
        }
        ureq::Error::StatusCode(403) => ExtractError::Media(MediaError::Unavailable(format!(
            "access denied for resource: {url}"
        ))),
        ureq::Error::StatusCode(429) => ExtractError::Media(MediaError::RateLimited(format!(
            "rate limited requesting: {url}"
        ))),
        other => ExtractError::Media(MediaError::Network(format!("HTTP GET {url}: {other}"))),
    })?;

    response
        .body_mut()
        .read_to_string()
        .map_err(|err| ExtractError::Media(MediaError::Network(format!("read body {url}: {err}"))))
}

fn parse_peertube_origin_and_id(raw_url: &str) -> Option<(String, String)> {
    let clean = strip_query_and_fragment(raw_url.trim());
    let scheme_end = clean.find("://")?;
    let after_scheme = &clean[scheme_end + 3..];
    let slash_idx = after_scheme.find('/')?;
    let origin = &clean[..scheme_end + 3 + slash_idx];
    let path = &after_scheme[slash_idx..];

    let rest = path
        .strip_prefix("/w/")
        .or_else(|| path.strip_prefix("/videos/watch/"))?;
    let video_id = rest.split('/').next().unwrap_or("").trim();
    if video_id.is_empty() {
        return None;
    }
    Some((origin.to_owned(), video_id.to_owned()))
}

fn parse_internet_archive_id(raw_url: &str) -> Option<String> {
    let clean = strip_query_and_fragment(raw_url.trim());
    let (_, rest) = clean.split_once("/details/")?;
    let id = rest.split('/').next().unwrap_or("").trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_owned())
    }
}

fn parse_vimeo_id(raw_url: &str) -> Option<String> {
    let clean = strip_query_and_fragment(raw_url.trim());
    let scheme_end = clean.find("://")?;
    let after_scheme = &clean[scheme_end + 3..];
    let path = after_scheme.split_once('/')?.1;
    for seg in path.split('/') {
        let trimmed = seg.trim();
        if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn parse_dailymotion_id(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    if let Some((_, query)) = without_frag.split_once('?') {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("video=")
                && !val.trim().is_empty()
            {
                return Some(val.trim().to_owned());
            }
        }
    }
    let clean = strip_query_and_fragment(without_frag);
    if let Some((_, rest)) = clean.split_once("/video/") {
        let id = rest.split(['/', '_']).next().unwrap_or("").trim();
        if !id.is_empty() {
            return Some(id.to_owned());
        }
    }
    if let Some(rest) = strip_http_host_prefix(clean, "dai.ly/") {
        let id = rest.split('/').next().unwrap_or("").trim();
        if !id.is_empty() {
            return Some(id.to_owned());
        }
    }
    None
}

fn extract_odysee_channel_from_url(raw_url: &str) -> Option<String> {
    let clean = strip_query_and_fragment(raw_url);
    let (_, rest) = clean.split_once("/@")?;
    let seg = rest.split('/').next().unwrap_or("");
    let handle = seg.split(':').next().unwrap_or(seg).trim();
    if handle.is_empty() {
        None
    } else {
        Some(format!("@{handle}"))
    }
}

fn extract_json_ld_video_object(html: &str) -> Option<Value> {
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(rel_start) = lower[cursor..].find("<script") {
        let tag_start = cursor + rel_start;
        let Some(rel_tag_end) = lower[tag_start..].find('>') else {
            break;
        };
        let open_tag_end = tag_start + rel_tag_end + 1;
        let open_tag = &lower[tag_start..open_tag_end];
        let Some(rel_close) = lower[open_tag_end..].find("</script>") else {
            break;
        };
        let close_pos = open_tag_end + rel_close;
        cursor = close_pos + "</script>".len();

        if !open_tag.contains("ld+json") {
            continue;
        }
        let body = html[open_tag_end..close_pos].trim();
        let Ok(parsed) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        if let Some(found) = find_video_ld_node(&parsed) {
            return Some(found);
        }
    }
    None
}

fn find_video_ld_node(val: &Value) -> Option<Value> {
    match val {
        Value::Object(map) => {
            let is_media = map.get("@type").and_then(Value::as_str).is_some_and(|t| {
                t.eq_ignore_ascii_case("VideoObject") || t.eq_ignore_ascii_case("AudioObject")
            });
            if is_media {
                return Some(val.clone());
            }
            if let Some(graph) = map.get("@graph") {
                return find_video_ld_node(graph);
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_video_ld_node),
        _ => None,
    }
}

fn extract_meta_content(html: &str, property_or_name: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let needle = property_or_name.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(rel_start) = lower[cursor..].find("<meta") {
        let tag_start = cursor + rel_start;
        let Some(rel_end) = lower[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end + 1;
        let raw_tag = &html[tag_start..tag_end];
        let lower_tag = &lower[tag_start..tag_end];
        cursor = tag_end;

        let prop_match = lower_tag.contains(&format!("property=\"{needle}\""))
            || lower_tag.contains(&format!("property='{needle}'"))
            || lower_tag.contains(&format!("name=\"{needle}\""))
            || lower_tag.contains(&format!("name='{needle}'"));
        if !prop_match {
            continue;
        }
        if let Some(content) = extract_html_attr(raw_tag, "content") {
            let decoded = decode_basic_html_entities(content.trim());
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    None
}

fn extract_html_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let attr_lower = attr.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let pattern = format!("{attr_lower}={quote}");
        if let Some(idx) = lower.find(&pattern) {
            let val_start = idx + pattern.len();
            if let Some(rel_end) = tag[val_start..].find(quote) {
                return Some(&tag[val_start..val_start + rel_end]);
            }
        }
    }
    None
}

fn dedup_and_sort_video_streams(streams: &mut Vec<VideoStream>) {
    streams.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
            .then_with(|| a.url.cmp(&b.url))
    });
    let mut seen = Vec::with_capacity(streams.len());
    streams.retain(|s| {
        if seen.iter().any(|u| u == &s.url) {
            false
        } else {
            seen.push(s.url.clone());
            true
        }
    });
}

fn pick_highest_numeric_url(obj: &Value) -> Option<String> {
    let map = obj.as_object()?;
    let mut best: Option<(u32, String)> = None;
    for (k, v) in map {
        let Some(url) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let rank = k.parse::<u32>().unwrap_or(0);
        if best.as_ref().is_none_or(|(cur, _)| rank >= *cur) {
            best = Some((rank, url.to_owned()));
        }
    }
    best.map(|(_, u)| u)
}

fn resolve_relative_url(origin: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_owned()
    } else if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if trimmed.starts_with('/') {
        format!("{}{}", origin.trim_end_matches('/'), trimmed)
    } else {
        format!("{}/{}", origin.trim_end_matches('/'), trimmed)
    }
}

fn strip_query_and_fragment(raw: &str) -> &str {
    let no_frag = raw.split('#').next().unwrap_or(raw);
    no_frag.split('?').next().unwrap_or(no_frag)
}

fn strip_http_host_prefix<'a>(raw: &'a str, host_with_slash: &str) -> Option<&'a str> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    if rest.len() >= host_with_slash.len()
        && rest.is_char_boundary(host_with_slash.len())
        && rest[..host_with_slash.len()].eq_ignore_ascii_case(host_with_slash)
    {
        Some(&rest[host_with_slash.len()..])
    } else {
        None
    }
}

fn extract_host(raw_url: &str) -> Option<String> {
    let after_scheme = raw_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw_url.trim().strip_prefix("http://"))?;
    let host_port = after_scheme.split('/').next()?;
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .trim_start_matches("www.");
    if host.is_empty() {
        None
    } else {
        Some(host.to_owned())
    }
}

fn path_extension_lower(path_only: &str) -> Option<String> {
    let segment = path_only.rsplit('/').next()?;
    let (_, ext) = segment.rsplit_once('.')?;
    let clean = ext.trim().to_ascii_lowercase();
    if clean.is_empty() { None } else { Some(clean) }
}

fn derive_title_from_url(path_only: &str, fallback: &str) -> String {
    let raw_segment = path_only.rsplit('/').next().unwrap_or("");
    let stem = raw_segment
        .rsplit_once('.')
        .map_or(raw_segment, |(head, _)| head);
    let decoded = percent_decode_path(stem);
    let cleaned = decoded.replace(['_', '-'], " ");
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        fallback.to_owned()
    } else {
        collapsed
    }
}

fn mime_for_media_extension(ext: &str) -> &'static str {
    match ext {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "m3u8" => "application/x-mpegURL",
        "mpd" => "application/dash+xml",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "opus" => "audio/opus",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "m4a" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

fn make_fallback_video_id(prefix: &str, seed: &str) -> VideoId {
    let sanitized: String = seed
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(64)
        .collect();
    let candidate = if sanitized.is_empty() {
        format!("{prefix}-{:016x}", fnv1a_64(seed.as_bytes()))
    } else {
        format!("{prefix}-{sanitized}")
    };
    VideoId::try_new(&candidate).unwrap_or_else(|_| {
        // Fallback token uses only ASCII prefix + 16 hex digits, always valid under 256 bytes.
        let hashed = format!("{prefix}-{:016x}", fnv1a_64(seed.as_bytes()));
        VideoId::try_new(&hashed).unwrap_or_else(|_| {
            // Guaranteed fallback with fixed alphanumeric literal.
            VideoId::try_new("media-0").expect("static alphanumeric video id")
        })
    })
}

fn make_fallback_channel_id(prefix: &str, seed: &str) -> ChannelId {
    let hashed = format!("{prefix}-ch-{:016x}", fnv1a_64(seed.as_bytes()));
    ChannelId::try_new(&hashed)
        .unwrap_or_else(|_| ChannelId::try_new("media-channel-0").expect("static channel id"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn json_str(obj: &Value, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn json_str_or_first(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => non_empty_trimmed(s),
        Value::Array(arr) => arr
            .iter()
            .find_map(|item| item.as_str().and_then(non_empty_trimmed)),
        _ => None,
    }
}

fn json_u64(val: Option<&Value>) -> Option<u64> {
    match val? {
        Value::Number(n) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f.round() as u64)
        }),
        Value::String(s) => {
            let trimmed = s.trim();
            trimmed.parse::<u64>().ok().or_else(|| {
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f.round() as u64)
            })
        }
        _ => None,
    }
}

fn json_f64(val: Option<&Value>) -> Option<f64> {
    match val? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_basic_html_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_basic_html_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn get_xml_attr(e: &quick_xml::events::BytesStart<'_>, attr_name: &str) -> Option<String> {
    let attr = e.try_get_attribute(attr_name).ok()??;
    let val = attr.normalized_value(XmlVersion::Implicit1_0).ok()?;
    non_empty_trimmed(&val)
}

fn resolve_xml_ref(reference: &BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return ch.to_string();
    }
    match reference.as_ref() {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        "nbsp" => " ".to_owned(),
        other => format!("&{other};"),
    }
}

fn percent_encode_component(input: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn percent_encode_path(input: &str) -> String {
    input
        .split('/')
        .map(percent_encode_component)
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                from_hex_nibble(bytes[idx + 1]),
                from_hex_nibble(bytes[idx + 2]),
            )
        {
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn from_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_podcast_duration_secs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains(':') {
        return trimmed.parse::<u64>().ok().or_else(|| {
            trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round() as u64)
        });
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: u64 = mm.trim().parse().ok()?;
            let s: f64 = ss.trim().parse().ok()?;
            if !s.is_finite() || s < 0.0 {
                return None;
            }
            m.checked_mul(60)?.checked_add(s.round() as u64)
        }
        [hh, mm, ss] => {
            let h: u64 = hh.trim().parse().ok()?;
            let m: u64 = mm.trim().parse().ok()?;
            let s: f64 = ss.trim().parse().ok()?;
            if !s.is_finite() || s < 0.0 {
                return None;
            }
            h.checked_mul(3600)?
                .checked_add(m.checked_mul(60)?)?
                .checked_add(s.round() as u64)
        }
        _ => None,
    }
}

fn parse_iso8601_duration_secs(raw: &str) -> Option<u64> {
    let upper = raw.trim().to_ascii_uppercase();
    let rest = upper.strip_prefix('P')?;
    let time_part = rest.split_once('T').map_or(rest, |(_, t)| t);
    let mut total: u64 = 0;
    let mut current = String::new();
    let mut saw_unit = false;

    for ch in time_part.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            current.push(ch);
        } else {
            let val: f64 = current.parse().ok()?;
            if !val.is_finite() || val < 0.0 {
                return None;
            }
            let mult = match ch {
                'H' => 3600.0,
                'M' => 60.0,
                'S' => 1.0,
                _ => return None,
            };
            total = total.checked_add((val * mult).round() as u64)?;
            current.clear();
            saw_unit = true;
        }
    }

    saw_unit.then_some(total)
}

fn parse_ia_timestamp(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Some(ts) = parse_rfc3339_unix(trimmed) {
        return Some(ts);
    }
    // Internet Archive commonly uses `YYYY-MM-DD HH:MM:SS` in UTC.
    if trimmed.len() == 19 && trimmed.is_ascii() && trimmed.as_bytes()[10] == b' ' {
        let normalized = format!("{}T{}Z", &trimmed[..10], &trimmed[11..]);
        return parse_rfc3339_unix(&normalized);
    }
    if trimmed.len() == 10 && trimmed.is_ascii() {
        let normalized = format!("{trimmed}T00:00:00Z");
        return parse_rfc3339_unix(&normalized);
    }
    None
}

fn parse_podcast_timestamp(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    parse_rfc3339_unix(trimmed).or_else(|| parse_rfc2822_unix(trimmed))
}

fn parse_rfc2822_unix(raw: &str) -> Option<i64> {
    let after_weekday = raw.split_once(',').map_or(raw, |(_, rest)| rest).trim();
    let tokens: Vec<&str> = after_weekday.split_whitespace().collect();
    if tokens.len() < 4 {
        return None;
    }
    let day: u32 = tokens[0].parse().ok()?;
    let month: u32 = match tokens[1].to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = tokens[2].parse().ok()?;
    if (0..70).contains(&year) {
        year += 2000;
    } else if (70..100).contains(&year) {
        year += 1900;
    }

    let time_parts: Vec<&str> = tokens[3].split(':').collect();
    let hour: i64 = time_parts.first()?.parse().ok()?;
    let minute: i64 = time_parts.get(1)?.parse().ok()?;
    let second: i64 = time_parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let tz_offset: i64 = match tokens.get(4).copied().unwrap_or("GMT") {
        "GMT" | "UTC" | "UT" | "Z" => 0,
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        num if num.len() == 5 && (num.starts_with('+') || num.starts_with('-')) => {
            let sign = if num.starts_with('-') { -1 } else { 1 };
            let tz_h: i64 = num.get(1..3)?.parse().ok()?;
            let tz_m: i64 = num.get(3..5)?.parse().ok()?;
            sign * (tz_h * 3600 + tz_m * 60)
        }
        _ => 0,
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - tz_offset)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<UniversalMediaResult>();
    };

    #[test]
    fn parses_peertube_video_json_with_mp4_hls_and_captions() {
        let json = r#"{
            "id": 42,
            "uuid": "11111111-2222-3333-4444-555555555555",
            "shortUUID": "abc123XYZ",
            "name": "Federated Video Architecture",
            "description": "Deep dive into ActivityPub media streaming.",
            "duration": 600,
            "views": 12450,
            "likes": 890,
            "isLive": false,
            "publishedAt": "2026-12-20T12:00:00.000Z",
            "previewPath": "/static/previews/preview.jpg",
            "channel": {
                "name": "systems_channel",
                "displayName": "Systems Engineering",
                "host": "peertube.example",
                "avatar": { "path": "/lazy-static/avatars/ch.png" }
            },
            "files": [
                {
                    "resolution": { "id": 720, "label": "720p" },
                    "fps": 30,
                    "size": 75000000,
                    "fileUrl": "https://peertube.example/static/web-videos/720.mp4"
                }
            ],
            "streamingPlaylists": [
                {
                    "id": 1,
                    "type": 1,
                    "playlistUrl": "https://peertube.example/static/streaming-playlists/hls/master.m3u8",
                    "files": [
                        {
                            "resolution": { "id": 1080, "label": "1080p" },
                            "fps": 60,
                            "size": 150000000,
                            "fileUrl": "https://peertube.example/static/streaming-playlists/hls/1080.mp4"
                        }
                    ]
                }
            ],
            "captions": [
                {
                    "language": { "id": "en", "label": "English" },
                    "captionPath": "/lazy-static/video-captions/en.vtt"
                }
            ]
        }"#;

        let res = parse_peertube_video_json("https://peertube.example", json)
            .expect("parse peertube json");
        assert_eq!(res.platform, MediaPlatformKind::PeerTube);
        assert_eq!(res.details.summary.title, "Federated Video Architecture");
        assert_eq!(res.details.summary.channel_name, "Systems Engineering");
        assert_eq!(res.details.summary.duration_secs, Some(600));
        assert_eq!(res.details.summary.view_count, Some(12_450));
        assert_eq!(
            res.details.summary.thumbnail_url.as_deref(),
            Some("https://peertube.example/static/previews/preview.jpg")
        );
        assert_eq!(
            res.details.channel_avatar_url.as_deref(),
            Some("https://peertube.example/lazy-static/avatars/ch.png")
        );
        assert_eq!(res.manifest.video_streams.len(), 2);
        assert_eq!(res.manifest.video_streams[0].height, 1080);
        assert_eq!(res.manifest.video_streams[0].fps, 60);
        assert_eq!(res.manifest.video_streams[1].height, 720);
        assert_eq!(
            res.manifest.hls_manifest_url.as_deref(),
            Some("https://peertube.example/static/streaming-playlists/hls/master.m3u8")
        );
        assert_eq!(res.manifest.captions.len(), 1);
        assert_eq!(
            res.manifest.captions[0].url,
            "https://peertube.example/lazy-static/video-captions/en.vtt"
        );
    }

    #[test]
    fn parses_internet_archive_metadata_with_video_audio_and_subtitles() {
        let json = r#"{
            "metadata": {
                "identifier": "classic_lecture_1998",
                "title": "Foundations of Graphics",
                "description": "<p>Archival lecture on rasterization &amp; shaders.</p>",
                "creator": ["Dr. Ada", "Open University"],
                "publicdate": "2024-06-15 08:30:00"
            },
            "files": [
                {
                    "name": "Lecture Part 1.mp4",
                    "format": "h.264",
                    "size": "48000000",
                    "length": "320.0",
                    "height": "720"
                },
                {
                    "name": "Lecture Part 1.flac",
                    "format": "Flac",
                    "size": "24000000",
                    "length": "320.0"
                },
                {
                    "name": "Lecture Part 1.vtt",
                    "format": "Web Video Text Tracks"
                },
                {
                    "name": "__ia_thumb.jpg",
                    "format": "Item Tile"
                }
            ]
        }"#;

        let res = parse_internet_archive_metadata_json("classic_lecture_1998", json)
            .expect("parse internet archive json");
        assert_eq!(res.platform, MediaPlatformKind::InternetArchive);
        assert_eq!(res.details.summary.title, "Foundations of Graphics");
        assert_eq!(res.details.summary.channel_name, "Dr. Ada");
        assert_eq!(
            res.details.description,
            "Archival lecture on rasterization & shaders."
        );
        assert_eq!(res.details.summary.duration_secs, Some(320));
        assert_eq!(res.manifest.video_streams.len(), 1);
        assert_eq!(
            res.manifest.video_streams[0].url,
            "https://archive.org/download/classic_lecture_1998/Lecture%20Part%201.mp4"
        );
        assert_eq!(res.manifest.video_streams[0].height, 720);
        assert_eq!(res.manifest.audio_streams.len(), 1);
        assert_eq!(res.manifest.audio_streams[0].mime_type, "audio/flac");
        assert_eq!(res.manifest.captions.len(), 1);
        assert_eq!(
            res.details.summary.thumbnail_url.as_deref(),
            Some("https://archive.org/download/classic_lecture_1998/__ia_thumb.jpg")
        );
    }

    #[test]
    fn parses_podcast_rss_xml_into_latest_episode_and_full_catalog() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
            <channel>
                <title>Systems &amp; Craft Podcast</title>
                <itunes:author>Host Collective</itunes:author>
                <itunes:image href="https://pod.example/cover.jpg"/>
                <description>Weekly engineering conversations.</description>
                <item>
                    <title>Episode 2: Zero-Copy Pipelines</title>
                    <guid>ep-002</guid>
                    <pubDate>Mon, 21 Dec 2026 14:30:00 GMT</pubDate>
                    <itunes:duration>01:05:10</itunes:duration>
                    <itunes:image href="https://pod.example/ep2.jpg"/>
                    <description><![CDATA[<p>Exploring DirectComposition &amp; libmpv.</p>]]></description>
                    <enclosure url="https://cdn.pod.example/ep2.mp3" length="51200000" type="audio/mpeg"/>
                </item>
                <item>
                    <title>Episode 1: Foundations</title>
                    <guid>ep-001</guid>
                    <pubDate>Mon, 14 Dec 2026 14:30:00 GMT</pubDate>
                    <itunes:duration>2400</itunes:duration>
                    <description>First episode overview.</description>
                    <enclosure url="https://cdn.pod.example/ep1.mp3" length="24000000" type="audio/mpeg"/>
                </item>
            </channel>
        </rss>"#;

        let res =
            parse_podcast_feed_xml("https://pod.example/feed.rss", xml).expect("parse podcast rss");
        assert_eq!(res.platform, MediaPlatformKind::PodcastRss);
        assert_eq!(res.details.summary.title, "Episode 2: Zero-Copy Pipelines");
        assert_eq!(res.details.summary.channel_name, "Systems & Craft Podcast");
        assert_eq!(res.details.summary.duration_secs, Some(3910));
        assert_eq!(
            res.details.summary.thumbnail_url.as_deref(),
            Some("https://pod.example/ep2.jpg")
        );
        assert_eq!(
            res.details.description,
            "Exploring DirectComposition & libmpv."
        );
        assert_eq!(res.manifest.audio_streams.len(), 1);
        assert_eq!(
            res.manifest.audio_streams[0].url,
            "https://cdn.pod.example/ep2.mp3"
        );
        assert_eq!(res.episodes.len(), 2);
        assert_eq!(res.episodes[0].title, "Episode 2: Zero-Copy Pipelines");
        assert_eq!(res.episodes[1].title, "Episode 1: Foundations");
        assert_eq!(res.episodes[1].duration_secs, Some(2400));
        assert_eq!(
            res.episodes[1].thumbnail_url.as_deref(),
            Some("https://pod.example/cover.jpg")
        );
    }

    #[test]
    fn builds_direct_m3u8_and_flac_results_without_network_io() {
        let agent = ureq::Agent::new_with_defaults();

        let hls = extract_universal_media(
            &agent,
            "https://stream.example.org/live/conference_day1.m3u8?token=abc",
            None,
        )
        .expect("direct hls");
        assert_eq!(hls.platform, MediaPlatformKind::DirectStream);
        assert_eq!(hls.details.summary.title, "conference day1");
        assert_eq!(
            hls.manifest.hls_manifest_url.as_deref(),
            Some("https://stream.example.org/live/conference_day1.m3u8?token=abc")
        );

        let flac = extract_universal_media(
            &agent,
            "https://audio.example.org/tracks/01_Symphony%20No%209.flac",
            None,
        )
        .expect("direct flac");
        assert_eq!(flac.platform, MediaPlatformKind::DirectStream);
        assert_eq!(flac.details.summary.title, "01 Symphony No 9");
        assert_eq!(flac.manifest.audio_streams.len(), 1);
        assert_eq!(flac.manifest.audio_streams[0].mime_type, "audio/flac");
        assert!(flac.manifest.video_streams.is_empty());
    }

    #[test]
    fn routes_twitch_and_rumble_to_actionable_sidecar_guidance_when_ytdlp_absent() {
        let agent = ureq::Agent::new_with_defaults();
        let twitch_err = extract_universal_media(&agent, "https://www.twitch.tv/rustlang", None)
            .expect_err("twitch without sidecar");
        assert!(twitch_err.to_string().contains("yt-dlp"));

        let rumble_err =
            extract_universal_media(&agent, "https://rumble.com/v123abc-demo.html", None)
                .expect_err("rumble without sidecar");
        assert!(rumble_err.to_string().contains("yt-dlp"));
    }

    #[test]
    fn parses_vimeo_dailymotion_and_odysee_payloads() {
        let vimeo_cfg = r#"{
            "video": {
                "title": "Mountain Cinematography",
                "duration": 185,
                "owner": { "name": "Alpine Studio" },
                "thumbs": { "1280": "https://i.vimeocdn.com/video/thumb_1280.jpg" }
            },
            "request": {
                "files": {
                    "progressive": [
                        { "url": "https://cdn.vimeo.example/1080.mp4", "mime": "video/mp4", "height": 1080, "fps": 24 }
                    ],
                    "hls": {
                        "default_cdn": "fastly",
                        "cdns": { "fastly": { "url": "https://cdn.vimeo.example/master.m3u8" } }
                    }
                }
            }
        }"#;
        let vimeo = parse_vimeo_config_json("123456789", vimeo_cfg, None).expect("vimeo");
        assert_eq!(vimeo.platform, MediaPlatformKind::Vimeo);
        assert_eq!(vimeo.details.summary.title, "Mountain Cinematography");
        assert_eq!(vimeo.manifest.video_streams[0].height, 1080);
        assert!(vimeo.manifest.hls_manifest_url.is_some());

        let dm_json = r#"{
            "id": "x8abcde",
            "title": "News Documentary",
            "duration": 420,
            "mode": "vod",
            "owner": { "screenname": "World Desk" },
            "posters": { "720": "https://dm.example/p720.jpg", "1080": "https://dm.example/p1080.jpg" },
            "qualities": {
                "auto": [{ "type": "application/x-mpegURL", "url": "https://dm.example/master.m3u8" }]
            }
        }"#;
        let dm = parse_dailymotion_metadata_json("x8abcde", dm_json).expect("dailymotion");
        assert_eq!(dm.platform, MediaPlatformKind::Dailymotion);
        assert_eq!(dm.details.summary.channel_name, "World Desk");
        assert_eq!(
            dm.details.summary.thumbnail_url.as_deref(),
            Some("https://dm.example/p1080.jpg")
        );
        assert_eq!(
            dm.manifest.hls_manifest_url.as_deref(),
            Some("https://dm.example/master.m3u8")
        );

        let odysee_html = r#"<html><head>
            <script type="application/ld+json">{
                "@type": "VideoObject",
                "name": "Decentralized Media Talk",
                "description": "Open protocol overview",
                "duration": "PT12M30S",
                "thumbnailUrl": "https://thumbs.odycdn.com/talk.jpg",
                "contentUrl": "https://player.odycdn.com/api/v4/streams/talk.mp4",
                "author": { "name": "OpenTech" }
            }</script>
        </head><body></body></html>"#;
        let odysee = parse_odysee_page("https://odysee.com/@OpenTech/talk", odysee_html, None)
            .expect("odysee");
        assert_eq!(odysee.platform, MediaPlatformKind::Odysee);
        assert_eq!(odysee.details.summary.title, "Decentralized Media Talk");
        assert_eq!(odysee.details.summary.duration_secs, Some(750));
        assert_eq!(
            odysee.manifest.video_streams[0].url,
            "https://player.odycdn.com/api/v4/streams/talk.mp4"
        );
    }

    #[test]
    fn platform_kind_detection_covers_all_supported_platforms() {
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://peertube.example/w/abc123"),
            Some(MediaPlatformKind::PeerTube)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://archive.org/details/sample_item"),
            Some(MediaPlatformKind::InternetArchive)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://vimeo.com/123456789"),
            Some(MediaPlatformKind::Vimeo)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://www.dailymotion.com/video/x8abcde"),
            Some(MediaPlatformKind::Dailymotion)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://odysee.com/@channel/video"),
            Some(MediaPlatformKind::Odysee)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://feeds.example.org/show.rss"),
            Some(MediaPlatformKind::PodcastRss)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://cdn.example.org/live.m3u8"),
            Some(MediaPlatformKind::DirectStream)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://cdn.example.org/song.flac"),
            Some(MediaPlatformKind::DirectStream)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://www.twitch.tv/livechannel"),
            Some(MediaPlatformKind::Twitch)
        );
        assert_eq!(
            MediaPlatformKind::detect_from_input("https://rumble.com/v99999-test.html"),
            Some(MediaPlatformKind::Rumble)
        );
    }
}
