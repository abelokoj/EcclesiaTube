//! Local library, profile, folder, history, search, download, pack, and sync models.

use serde::{Deserialize, Serialize};

use crate::id::{ChannelId, DownloadId, FolderId, PlaylistId, ProfileId, VideoId};
use crate::media::{MediaQuality, VideoSummary};

/// Workspace mode separating online channel streaming from dedicated local media playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceKind {
    /// Online streaming workspace (subscriptions, channels, multi-platform feeds).
    #[default]
    Online,
    /// Dedicated local media workspace for videos, music, and audio files on disk.
    LocalMedia,
}

impl WorkspaceKind {
    /// Human-readable workspace badge label.
    #[must_use]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::LocalMedia => "Local Media",
        }
    }

    /// Stable SQLite storage slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::LocalMedia => "local-media",
        }
    }

    /// Parses a stored workspace kind slug, defaulting unknown values to [`Self::Online`].
    #[must_use]
    pub fn from_db_str(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("local-media") || raw.eq_ignore_ascii_case("local") {
            Self::LocalMedia
        } else {
            Self::Online
        }
    }
}

/// Workspace profile scoping subscriptions, folders, and local or online media views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable profile identifier.
    pub id: ProfileId,
    /// Display name.
    pub name: String,
    /// Accent badge hex color (`#RRGGBB`).
    pub badge_color_hex: String,
    /// Whether this is the built-in superset profile (`All Channels`).
    pub is_all_channels: bool,
    /// Whether this workspace is dedicated to local media files or online streaming.
    #[serde(default)]
    pub kind: WorkspaceKind,
    /// Creation timestamp in Unix epoch seconds.
    pub created_at_unix: i64,
}

impl Profile {
    /// Returns `true` when this workspace is dedicated to local video, music, and audio playback.
    #[must_use]
    pub const fn is_local_media(&self) -> bool {
        matches!(self.kind, WorkspaceKind::LocalMedia)
    }
}

/// Nested subscription folder belonging to a workspace profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionFolder {
    /// Stable folder identifier.
    pub id: FolderId,
    /// Owning profile identifier.
    pub profile_id: ProfileId,
    /// Optional parent folder for nesting.
    pub parent_id: Option<FolderId>,
    /// Display name.
    pub name: String,
    /// Sort position among siblings.
    pub sort_order: i32,
}

/// Local subscription record for a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    /// Subscribed channel identifier.
    pub channel_id: ChannelId,
    /// Cached channel display name.
    pub channel_name: String,
    /// Cached channel avatar URL.
    pub avatar_url: Option<String>,
    /// Cached channel subscriber count when publicly disclosed.
    #[serde(default)]
    pub subscriber_count: Option<u64>,
    /// Optional folder assignment within the active profile.
    pub folder_id: Option<FolderId>,
    /// Conditional HTTP ETag for RSS polling.
    pub rss_etag: Option<String>,
    /// Subscription creation timestamp in Unix epoch seconds.
    pub subscribed_at_unix: i64,
}

/// Mode controlling how watch progress is persisted to local history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WatchedProgressMode {
    /// Save progress automatically at intervals and on pause/exit.
    #[default]
    Automatic,
    /// Save progress only when the user explicitly clicks Save Progress.
    Manual,
    /// Never record resume timestamps.
    Never,
}

/// Local watch history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Watched video snapshot.
    pub video: VideoSummary,
    /// Saved resume timestamp in seconds.
    pub progress_secs: u64,
    /// Last watched Unix timestamp.
    pub watched_at_unix: i64,
    /// Optional last viewed playlist context.
    pub last_playlist_id: Option<PlaylistId>,
}

/// Saved local search query history item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHistoryEntry {
    /// Query string.
    pub query: String,
    /// Last executed Unix timestamp.
    pub updated_at_unix: i64,
}

/// Type filter for global search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchTypeFilter {
    /// Return videos, channels, and playlists.
    #[default]
    All,
    /// Videos only.
    Video,
    /// Shorts only.
    Shorts,
    /// Channels only.
    Channel,
    /// Playlists only.
    Playlist,
}

/// Duration filter for global search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchDurationFilter {
    /// Any duration.
    #[default]
    Any,
    /// Under 4 minutes.
    Short,
    /// 4 to 20 minutes.
    Medium,
    /// Over 20 minutes.
    Long,
}

