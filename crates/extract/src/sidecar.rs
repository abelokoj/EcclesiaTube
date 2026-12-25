//! Managed sidecar extraction fallback (`yt-dlp` + optional `bgutil-pot` PO-token provider +
//! `ejs` JS helper) for Day-0 SABR resilience without shell interpolation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelId, Chapter, FeedKind, MediaError, PlaylistEntry, PlaylistId,
    PlaylistSummary, StoryboardSpec, StreamManifest, VideoDetails, VideoId, VideoPlayability,
    VideoStream, VideoSummary,
};
use ecclesia_tube_packs::{BinarySearchPolicy, RuntimeBinary, discover_binary};
use serde::Deserialize;

/// Discovered sidecar extraction toolchain (`yt-dlp` and optional `bgutil-pot`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SidecarToolchain {
    /// Path to `yt-dlp` executable, if installed or on `PATH`.
    pub yt_dlp_path: Option<PathBuf>,
    /// Optional path to `bgutil-pot` PO-token provider executable.
    pub bgutil_pot_path: Option<PathBuf>,
    /// Optional JS runtime identifier passed to `yt-dlp --js-runtimes` (for `ejs` challenge solving).
    pub js_runtime: Option<String>,
}

impl SidecarToolchain {
    /// Auto-detects `yt-dlp` and optional `bgutil-pot` from managed runtime packs or system `PATH`.
    #[must_use]
    pub fn discover(
        explicit_yt_dlp: Option<&Path>,
        packs_root: &Path,
        policy: BinarySearchPolicy,
    ) -> Self {
        let yt_dlp_path = explicit_yt_dlp
            .filter(|p| p.is_file())
            .map(Path::to_path_buf)
            .or_else(|| discover_binary(packs_root, RuntimeBinary::YtDlp, policy).map(|b| b.path));
        let bgutil_pot_path =
            discover_binary(packs_root, RuntimeBinary::BgutilPot, policy).map(|b| b.path);

        Self {
            yt_dlp_path,
            bgutil_pot_path,
            js_runtime: None,
        }
    }
}

/// Safe `yt-dlp` sidecar fallback extractor executing `--dump-single-json --no-warnings
/// --no-playlist` with zero shell interpolation.
#[derive(Debug, Clone)]
pub struct SidecarExtractor {
    toolchain: SidecarToolchain,
    proxy_url: Option<String>,
}

impl SidecarExtractor {
    /// Creates a sidecar extractor bound to `toolchain` and optional outbound `proxy_url`.
    #[must_use]
    pub fn new(toolchain: SidecarToolchain, proxy_url: Option<String>) -> Self {
        Self {
            toolchain,
            proxy_url,
        }
    }

