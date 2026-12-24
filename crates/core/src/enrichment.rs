//! Enrichment domain types for SponsorBlock, DeArrow, dislike stats, and transcripts.

use serde::{Deserialize, Serialize};

use crate::id::VideoId;

/// Segment category for SponsorBlock lookups and seekbar overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsorCategory {
    /// Paid sponsorship read.
    Sponsor,
    /// Unpaid or self-promotion segment.
    Selfpromo,
    /// Subscribe/like/follow interaction reminder.
    Interaction,
    /// Intermission or intro animation.
    Intro,
    /// Endcards and credits.
    Outro,
    /// Preview or recap segment.
    Preview,
    /// Non-music section inside a music video.
    MusicOfftopic,
    /// Tangent or filler jokes.
    Filler,
    /// Single-point highlight jump marker.
    PoiHighlight,
}

impl SponsorCategory {
    /// All standard SponsorBlock categories in Settings display order.
    pub const ALL: [Self; 9] = [
        Self::Sponsor,
        Self::Selfpromo,
        Self::Interaction,
        Self::Intro,
        Self::Outro,
        Self::Preview,
        Self::MusicOfftopic,
        Self::Filler,
        Self::PoiHighlight,
    ];

    /// Wire category identifier expected by the SponsorBlock HTTP API.
    #[must_use]
    pub const fn api_key(self) -> &'static str {
        match self {
            Self::Sponsor => "sponsor",
            Self::Selfpromo => "selfpromo",
            Self::Interaction => "interaction",
            Self::Intro => "intro",
            Self::Outro => "outro",
            Self::Preview => "preview",
            Self::MusicOfftopic => "music_offtopic",
            Self::Filler => "filler",
            Self::PoiHighlight => "poi_highlight",
        }
    }
}

/// User-configured action for a [`SponsorCategory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SponsorAction {
    /// Automatically skip past the segment during playback.
    AutoSkip,
    /// Display a prompt button allowing one-click skipping.
    PromptToSkip,
    /// Highlight the segment on the seekbar without skipping.
    #[default]
    ShowInSeekBar,
    /// Mute audio while inside the segment.
    MuteAudio,
    /// Ignore segments in this category.
    Ignore,
}

/// Per-category SponsorBlock rule stored in settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsorCategoryRule {
    /// Target category.
    pub category: SponsorCategory,
    /// Action taken during playback.
    pub action: SponsorAction,
    /// Optional hex seekbar tint override (`#RRGGBB`).
    pub color_hex: Option<String>,
}

/// Single time-bounded SponsorBlock segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SponsorSegment {
    /// Segment UUID assigned by SponsorBlock.
    pub uuid: String,
    /// Category of the segment.
    pub category: SponsorCategory,
    /// Segment start in seconds.
    pub start_secs: f64,
    /// Segment end in seconds.
    pub end_secs: f64,
    /// Number of community votes if returned.
    pub votes: i32,
}

/// Community-submitted replacement title and thumbnail from DeArrow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeArrowBranding {
    /// Target video identifier.
    pub video_id: VideoId,
    /// Optional crowd-sourced non-clickbait title.
    pub title: Option<String>,
    /// Optional replacement thumbnail URL or timestamped frame URL.
    pub thumbnail_url: Option<String>,
    /// Whether the replacement title was voted original/unchanged.
    pub original_title_preferred: bool,
}

/// Opt-in community dislike estimation metadata.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DislikeStats {
    /// Estimated likes.
    pub likes: u64,
    /// Estimated dislikes.
    pub dislikes: u64,
    /// Normalized 1.0..=5.0 rating if available.
    pub rating: Option<f32>,
}

/// Timed transcript line indexed for full-text search and interactive study navigation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptCue {
    /// Start timestamp in seconds.
    pub start_secs: f64,
    /// Duration in seconds.
    pub duration_secs: f64,
    /// Cleaned cue text.
    pub text: String,
}

/// Normalized replay intensity bucket along a video's most-replayed seekbar heatmap.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HeatmapBucket {
    /// Bucket start offset in seconds.
    pub start_secs: f64,
    /// Bucket duration in seconds.
    pub duration_secs: f64,
    /// Normalized replay intensity (`0.0..=1.0`).
    pub intensity: f32,
}

/// Community vote action submitted to the opt-in SponsorBlock voting API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SponsorVoteKind {
    /// Confirm that a segment is accurate (`type=1`).
    Upvote,
    /// Report that a segment is inaccurate (`type=0`).
    Downvote,
    /// Clear a previous vote (`type=20`).
    Undo,
}

impl SponsorVoteKind {
    /// Wire numeric `type` parameter expected by the SponsorBlock `/api/voteOnSponsorTime` endpoint.
    #[must_use]
    pub const fn api_type(self) -> u8 {
        match self {
            Self::Downvote => 0,
            Self::Upvote => 1,
            Self::Undo => 20,
        }
    }
}