/// Upload date filter for global search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchDateFilter {
    /// Any upload time.
    #[default]
    Any,
    /// Last hour.
    LastHour,
    /// Today.
    Today,
    /// This week.
    ThisWeek,
    /// This month.
    ThisMonth,
    /// This year.
    ThisYear,
}

/// Sort preference for global search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchSortOrder {
    /// Default relevance ranking.
    #[default]
    Relevance,
    /// Most recent uploads first.
    UploadDate,
    /// Highest view count first.
    ViewCount,
    /// Highest rating first.
    Rating,
}

/// Technical feature flags for global search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchFeatureFilter {
    /// Live broadcasts.
    Live,
    /// 4K UHD streams.
    FourK,
    /// HD streams.
    Hd,
    /// Captions/subtitles available.
    Subtitles,
    /// Creative Commons license.
    CreativeCommons,
    /// HDR video.
    Hdr,
}

/// Structured search request parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchFilters {
    /// Target entity type.
    pub kind: SearchTypeFilter,
    /// Target duration bucket.
    pub duration: SearchDurationFilter,
    /// Target upload window.
    pub date: SearchDateFilter,
    /// Result ordering.
    pub sort: SearchSortOrder,
    /// Required feature tags.
    pub features: Vec<SearchFeatureFilter>,
    /// Enforce family-safe filtering.
    pub family_safe_only: bool,
}

/// Heterogeneous search result item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SearchResultItem {
    /// Video result.
    Video(VideoSummary),
    /// Channel result.
    Channel(crate::media::ChannelSummary),
    /// Playlist result.
    Playlist(crate::media::PlaylistSummary),
}

/// Paginated search results response.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchResults {
    /// Executed query text.
    pub query: String,
    /// Returned items.
    pub items: Vec<SearchResultItem>,
    /// Opaque continuation token for loading the next page.
    pub continuation: Option<String>,
}

/// Offline download media container type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadKind {
    /// Video + audio muxed container (MP4 or MKV).
    #[default]
    VideoAndAudio,
    /// Audio-only archive (Opus/M4A).
    AudioOnly,
    /// Subtitles/captions only.
    SubtitlesOnly,
}

/// Lifecycle status of an offline download job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadStatus {
    /// Waiting in queue.
    #[default]
    Queued,
    /// Actively downloading media segments.
    Downloading,
    /// Muxing streams via `ffmpeg`.
    Muxing,
    /// Paused by user.
    Paused,
    /// Finished and available offline.
    Completed,
    /// Failed with an error message.
    Failed,
    /// Cancelled by user.
    Cancelled,
}

/// Persistent offline download job record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRecord {
    /// Unique download job identifier.
    pub id: DownloadId,
    /// Target video identifier.
    pub video_id: VideoId,
    /// Video title snapshot.
    pub title: String,
    /// Target download type.
    pub kind: DownloadKind,
    /// Requested resolution tier.
    pub quality: MediaQuality,
    /// Current job status.
    pub status: DownloadStatus,
    /// Downloaded bytes so far.
    pub bytes_downloaded: u64,
    /// Total expected bytes, if known.
    pub total_bytes: Option<u64>,
    /// Destination file path on disk once finalized.
    pub output_path: Option<String>,
    /// Failure reason when `status == DownloadStatus::Failed`.
    pub error_message: Option<String>,
}

/// Category of downloadable Ed25519-signed optional runtime pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackKind {
    /// Native `libmpv` playback shared library pack.
    LibmpvRuntime,
    /// `yt-dlp` and `ffmpeg` resilient extraction and offline downloader pack.
    ExtractorAndDownloads,
    /// Offline speech-to-text transcription pack.
    OfflineTranscription,
    /// Additional typography font pack.
    ExtraFonts,
}

/// Transport backend for optional zero-knowledge CRDT multi-device sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncTransportKind {
    /// Sync disabled (strictly local-only).
    #[default]
    Disabled,
    /// Encrypted CRDT envelopes inside a local or cloud-mounted folder.
    LocalFolder,
    /// Encrypted CRDT envelopes over WebDAV.
    WebDav,
    /// Encrypted CRDT envelopes synced over local network peers.
    LanPeer,
}