    /// Returns `true` when a usable `yt-dlp` executable has been located.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.toolchain.yt_dlp_path.is_some()
    }

    /// Returns the discovered [`SidecarToolchain`].
    #[must_use]
    pub fn toolchain(&self) -> &SidecarToolchain {
        &self.toolchain
    }

    /// Builds the exact argument vector passed to `yt-dlp` for extracting single-video JSON.
    ///
    /// Uses `--` before the target URL and passes every option as a distinct `OsStr` argument so
    /// untrusted IDs or URLs can never trigger shell injection or flag smuggling.
    #[must_use]
    pub fn build_video_json_args(&self, video_id: &VideoId) -> Vec<String> {
        let mut args = vec![
            "--dump-single-json".to_owned(),
            "--no-warnings".to_owned(),
            "--no-playlist".to_owned(),
            "--skip-download".to_owned(),
        ];

        if let Some(ref proxy) = self.proxy_url
            && !proxy.trim().is_empty()
        {
            args.push("--proxy".to_owned());
            args.push(proxy.trim().to_owned());
        }

        if self.toolchain.bgutil_pot_path.is_some() {
            args.push("--extractor-args".to_owned());
            args.push("youtubepot-bgutilscript:enabled=true".to_owned());
        }

        if let Some(ref js_rt) = self.toolchain.js_runtime
            && !js_rt.trim().is_empty()
        {
            args.push("--js-runtimes".to_owned());
            args.push(js_rt.trim().to_owned());
        }

        args.push("--".to_owned());
        args.push(format!(
            "https://www.youtube.com/watch?v={}",
            video_id.as_str()
        ));
        args
    }

    /// Builds the exact argument vector passed to `yt-dlp` for extracting single-item JSON from an
    /// arbitrary media URL (such as Twitch, Rumble, or restricted embeds).
    ///
    /// Uses `--` before `raw_url` and passes every option as a distinct argument so untrusted URLs
    /// can never trigger shell injection or flag smuggling.
    #[must_use]
    pub fn build_url_json_args(&self, raw_url: &str) -> Vec<String> {
        let mut args = vec![
            "--dump-single-json".to_owned(),
            "--no-warnings".to_owned(),
            "--no-playlist".to_owned(),
            "--skip-download".to_owned(),
        ];

        if let Some(ref proxy) = self.proxy_url
            && !proxy.trim().is_empty()
        {
            args.push("--proxy".to_owned());
            args.push(proxy.trim().to_owned());
        }

        if let Some(ref js_rt) = self.toolchain.js_runtime
            && !js_rt.trim().is_empty()
        {
            args.push("--js-runtimes".to_owned());
            args.push(js_rt.trim().to_owned());
        }

        args.push("--".to_owned());
        args.push(raw_url.trim().to_owned());
        args
    }

    /// Extracts [`VideoDetails`] and [`StreamManifest`] for an arbitrary URL via `yt-dlp`.
    ///
    /// # Errors
    /// Returns [`MediaError::BackendUnavailable`] if `yt-dlp` is not installed, or
    /// [`MediaError::Network`] / [`MediaError::Parse`] if extraction fails.
    pub fn extract_url(
        &self,
        raw_url: &str,
        fallback_id: &VideoId,
    ) -> Result<(VideoDetails, StreamManifest), MediaError> {
        let Some(ref binary) = self.toolchain.yt_dlp_path else {
            return Err(MediaError::BackendUnavailable(
                "yt-dlp sidecar executable is not installed".to_owned(),
            ));
        };

        let args = self.build_url_json_args(raw_url);
        let output = Command::new(binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|err| MediaError::Network(format!("failed to invoke yt-dlp: {err}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(classify_ytdlp_stderr(&stderr, fallback_id));
        }

        let json_str = std::str::from_utf8(&output.stdout).map_err(|err| {
            MediaError::Parse(format!("yt-dlp output was not valid UTF-8: {err}"))
        })?;
        parse_ytdlp_video_json(json_str, fallback_id)
    }

    /// Extracts both [`VideoDetails`] and [`StreamManifest`] for `video_id` by running `yt-dlp`.
    ///
    /// # Errors
    /// Returns [`MediaError::BackendUnavailable`] if `yt-dlp` is not installed, or
    /// [`MediaError::Network`] / [`MediaError::Parse`] if extraction fails.
    pub fn extract_video(
        &self,
        video_id: &VideoId,
    ) -> Result<(VideoDetails, StreamManifest), MediaError> {
        let Some(ref binary) = self.toolchain.yt_dlp_path else {
            return Err(MediaError::BackendUnavailable(
                "yt-dlp sidecar executable is not installed".to_owned(),
            ));
        };

        let args = self.build_video_json_args(video_id);
        let output = Command::new(binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|err| MediaError::Network(format!("failed to invoke yt-dlp: {err}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(classify_ytdlp_stderr(&stderr, video_id));
        }

        let json_str = std::str::from_utf8(&output.stdout).map_err(|err| {
            MediaError::Parse(format!("yt-dlp output was not valid UTF-8: {err}"))
        })?;
        parse_ytdlp_video_json(json_str, video_id)
    }

    /// Extracts a remote playlist summary and flat entries using `yt-dlp --flat-playlist`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if `yt-dlp` is missing or playlist extraction fails.
    pub fn extract_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        let Some(ref binary) = self.toolchain.yt_dlp_path else {
            return Err(MediaError::BackendUnavailable(
                "yt-dlp sidecar executable is not installed".to_owned(),
            ));
        };

        let mut args = vec![
            "--dump-single-json".to_owned(),
            "--no-warnings".to_owned(),
            "--flat-playlist".to_owned(),
        ];
        if let Some(ref proxy) = self.proxy_url
            && !proxy.trim().is_empty()
        {
            args.push("--proxy".to_owned());
            args.push(proxy.trim().to_owned());
        }
        args.push("--".to_owned());
        args.push(format!(
            "https://www.youtube.com/playlist?list={}",
            playlist_id.as_str()
        ));

        let output = Command::new(binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|err| MediaError::Network(format!("failed to invoke yt-dlp: {err}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(MediaError::Network(format!(
                "yt-dlp playlist failed: {}",
                stderr.trim()
            )));
        }

        let json_str = std::str::from_utf8(&output.stdout)
            .map_err(|err| MediaError::Parse(format!("yt-dlp output not UTF-8: {err}")))?;
        parse_ytdlp_playlist_json(json_str, playlist_id)
    }
}

#[derive(Debug, Deserialize)]
struct YtDlpVideoJson {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    uploader_id: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    channel_is_verified: Option<bool>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    view_count: Option<u64>,
    #[serde(default)]
    like_count: Option<u64>,
    #[serde(default)]
    timestamp: Option<i64>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    is_live: Option<bool>,
    #[serde(default)]
    live_status: Option<String>,
    #[serde(default)]
    manifest_url: Option<String>,
    #[serde(default)]
    formats: Vec<YtDlpFormat>,
    #[serde(default)]
    chapters: Vec<YtDlpChapter>,
    #[serde(default)]
    subtitles: HashMap<String, Vec<YtDlpSubtitle>>,
    #[serde(default)]
    automatic_captions: HashMap<String, Vec<YtDlpSubtitle>>,
}

#[derive(Debug, Deserialize)]
struct YtDlpFormat {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    vcodec: Option<String>,
    #[serde(default)]
    acodec: Option<String>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    fps: Option<f64>,
    #[serde(default)]
    tbr: Option<f64>,
    #[serde(default)]
    vbr: Option<f64>,
    #[serde(default)]
    abr: Option<f64>,
    #[serde(default)]
    dynamic_range: Option<String>,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    language_preference: Option<i32>,
    #[serde(default)]
    format_note: Option<String>,
    #[serde(default)]
    rows: Option<u32>,
    #[serde(default)]
    columns: Option<u32>,
    #[serde(default)]
    fragments: Vec<YtDlpFragment>,
    #[serde(default)]
    http_headers: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct YtDlpFragment {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct YtDlpChapter {
    #[serde(default)]
    title: String,
    #[serde(default)]
    start_time: f64,
}

#[derive(Debug, Deserialize)]
struct YtDlpSubtitle {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// Parses a `yt-dlp --dump-single-json` video document into canonical [`VideoDetails`] and
/// [`StreamManifest`].
///
/// # Errors
/// Returns [`MediaError::Parse`] on invalid JSON or missing required identifiers.
pub fn parse_ytdlp_video_json(
    json: &str,
    fallback_id: &VideoId,
) -> Result<(VideoDetails, StreamManifest), MediaError> {
    let doc: YtDlpVideoJson = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("yt-dlp json parse error: {err}")))?;

    let video_id = VideoId::try_new(&doc.id).unwrap_or_else(|_| fallback_id.clone());
    let channel_raw = doc
        .channel_id
        .or(doc.uploader_id)
        .unwrap_or_else(|| "UCunknown".to_owned());
    let channel_id = ChannelId::try_new(&channel_raw)
        .or_else(|_| ChannelId::try_new("UCunknown"))
        .map_err(|err| MediaError::Parse(format!("invalid channel id: {err}")))?;
    let channel_name = doc
        .channel
        .or(doc.uploader)
        .unwrap_or_else(|| "Unknown Channel".to_owned());

    let is_live = doc.is_live.unwrap_or(false) || doc.live_status.as_deref() == Some("is_live");
    let is_upcoming = doc.live_status.as_deref() == Some("is_upcoming");
    let playability = if is_upcoming {
        VideoPlayability::UpcomingPremiere {
            scheduled_unix: doc.timestamp,
        }
    } else {
        VideoPlayability::Playable
    };

    let mut video_streams = Vec::new();
    let mut prioritized_audio: Vec<(u8, i32, AudioStream)> = Vec::new();
    let mut hls_manifest_url = doc.manifest_url.clone();
    let mut storyboard: Option<StoryboardSpec> = None;
    let mut stream_user_agent: Option<String> = None;

    for fmt in doc.formats {
        let ext = fmt.ext.as_deref().unwrap_or("");
        let vcodec = fmt.vcodec.as_deref().unwrap_or("none");
        let acodec = fmt.acodec.as_deref().unwrap_or("none");
        let protocol = fmt.protocol.as_deref().unwrap_or("");

        // Detect storyboard sprite-sheet formats (`mhtml` / `sb*` with rows & columns).
        if ext == "mhtml" || (fmt.rows.is_some() && fmt.columns.is_some()) {
            if let (Some(w), Some(h), Some(rows), Some(cols)) =
                (fmt.width, fmt.height, fmt.rows, fmt.columns)
                && let Some(first) = fmt.fragments.first()
                && let Some(ref frag_url) = first.url
            {
                let per_sheet = rows.saturating_mul(cols).max(1);
                let sheet_dur_ms = first
                    .duration
                    .map(|d| (d * 1000.0) as u32)
                    .unwrap_or(per_sheet * 2000);
                let interval_ms = (sheet_dur_ms / per_sheet).max(1);
                let candidate = StoryboardSpec {
                    template_url: frag_url.clone(),
                    frame_width: w,
                    frame_height: h,
                    cols,
                    rows,
                    interval_ms,
                };
                if storyboard.as_ref().is_none_or(|cur| {
                    w.saturating_mul(h) >= cur.frame_width.saturating_mul(cur.frame_height)
                }) {
                    storyboard = Some(candidate);
                }
            }
            continue;
        }

        let Some(url) = fmt.url.filter(|u| !u.trim().is_empty()) else {
            continue;
        };

        if stream_user_agent.is_none() {
            stream_user_agent = fmt
                .http_headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| v.trim().to_owned())
                .filter(|v| !v.is_empty());
        }

        if (protocol.contains("m3u8") || ext == "m3u8") && hls_manifest_url.is_none() {
            hls_manifest_url = Some(url.clone());
        }

        let has_video = vcodec != "none" && !vcodec.is_empty();
        let has_audio = acodec != "none" && !acodec.is_empty();

        if has_video {
            let kbps = fmt.vbr.or(fmt.tbr).unwrap_or(0.0);
            let is_hdr = fmt
                .dynamic_range
                .as_deref()
                .is_some_and(|dr| dr.to_ascii_uppercase().contains("HDR"));
            let explicit_fps = fmt
                .fps
                .filter(|f| f.is_finite() && *f > 0.0)
                .map_or(0, |f| f.round() as u32);
            let fps = crate::rustypipe_client::infer_fps_from_label(
                explicit_fps,
                fmt.format_note.as_deref().unwrap_or(""),
            );
            video_streams.push(VideoStream {
                url,
                mime_type: build_video_mime(ext, vcodec, has_audio.then_some(acodec)),
                height: fmt.height.unwrap_or(0),
                fps,
                bitrate_bps: (kbps.max(0.0) * 1000.0) as u64,
                is_hdr,
                has_audio,
            });
        } else if has_audio {
            let kbps = fmt.abr.or(fmt.tbr).unwrap_or(0.0);
            let priority =
                sidecar_audio_priority(fmt.format_note.as_deref(), fmt.language_preference);
            let lang_pref = fmt.language_preference.unwrap_or(0);
            prioritized_audio.push((
                priority,
                lang_pref,
                AudioStream {
                    url,
                    mime_type: build_mime("audio", ext, acodec),
                    bitrate_bps: (kbps.max(0.0) * 1000.0) as u64,
                    language: fmt.language,
                    track_name: fmt.format_note,
                },
            ));
        }
    }

    video_streams.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
    });
    prioritized_audio.sort_by_key(|(priority, lang_pref, stream)| {
        (
            *priority,
            std::cmp::Reverse(*lang_pref),
            std::cmp::Reverse(stream.bitrate_bps),
        )
    });
    let audio_streams: Vec<AudioStream> =
        prioritized_audio.into_iter().map(|(_, _, s)| s).collect();

    let mut captions = Vec::new();
    collect_subtitles(&doc.subtitles, false, &mut captions);
    collect_subtitles(&doc.automatic_captions, true, &mut captions);

    let chapters = doc
        .chapters
        .into_iter()
        .filter(|ch| !ch.title.trim().is_empty() && ch.start_time >= 0.0)
        .map(|ch| Chapter {
            title: ch.title.trim().to_owned(),
            start_secs: ch.start_time.floor() as u64,
            thumbnail_url: None,
        })
        .collect();

    let summary = VideoSummary {
        id: video_id.clone(),
        title: doc.title,
        channel_id,
        channel_name,
        duration_secs: doc
            .duration
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as u64),
        view_count: doc.view_count,
        published_unix: doc.timestamp,
        thumbnail_url: doc
            .thumbnail
            .filter(|t| !t.trim().is_empty())
            .map(|t| crate::rustypipe_client::normalize_thumbnail_url(&t))
            .or_else(|| {
                Some(format!(
                    "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                    video_id.as_str()
                ))
            }),
        kind: if is_live {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live,
        is_upcoming,
    };

    let details = VideoDetails {
        summary,
        description: doc.description.unwrap_or_default(),
        like_count: doc.like_count,
        channel_verified: doc.channel_is_verified.unwrap_or(false),
        channel_avatar_url: None,
        chapters,
        playability,
        related: Vec::new(),
    };

    let manifest = StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url,
        captions,
        storyboard,
        expires_at_unix: None,
        stream_user_agent,
    };

    Ok((details, manifest))
}

