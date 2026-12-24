//! Local library, profile, folder, history, search, download, pack, and sync models.

use serde::{Deserialize, Serialize};

use crate::id::{ChannelId, DownloadId, FolderId, PlaylistId, ProfileId, VideoId};
use crate::media::{MediaQuality, VideoSummary};

/// Workspace profile scoping subscriptions, folders, and optional isolated views.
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
    /// Creation timestamp in Unix epoch seconds.
    pub created_at_unix: i64,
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