/// Timestamped study note authored locally against a video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyNoteRecord {
    /// Stable unique note identifier.
    pub id: String,
    /// Target video identifier.
    pub video_id: VideoId,
    /// Snapshot of the video title for offline search and Markdown export.
    #[serde(default)]
    pub video_title: String,
    /// Playback timestamp offset in whole seconds.
    pub timestamp_secs: u64,
    /// Plain text or Markdown study note body.
    pub body: String,
    /// Creation timestamp in Unix epoch seconds.
    pub created_at_unix: i64,
    /// Last modification timestamp in Unix epoch seconds.
    pub updated_at_unix: i64,
}

/// Saved local search query preset preserving structured filter parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    /// Stable unique saved-search identifier.
    pub id: String,
    /// Optional human-readable label (UI falls back to `query` when empty).
    #[serde(default)]
    pub label: String,
    /// Saved search query string.
    pub query: String,
    /// Structured search filters restored when executing this saved search.
    #[serde(default)]
    pub filters: SearchFilters,
    /// Creation timestamp in Unix epoch seconds.
    pub created_at_unix: i64,
}

/// Per-channel aggregated watch time and video count inside [`WatchHistoryStats`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelWatchStat {
    /// Channel identifier.
    pub channel_id: ChannelId,
    /// Channel display name.
    pub channel_name: String,
    /// Number of watched videos recorded for this channel.
    pub videos_watched: u64,
    /// Cumulative recorded watch progress in seconds for this channel.
    pub total_watch_secs: u64,
}

/// Local-only aggregated Watch History analytics computed directly from SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatchHistoryStats {
    /// Total distinct videos recorded in Watch History.
    pub total_videos: u64,
    /// Videos whose recorded progress reached at least 90% of known duration.
    pub completed_videos: u64,
    /// Cumulative recorded watch time across all history entries in seconds.
    pub total_watch_secs: u64,
    /// Total known duration across history entries with published durations in seconds.
    pub total_duration_secs: u64,
    /// Most-watched channels ordered by watch time descending (up to top 10).
    pub top_channels: Vec<ChannelWatchStat>,
}

/// Media category for files indexed in the Local Media workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalMediaKind {
    /// Local video container (`.mp4`, `.mkv`, `.webm`, `.mov`, `.avi`, etc.).
    #[default]
    Video,
    /// Local music track (`.mp3`, `.flac`, `.alac`, `.aiff`, `.ape`, `.wv`, etc.).
    Music,
    /// General spoken/lossless audio file (`.wav`, `.opus`, `.ogg`, `.m4a`, `.aac`, `.wma`).
    Audio,
    /// Local media playlist file (`.m3u`, `.m3u8`, `.pls`).
    Playlist,
}

impl LocalMediaKind {
    /// Human-readable short category label.
    #[must_use]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Music => "Music",
            Self::Audio => "Audio",
            Self::Playlist => "Playlist",
        }
    }

    /// Stable SQLite storage slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Music => "music",
            Self::Audio => "audio",
            Self::Playlist => "playlist",
        }
    }

    /// Parses a stored SQLite slug into [`LocalMediaKind`].
    #[must_use]
    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "music" => Self::Music,
            "audio" => Self::Audio,
            "playlist" => Self::Playlist,
            _ => Self::Video,
        }
    }

    /// Returns `true` for audio-only music or spoken audio files.
    #[must_use]
    pub const fn is_audio_only(self) -> bool {
        matches!(self, Self::Music | Self::Audio)
    }
}

/// Persisted local folder watched and indexed by the Local Media workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMediaFolder {
    /// Canonical filesystem path on disk.
    pub path: String,
    /// User-friendly folder display label.
    pub label: String,
    /// Optional filter category (`"all"`, `"video"`, `"music"`, `"audio"`).
    pub media_filter: String,
    /// Unix epoch seconds when added.
    pub added_at_unix: i64,
    /// Unix epoch seconds of the most recent directory scan, if completed.
    pub last_scanned_unix: Option<i64>,
}