#[derive(Debug, Deserialize)]
struct YtDlpPlaylistJson {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    entries: Vec<YtDlpPlaylistEntry>,
}

#[derive(Debug, Deserialize)]
struct YtDlpPlaylistEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    view_count: Option<u64>,
}

/// Parses `yt-dlp --dump-single-json --flat-playlist` output into canonical playlist models.
///
/// # Errors
/// Returns [`MediaError::Parse`] on malformed JSON.
pub fn parse_ytdlp_playlist_json(
    json: &str,
    fallback_id: &PlaylistId,
) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
    let doc: YtDlpPlaylistJson = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("yt-dlp playlist json parse error: {err}")))?;

    let mut entries = Vec::with_capacity(doc.entries.len());
    for (idx, item) in doc.entries.into_iter().enumerate() {
        let Ok(vid) = VideoId::try_new(&item.id) else {
            continue;
        };
        let cid = item
            .channel_id
            .as_deref()
            .and_then(|raw| ChannelId::try_new(raw).ok())
            .or_else(|| ChannelId::try_new("UCunknown").ok());
        let Some(channel_id) = cid else {
            continue;
        };
        entries.push(PlaylistEntry {
            entry_id: format!("{}:{idx}", vid.as_str()),
            video: VideoSummary {
                id: vid.clone(),
                title: item.title.unwrap_or_else(|| vid.as_str().to_owned()),
                channel_id,
                channel_name: item
                    .channel
                    .or(item.uploader)
                    .unwrap_or_else(|| "Unknown Channel".to_owned()),
                duration_secs: item
                    .duration
                    .filter(|d| d.is_finite() && *d >= 0.0)
                    .map(|d| d.round() as u64),
                view_count: item.view_count,
                published_unix: None,
                thumbnail_url: Some(format!(
                    "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                    vid.as_str()
                )),
                kind: FeedKind::Videos,
                is_live: false,
                is_upcoming: false,
            },
            position: idx,
            added_at_unix: 0,
        });
    }

    let thumbnail_url = entries.first().and_then(|e| e.video.thumbnail_url.clone());
    let summary = PlaylistSummary {
        id: PlaylistId::try_new(&doc.id).unwrap_or_else(|_| fallback_id.clone()),
        title: doc.title,
        description: doc.description.unwrap_or_default(),
        item_count: entries.len(),
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    };
    Ok((summary, entries))
}

