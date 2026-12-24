//! Store-specific query options, folder trees, per-channel overrides, and FTS search hits.

use ecclesia_tube_core::{ChannelFilterOverride, SubscriptionFolder, TranscriptCue, VideoId};
use serde::{Deserialize, Serialize};

/// Scope for listing subscribed channels belonging to a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderScope {
    /// Only channels directly assigned to the target folder.
    DirectOnly,
    /// Channels assigned to the target folder or any nested descendant folder.
    IncludeDescendants,
}

/// Hierarchical node returned by [`crate::Store::list_folder_tree`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderTreeNode {
    /// Folder metadata.
    pub folder: SubscriptionFolder,
    /// Ordered nested child folders.
    pub children: Vec<FolderTreeNode>,
}

/// Persisted per-channel playback, SponsorBlock, filter, and conditional RSS validator overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredChannelOverride {
    /// Per-channel speed, SponsorBlock exclusion, and content filter overrides.
    pub filter: ChannelFilterOverride,
    /// Cached HTTP `ETag` validator for conditional RSS polling.
    pub rss_etag: Option<String>,
    /// Cached HTTP `Last-Modified` validator for conditional RSS polling.
    pub rss_last_modified: Option<String>,
    /// Last modification timestamp in Unix epoch seconds.
    pub updated_at_unix: i64,
}

/// Duplicate-handling policy when adding an item to a local playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DuplicatePolicy {
    /// Skip insertion if the same `video_id` is already present in the playlist.
    SkipIfPresent,
    /// Allow multiple entries referencing the same `video_id`.
    AllowDuplicate,
}

/// Policy controlling which watched entries are removed by playlist cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WatchedRemovalPolicy {
    /// Remove only videos whose saved progress reached at least `completion_percent` of duration.
    FullyWatchedOnly {
        /// Threshold percentage (`1..=100`, typically `90`).
        completion_percent: u8,
    },
    /// Remove any video present in Watch History regardless of watch percentage.
    AnyWatchProgress,
}

/// Result of toggling a video in the Quick Bookmark playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickBookmarkOutcome {
    /// Video was added to the quick-bookmark target playlist.
    Added,
    /// Video was already present and has been removed.
    Removed,
}

/// Cached video transcript persisted for offline study and FTS5 full-text search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredTranscript {
    /// Target video identifier.
    pub video_id: VideoId,
    /// BCP-47 transcript language code.
    pub language_code: String,
    /// Snapshot of video title used in FTS5 search results.
    pub video_title: String,
    /// Timed cues ordered by timestamp.
    pub cues: Vec<TranscriptCue>,
    /// Concatenated searchable plain text across all cues.
    pub full_text: String,
    /// Last update timestamp in Unix epoch seconds.
    pub updated_at_unix: i64,
}

/// Entity bucket indexed inside the SQLite FTS5 `library_fts` virtual table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FtsEntityKind {
    /// Watch history video record.
    History,
    /// Subscribed channel record.
    Subscription,
    /// Local playlist metadata or entry.
    Playlist,
    /// Cached timed transcript.
    Transcript,
    /// Timestamped video study note.
    StudyNote,
}

impl FtsEntityKind {
    /// Stable SQLite `entity_kind` string tag.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Subscription => "subscription",
            Self::Playlist => "playlist",
            Self::Transcript => "transcript",
            Self::StudyNote => "study_note",
        }
    }

    /// Parses a stored SQLite `entity_kind` string tag.
    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "history" => Some(Self::History),
            "subscription" => Some(Self::Subscription),
            "playlist" => Some(Self::Playlist),
            "transcript" => Some(Self::Transcript),
            "study_note" => Some(Self::StudyNote),
            _ => None,
        }
    }
}

/// Structured hit returned from [`crate::Store::search_fts_scoped`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtsSearchHit {
    /// Entity category matched.
    pub kind: FtsEntityKind,
    /// Entity identifier (`video_id`, `channel_id`, or `playlist_id`).
    pub entity_id: String,
    /// Human-readable title snippet.
    pub title: String,
}