/// Indexed local video, music, or audio file managed by the Local Media workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMediaItem {
    /// Stable deterministic item identifier derived from the canonical path.
    pub id: String,
    /// Full local filesystem path.
    pub path: String,
    /// Parsed or filename-derived display title.
    pub title: String,
    /// Optional artist or creator parsed from filename or folder hierarchy.
    pub artist: String,
    /// Optional album or parent folder name.
    pub album: String,
    /// Media category (`Video`, `Music`, `Audio`, `Playlist`).
    pub media_kind: LocalMediaKind,
    /// Lowercase file extension without leading dot (for example `"mkv"` or `"flac"`).
    pub extension: String,
    /// File size in bytes.
    pub file_size_bytes: u64,
    /// Known media duration in seconds, updated when played in `libmpv`.
    pub duration_secs: Option<u64>,
    /// File modification timestamp in Unix epoch seconds.
    pub modified_unix: i64,
    /// Last saved resume position in seconds.
    pub resume_secs: u64,
    /// Cumulative number of times played locally.
    pub play_count: u64,
    /// Last playback timestamp in Unix epoch seconds.
    pub last_played_unix: Option<i64>,
    /// Owning indexed folder path (empty for standalone opened files).
    pub folder_path: String,
    /// Whether the user starred this local media item.
    pub is_favorite: bool,
}

/// Classifies a file extension (with or without leading `.`) into [`LocalMediaKind`].
#[must_use]
pub fn classify_media_extension(ext: &str) -> Option<LocalMediaKind> {
    let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match clean.as_str() {
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv" | "flv" | "ts" | "m2ts" | "ogv"
        | "3gp" | "mpg" | "mpeg" | "vob" => Some(LocalMediaKind::Video),
        "mp3" | "flac" | "alac" | "aiff" | "aif" | "ape" | "wv" | "dsf" => {
            Some(LocalMediaKind::Music)
        }
        "wav" | "opus" | "ogg" | "oga" | "m4a" | "aac" | "wma" | "mka" | "amr" | "m4b" => {
            Some(LocalMediaKind::Audio)
        }
        "m3u" | "m3u8" | "pls" => Some(LocalMediaKind::Playlist),
        _ => None,
    }
}

/// Computes a deterministic compact identifier for a local filesystem path using FNV-1a 64-bit.
#[must_use]
pub fn local_media_id_for_path(path: &std::path::Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("local-{hash:016x}")
}

/// Extracts `(title, artist, album)` heuristics from a local media path (`Artist - Title.ext` or
/// `Folder / Title.ext`).
#[must_use]
pub fn parse_media_filename_metadata(path: &std::path::Path) -> (String, String, String) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled Media");
    let album = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("")
        .to_owned();

    let clean_stem = stem.replace('_', " ");
    if let Some((left, right)) = clean_stem.split_once(" - ") {
        let artist = left.trim();
        let title = right.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_owned(), artist.to_owned(), album);
        }
    }
    (clean_stem.trim().to_owned(), String::new(), album)
}

/// Builds a [`LocalMediaItem`] for a single existing file path if its extension is recognized.
#[must_use]
pub fn build_local_media_item(path: &std::path::Path, folder_path: &str) -> Option<LocalMediaItem> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let media_kind = classify_media_extension(&ext)?;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0);
    let (title, artist, album) = parse_media_filename_metadata(path);
    Some(LocalMediaItem {
        id: local_media_id_for_path(path),
        path: path.to_string_lossy().into_owned(),
        title,
        artist,
        album,
        media_kind,
        extension: ext,
        file_size_bytes: meta.len(),
        duration_secs: None,
        modified_unix,
        resume_secs: 0,
        play_count: 0,
        last_played_unix: None,
        folder_path: folder_path.to_owned(),
        is_favorite: false,
    })
}

/// Recursively scans `root` (up to depth 12, skipping hidden folders) and returns all recognized
/// local video, music, audio, and playlist files sorted deterministically by title.
#[must_use]
pub fn scan_local_media_directory(root: &std::path::Path) -> Vec<LocalMediaItem> {
    const MAX_DEPTH: usize = 12;
    const MAX_FILES: usize = 20_000;

    let folder_key = root.to_string_lossy().into_owned();
    let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut items = Vec::new();

    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH || items.len() >= MAX_FILES {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if items.len() >= MAX_FILES {
                break;
            }
            let path = entry.path();
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if ft.is_file()
                && let Some(item) = build_local_media_item(&path, &folder_key)
            {
                items.push(item);
            }
        }
    }

    items.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    items
}