fn collect_subtitles(
    map: &HashMap<String, Vec<YtDlpSubtitle>>,
    is_auto_generated: bool,
    out: &mut Vec<CaptionTrack>,
) {
    let mut langs: Vec<&String> = map.keys().collect();
    langs.sort();
    for lang in langs {
        let Some(variants) = map.get(lang) else {
            continue;
        };
        let preferred = variants
            .iter()
            .find(|v| v.ext.as_deref() == Some("vtt") && v.url.is_some())
            .or_else(|| {
                variants
                    .iter()
                    .find(|v| v.ext.as_deref() == Some("json3") && v.url.is_some())
            })
            .or_else(|| variants.iter().find(|v| v.url.is_some()));

        if let Some(sub) = preferred
            && let Some(ref url) = sub.url
        {
            out.push(CaptionTrack {
                language_code: lang.clone(),
                label: sub.name.clone().unwrap_or_else(|| lang.clone()),
                url: url.clone(),
                is_auto_generated,
            });
        }
    }
}

fn sidecar_audio_priority(format_note: Option<&str>, lang_pref: Option<i32>) -> u8 {
    let lower = format_note.unwrap_or("").to_ascii_lowercase();
    if lower.contains("original") || lang_pref.is_some_and(|p| p > 0) {
        0
    } else if lower.contains("descriptive") {
        5
    } else if lower.contains("auto-dub") || lower.contains("auto dub") {
        4
    } else if lower.contains("dubbed") || lang_pref.is_some_and(|p| p < 0) {
        3
    } else {
        1
    }
}