/// Time window covered by a local-only Visual Year in Review (Recap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum RecapPeriod {
    /// Specific calendar year (for example `2026`).
    Year(i32),
    /// Rolling last 30 days.
    Last30Days,
    /// Complete recorded local history across all years.
    #[default]
    AllTime,
}

impl RecapPeriod {
    /// Human-readable period headline (for example `"2026"`, `"Last 30 Days"`, `"All Time"`).
    #[must_use]
    pub fn display_label(self) -> String {
        match self {
            Self::Year(y) => y.to_string(),
            Self::Last30Days => "Last 30 Days".to_owned(),
            Self::AllTime => "All Time".to_owned(),
        }
    }
}

/// Source format bucket tracked inside playback sessions and Year in Review analytics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackSourceKind {
    /// Standard online video.
    #[default]
    OnlineVideo,
    /// Online vertical Short.
    OnlineShort,
    /// Online live broadcast or replay.
    OnlineLive,
    /// Local video file on disk.
    LocalVideo,
    /// Local music track on disk.
    LocalMusic,
    /// Local audio / podcast file on disk.
    LocalAudio,
}

impl PlaybackSourceKind {
    /// Stable SQLite storage slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnlineVideo => "online-video",
            Self::OnlineShort => "online-short",
            Self::OnlineLive => "online-live",
            Self::LocalVideo => "local-video",
            Self::LocalMusic => "local-music",
            Self::LocalAudio => "local-audio",
        }
    }

    /// Parses a stored SQLite slug into [`PlaybackSourceKind`].
    #[must_use]
    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "online-short" => Self::OnlineShort,
            "online-live" => Self::OnlineLive,
            "local-video" => Self::LocalVideo,
            "local-music" => Self::LocalMusic,
            "local-audio" => Self::LocalAudio,
            _ => Self::OnlineVideo,
        }
    }
}

/// One recorded local playback session event persisted for Year in Review analytics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSessionEvent {
    /// Stable session event identifier.
    pub id: String,
    /// Video ID or local media item ID.
    pub media_id: String,
    /// Media title snapshot.
    pub title: String,
    /// Channel ID or local artist key.
    pub creator_id: String,
    /// Channel name or local artist name.
    pub creator_name: String,
    /// Optional thumbnail URL.
    pub thumbnail_url: Option<String>,
    /// Optional local file path (present for Local Media sessions).
    pub local_path: Option<String>,
    /// Media source classification.
    pub source_kind: PlaybackSourceKind,
    /// Watched or listened duration in seconds for this session.
    pub watched_secs: u64,
    /// Session timestamp in Unix epoch seconds.
    pub played_at_unix: i64,
}

/// Top creator or channel entry inside [`YearRecapSummary`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecapChannelRank {
    /// Channel or artist identifier.
    pub channel_id: String,
    /// Display name.
    pub channel_name: String,
    /// Optional cached circular avatar URL.
    pub avatar_url: Option<String>,
    /// Number of plays/videos watched for this creator.
    pub play_count: usize,
    /// Total watched/listened seconds for this creator.
    pub total_secs: u64,
    /// Percentage share of total watch/listen time (`0.0..=100.0`).
    pub share_percent: f32,
}

/// Top replayed video or local music/audio track inside [`YearRecapSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecapVideoRank {
    /// Video ID or local media ID.
    pub media_id: String,
    /// Display title.
    pub title: String,
    /// Channel or artist name.
    pub creator_name: String,
    /// Optional thumbnail URL.
    pub thumbnail_url: Option<String>,
    /// Optional local file path for instant local replay.
    pub local_path: Option<String>,
    /// Source category.
    pub source_kind: PlaybackSourceKind,
    /// Play count during this period.
    pub play_count: usize,
    /// Total watched/listened seconds during this period.
    pub total_secs: u64,
}

/// Watch/listening time split across online and local media categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RecapFormatSplit {
    /// Seconds spent watching online long-form videos.
    pub online_video_secs: u64,
    /// Seconds spent watching online Shorts.
    pub online_short_secs: u64,
    /// Seconds spent watching online live streams.
    pub online_live_secs: u64,
    /// Seconds spent watching local video files.
    pub local_video_secs: u64,
    /// Seconds spent listening to local music files.
    pub local_music_secs: u64,
    /// Seconds spent listening to local audio/podcast files.
    pub local_audio_secs: u64,
}

impl RecapFormatSplit {
    /// Total online playback seconds.
    #[must_use]
    pub const fn total_online_secs(self) -> u64 {
        self.online_video_secs
            .saturating_add(self.online_short_secs)
            .saturating_add(self.online_live_secs)
    }

    /// Total local playback seconds across videos, music, and audio.
    #[must_use]
    pub const fn total_local_secs(self) -> u64 {
        self.local_video_secs
            .saturating_add(self.local_music_secs)
            .saturating_add(self.local_audio_secs)
    }
}

/// Complete 100% local, privacy-preserving Year in Review (Visual Recap) analytics summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YearRecapSummary {
    /// Selected recap period.
    pub period: RecapPeriod,
    /// Human-readable period label (for example `"2026"` or `"All Time"`).
    pub period_label: String,
    /// Total watched and listened seconds across online + local media.
    pub total_watch_secs: u64,
    /// Total distinct online videos watched.
    pub total_videos_watched: usize,
    /// Total local media plays (videos + music + audio).
    pub total_local_media_plays: usize,
    /// Total seconds played from local files.
    pub total_local_media_secs: u64,
    /// Number of unique channels/artists listened to.
    pub unique_channels_count: usize,
    /// Number of distinct calendar days with recorded playback.
    pub active_days_count: usize,
    /// Longest consecutive-day watching/listening streak.
    pub longest_streak_days: usize,
    /// Peak month name (`"January"`..`"December"`).
    pub peak_month_name: String,
    /// Total seconds recorded during the peak month.
    pub peak_month_secs: u64,
    /// Hours watched/listened per month (`0` = Jan .. `11` = Dec).
    pub monthly_hours: [f32; 12],
    /// Peak listening hour of day (`0..=23`, UTC).
    pub peak_hour_of_day: u8,
    /// Activity count per hour of day (`0..=23`).
    pub hourly_distribution: [u32; 24],
    /// Friendly listening rhythm persona derived from peak hour and streaks.
    pub listening_persona: String,
    /// Top 5 channels/artists ranked by total watch/listen time.
    pub top_channels: Vec<RecapChannelRank>,
    /// Top 5 most-played videos and local tracks.
    pub top_videos: Vec<RecapVideoRank>,
    /// Most frequent meaningful topic keywords extracted from titles.
    pub top_keywords: Vec<(String, usize)>,
    /// Breakdown between Online Videos, Shorts, Live, Local Videos, Local Music, and Local Audio.
    pub format_split: RecapFormatSplit,
}

impl Default for YearRecapSummary {
    fn default() -> Self {
        Self {
            period: RecapPeriod::AllTime,
            period_label: "All Time".to_owned(),
            total_watch_secs: 0,
            total_videos_watched: 0,
            total_local_media_plays: 0,
            total_local_media_secs: 0,
            unique_channels_count: 0,
            active_days_count: 0,
            longest_streak_days: 0,
            peak_month_name: "January".to_owned(),
            peak_month_secs: 0,
            monthly_hours: [0.0; 12],
            peak_hour_of_day: 20,
            hourly_distribution: [0; 24],
            listening_persona: "Quiet Observer".to_owned(),
            top_channels: Vec::new(),
            top_videos: Vec::new(),
            top_keywords: Vec::new(),
            format_split: RecapFormatSplit::default(),
        }
    }
}

/// Maps a peak activity hour (`0..=23`) to an evocative local listening persona title.
#[must_use]
pub const fn compute_listener_persona(peak_hour: u8) -> &'static str {
    match peak_hour {
        5..=8 => "Early Dawn Listener",
        9..=11 => "Morning Focus Scholar",
        12..=16 => "Daytime Deep Diver",
        17..=20 => "Evening Studio Regular",
        21..=23 => "Night Owl Explorer",
        _ => "Midnight Archivist",
    }
}

/// Formats total seconds into a compact human-readable duration (for example `"42h 18m"` or `"19m"`).
#[must_use]
pub fn format_recap_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{total_secs}s")
    }
}