fn build_video_mime(ext: &str, vcodec: &str, acodec: Option<&str>) -> String {
    let container = container_for_ext(ext);
    let norm_v = normalize_codec_token(vcodec);
    let norm_a = acodec
        .map(normalize_codec_token)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("none"));
    if norm_v.is_empty() || norm_v.eq_ignore_ascii_case("none") {
        format!("video/{container}")
    } else if let Some(audio) = norm_a {
        format!("video/{container}; codecs=\"{norm_v}, {audio}\"")
    } else {
        format!("video/{container}; codecs=\"{norm_v}\"")
    }
}

fn build_mime(media_kind: &str, ext: &str, codec: &str) -> String {
    let container = container_for_ext(ext);
    let norm = normalize_codec_token(codec);
    if norm.is_empty() || norm.eq_ignore_ascii_case("none") {
        format!("{media_kind}/{container}")
    } else {
        format!("{media_kind}/{container}; codecs=\"{norm}\"")
    }
}

fn container_for_ext(ext: &str) -> &str {
    match ext {
        "mp4" | "m4a" => "mp4",
        "webm" => "webm",
        "m3u8" => "x-mpegURL",
        other if !other.is_empty() => other,
        _ => "mp4",
    }
}

fn normalize_codec_token(codec: &str) -> &str {
    let trimmed = codec.trim();
    if trimmed.eq_ignore_ascii_case("av1") {
        "av01"
    } else if trimmed.eq_ignore_ascii_case("h264")
        || trimmed.eq_ignore_ascii_case("h.264")
        || trimmed.eq_ignore_ascii_case("avc")
    {
        "avc1"
    } else if trimmed.eq_ignore_ascii_case("vp9") {
        "vp9"
    } else {
        trimmed
    }
}

fn classify_ytdlp_stderr(stderr: &str, video_id: &VideoId) -> MediaError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("private video")
        || lower.contains("members-only")
        || lower.contains("sign in")
    {
        return MediaError::Unavailable(format!("{}: {}", video_id.as_str(), stderr.trim()));
    }
    if lower.contains("video unavailable") || lower.contains("not exist") {
        return MediaError::NotFound(format!("{}: {}", video_id.as_str(), stderr.trim()));
    }
    if lower.contains("http error 429")
        || lower.contains("too many requests")
        || lower.contains("confirm you're not a bot")
    {
        return MediaError::RateLimited(stderr.trim().to_owned());
    }
    MediaError::Network(format!("yt-dlp extraction failed: {}", stderr.trim()))
}
