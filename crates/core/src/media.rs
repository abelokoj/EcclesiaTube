//! Video, channel, feed, stream, playlist, comment, and playback state models.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::id::{ChannelId, PlaylistId, VideoId};

/// Feed category tabs for subscriptions and channel pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedKind {
    /// Standard long-form videos.
    #[default]
    Videos,
    /// Short vertical videos.
    Shorts,
    /// Live streams and archived live broadcasts.
    Live,
    /// Channel community posts.
    Posts,
}

/// Playback engine selected for a Watch session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlayerEngineKind {
    /// Primary native `libmpv` hardware-decoded engine rendered directly into the UI surface.
    #[default]
    #[serde(alias = "composited-shaka")]
    Libmpv,
    /// Hand-off to a configured external desktop media player.
    External,
}

/// Supported built-in external desktop media player presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalPlayerPreset {
    /// `mpv` media player.
    #[default]
    Mpv,
    /// `VLC` media player.
    Vlc,
    /// `IINA` (macOS).
    Iina,
    /// `Celluloid` (Linux GTK).
    Celluloid,
    /// `SMPlayer`.
    Smplayer,
    /// `MPC-BE` (Windows).
    MpcBe,
    /// `MPC-HC` (Windows).
    MpcHc,
    /// `PotPlayer` (Windows).
    PotPlayer,
    /// `Clapper` (Linux).
    Clapper,
    /// `Haruna` (Linux KDE).
    Haruna,
}

/// Stream transport mode preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StreamFormatMode {
    /// Adaptive DASH / segmented streaming (default).
    #[default]
    AdaptiveDash,
    /// Progressive single-file muxed stream.
    Progressive,
    /// Audio-only playback mode.
    AudioOnly,
    /// HLS live/DVR manifest transport.
    Hls,
}

/// Viewing layout mode for the Watch stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ViewingMode {
    /// Standard Watch page with adjacent sidebar.
    #[default]
    Standard,
    /// Full-width cinema theater stage above metadata.
    Theatre,
    /// Viewport-filling player inside the window frame.
    FullWindow,
    /// OS fullscreen video playback.
    Fullscreen,
    /// Docked corner mini-player inside the main shell.
    MiniPlayer,
    /// Detached aspect-locked `16:9` floating picture-in-picture OS window.
    PictureInPicture,
}

/// Explicit audio mute state passed to [`crate::PlayerBackend::set_mute`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MuteMode {
    /// Audio output is active.
    #[default]
    Unmuted,
    /// Audio output is muted.
    Muted,
}

/// Current lifecycle state of a playback engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackState {
    /// No media loaded.
    #[default]
    Idle,
    /// Opening stream and buffering initial frames.
    Buffering,
    /// Actively playing.
    Playing,
    /// Paused at current timestamp.
    Paused,
    /// Reached end of media.
    Ended,
    /// Encountered a playback error.
    Failed,
}

/// Playability diagnosis returned alongside video metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoPlayability {
    /// Ready for normal playback.
    #[default]
    Playable,
    /// Upcoming scheduled premiere with optional Unix timestamp.
    UpcomingPremiere {
        /// Scheduled start epoch seconds, if published.
        scheduled_unix: Option<i64>,
    },
    /// Blocked by local family-safe parental policy.
    BlockedByParentalPolicy,
    /// Private or unlisted access error.
    Private,
    /// Requires channel membership or paywall.
    MembersOnly,
    /// Protected by platform DRM unavailable in local playback.
    DrmProtected,
    /// Unavailable for another reason.
    Unavailable {
        /// Human-readable reason.
        reason: String,
    },
}

/// Target video resolution tier.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum MediaQuality {
    /// Automatic quality selection based on bandwidth and display.
    #[default]
    Auto,
    /// 144p.
    P144,
    /// 240p.
    P240,
    /// 360p.
    P360,
    /// 480p.
    P480,
    /// 720p HD.
    P720,
    /// 1080p Full HD.
    P1080,
    /// 1440p QHD.
    P1440,
    /// 2160p 4K UHD.
    P2160,
}

/// Inclusive A-B repeat loop window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbLoopRange {
    /// Loop start timestamp.
    pub start: Duration,
    /// Loop end timestamp.
    pub end: Duration,
}

/// Selectable audio track metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    /// Stable track identifier.
    pub id: String,
    /// Display label (language and role).
    pub label: String,
    /// BCP-47 language tag if known.
    pub language: Option<String>,
    /// Whether this track is marked as the creator's original audio.
    pub is_original: bool,
}

/// Video stream candidate in a [`StreamManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoStream {
    /// Direct media URL.
    pub url: String,
    /// MIME type and codec string (for example `video/webm; codecs="av01.0.08M.08"`).
    pub mime_type: String,
    /// Vertical pixel resolution.
    pub height: u32,
    /// Frames per second rounded to the nearest integer.
    pub fps: u32,
    /// Average bitrate in bits per second.
    pub bitrate_bps: u64,
    /// Whether this stream carries HDR transfer characteristics.
    pub is_hdr: bool,
    /// Whether audio is already muxed into this stream.
    pub has_audio: bool,
}

/// Audio stream candidate in a [`StreamManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStream {
    /// Direct audio URL.
    pub url: String,
    /// MIME type and codec string.
    pub mime_type: String,
    /// Average bitrate in bits per second.
    pub bitrate_bps: u64,
    /// BCP-47 language tag if known.
    pub language: Option<String>,
    /// Human-readable track name.
    pub track_name: Option<String>,
}

/// Subtitle or closed-caption track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionTrack {
    /// BCP-47 language code.
    pub language_code: String,
    /// Display label for the captions menu.
    pub label: String,
    /// Direct caption file URL (WebVTT or TTML/SRT).
    pub url: String,
    /// Whether captions were auto-generated by speech recognition.
    pub is_auto_generated: bool,
}

/// Video chapter marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Chapter display title.
    pub title: String,
    /// Start offset in seconds.
    pub start_secs: u64,
    /// Optional chapter thumbnail URL.
    pub thumbnail_url: Option<String>,
}

/// Seekbar hover preview storyboard sprite metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryboardSpec {
    /// Template URL for sprite sheets.
    pub template_url: String,
    /// Individual frame width in pixels.
    pub frame_width: u32,
    /// Individual frame height in pixels.
    pub frame_height: u32,
    /// Columns per sprite sheet.
    pub cols: u32,
    /// Rows per sprite sheet.
    pub rows: u32,
    /// Interval between consecutive frames in milliseconds.
    pub interval_ms: u32,
}

/// Resolved playback streams and auxiliary tracks for a single video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamManifest {
    /// Target video identifier.
    pub video_id: VideoId,
    /// Available video streams ordered by preference.
    pub video_streams: Vec<VideoStream>,
    /// Available audio-only streams ordered by preference.
    pub audio_streams: Vec<AudioStream>,
    /// Optional HLS manifest URL for live or DVR playback.
    pub hls_manifest_url: Option<String>,
    /// Available subtitle/caption tracks.
    pub captions: Vec<CaptionTrack>,
    /// Optional storyboard preview specification.
    pub storyboard: Option<StoryboardSpec>,
    /// Estimated expiration timestamp in Unix epoch seconds.
    pub expires_at_unix: Option<i64>,
    /// Optional HTTP `User-Agent` matching the upstream client that resolved these stream URLs.
    #[serde(default)]
    pub stream_user_agent: Option<String>,
}

/// Compact video metadata displayed on feed, search, playlist, and recommendation cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSummary {
    /// Video identifier.
    pub id: VideoId,
    /// Display title.
    pub title: String,
    /// Uploader channel identifier.
    pub channel_id: ChannelId,
    /// Uploader display name.
    pub channel_name: String,
    /// Duration in seconds (`None` for active live broadcasts or unenriched RSS entries).
    pub duration_secs: Option<u64>,
    /// View count if published.
    pub view_count: Option<u64>,
    /// Publish timestamp in Unix epoch seconds.
    pub published_unix: Option<i64>,
    /// Primary thumbnail URL.
    pub thumbnail_url: Option<String>,
    /// Feed classification (`Videos`, `Shorts`, `Live`).
    pub kind: FeedKind,
    /// Whether the broadcast is currently live.
    pub is_live: bool,
    /// Whether this item is a scheduled upcoming premiere.
    pub is_upcoming: bool,
}

/// Full video metadata displayed on the Watch page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoDetails {
    /// Core card-level summary fields.
    pub summary: VideoSummary,
    /// Full description text.
    pub description: String,
    /// Like count if available.
    pub like_count: Option<u64>,
    /// Whether the uploader channel is verified.
    pub channel_verified: bool,
    /// Channel avatar URL.
    pub channel_avatar_url: Option<String>,
    /// Extracted chapter list.
    pub chapters: Vec<Chapter>,
    /// Playability state.
    pub playability: VideoPlayability,
    /// Related recommended videos.
    pub related: Vec<VideoSummary>,
}

/// Compact channel metadata used in subscriptions, search, and sidebars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSummary {
    /// Channel identifier.
    pub id: ChannelId,
    /// Channel display name.
    pub name: String,
    /// Optional handle (for example `@example`).
    pub handle: Option<String>,
    /// Avatar URL.
    pub avatar_url: Option<String>,
    /// Subscriber count if publicly disclosed.
    pub subscriber_count: Option<u64>,
    /// Whether the channel carries a verification badge.
    pub is_verified: bool,
}

/// Extended channel page metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDetails {
    /// Core channel summary.
    pub summary: ChannelSummary,
    /// Channel description / About text.
    pub description: String,
    /// Banner image URL.
    pub banner_url: Option<String>,
    /// Country or region label if published.
    pub country: Option<String>,
}

/// Unified item returned in subscription and channel feeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedItem {
    /// Video card metadata.
    pub video: VideoSummary,
    /// Feed bucket this item belongs to.
    pub feed_kind: FeedKind,
}

/// Comment or reply displayed on the Watch page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// Stable comment identifier.
    pub id: String,
    /// Author display name.
    pub author: String,
    /// Optional author channel identifier.
    pub author_channel_id: Option<ChannelId>,
    /// Author avatar URL.
    pub author_avatar_url: Option<String>,
    /// Plain comment body.
    pub text: String,
    /// Published label or ISO timestamp.
    pub published_label: String,
    /// Like count.
    pub like_count: u64,
    /// Whether the creator pinned this comment.
    pub is_pinned: bool,
    /// Whether the creator hearted this comment.
    pub is_hearted: bool,
    /// Number of nested replies.
    pub reply_count: u64,
}

/// Channel community post displayed on a channel Posts tab or single-post view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityPost {
    /// Stable community post identifier.
    pub post_id: String,
    /// Author channel identifier.
    pub channel_id: ChannelId,
    /// Author channel display name.
    pub channel_name: String,
    /// Optional author avatar URL.
    #[serde(default)]
    pub channel_avatar_url: Option<String>,
    /// Plain post body text.
    pub text: String,
    /// Relative or formatted publication label.
    #[serde(default)]
    pub published_label: String,
    /// Publication timestamp in Unix epoch seconds, if resolved.
    #[serde(default)]
    pub published_unix: Option<i64>,
    /// Like count if published.
    #[serde(default)]
    pub like_count: Option<u64>,
    /// Comment count if published.
    #[serde(default)]
    pub comment_count: Option<u64>,
    /// Attached image URLs (single image or multi-image carousel).
    #[serde(default)]
    pub image_urls: Vec<String>,
    /// Optional video attachment referenced by this post.
    #[serde(default)]
    pub attached_video: Option<VideoSummary>,
    /// Poll choice labels when the post includes a community poll.
    #[serde(default)]
    pub poll_choices: Vec<String>,
}

/// Single message from an active live broadcast chat or archived VOD live-chat replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChatEntry {
    /// Stable message identifier.
    pub id: String,
    /// Message author display name.
    pub author: String,
    /// Optional author channel identifier.
    #[serde(default)]
    pub author_channel_id: Option<ChannelId>,
    /// Optional author avatar URL.
    #[serde(default)]
    pub author_avatar_url: Option<String>,
    /// Plain message body text.
    pub text: String,
    /// Formatted wall-clock or relative timestamp label displayed in the chat rail.
    #[serde(default)]
    pub timestamp_label: String,
    /// Video playback offset in seconds for archived VOD live-chat replay (`None` for live).
    #[serde(default)]
    pub video_offset_secs: Option<u64>,
    /// Whether the author is the channel owner.
    #[serde(default)]
    pub is_owner: bool,
    /// Whether the author is a channel moderator.
    #[serde(default)]
    pub is_moderator: bool,
    /// Whether the author is a channel member.
    #[serde(default)]
    pub is_member: bool,
    /// Optional badge label for highlighted or paid chat messages.
    #[serde(default)]
    pub highlight_badge: Option<String>,
}

/// Summary metadata for a local or remote playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    /// Playlist identifier.
    pub id: PlaylistId,
    /// Playlist title.
    pub title: String,
    /// Optional playlist description.
    pub description: String,
    /// Total item count.
    pub item_count: usize,
    /// Whether this playlist is stored locally (rather than fetched remotely).
    pub is_local: bool,
    /// Whether deletion is protected (such as built-in Watch Later or Favorites).
    pub is_protected: bool,
    /// Last updated Unix timestamp.
    pub updated_at_unix: i64,
}

/// Single ordered video entry inside a playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    /// Unique row identifier allowing duplicate videos within a playlist.
    pub entry_id: String,
    /// Video metadata snapshot.
    pub video: VideoSummary,
    /// Zero-based position in custom sort order.
    pub position: usize,
    /// Unix epoch seconds when added.
    pub added_at_unix: i64,
}

/// Feature flags advertised by a [`crate::PlayerBackend`] implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayerCapabilities {
    /// Supports hardware video decoding (D3D11 / Metal / VA-API).
    pub hardware_decode: bool,
    /// Supports real-time loudness normalization filter.
    pub loudness_normalization: bool,
    /// Supports frame-step forward/backward while paused.
    pub frame_stepping: bool,
    /// Supports A-B loop ranges.
    pub ab_loop: bool,
    /// Supports external audio output device selection.
    pub audio_device_selection: bool,
}

/// Immutable snapshot of current player runtime state for UI bindings and OS media controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    /// Active engine kind.
    pub engine: PlayerEngineKind,
    /// Currently loaded video identifier, if any.
    pub video_id: Option<VideoId>,
    /// Playback lifecycle state.
    pub state: PlaybackState,
    /// Current playback position in seconds.
    pub position_secs: f64,
    /// Total known duration in seconds.
    pub duration_secs: Option<f64>,
    /// Buffered horizon in seconds.
    pub buffered_secs: f64,
    /// Linear volume (`0.0..=1.0`, or boosted above `1.0` when supported).
    pub volume: f32,
    /// Mute state.
    pub mute: MuteMode,
    /// Playback speed multiplier (`0.25..=10.0`).
    pub playback_rate: f32,
    /// Active resolution tier.
    pub active_quality: MediaQuality,
    /// Active A-B repeat range, if configured.
    pub ab_loop: Option<AbLoopRange>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            engine: PlayerEngineKind::Libmpv,
            video_id: None,
            state: PlaybackState::Idle,
            position_secs: 0.0,
            duration_secs: None,
            buffered_secs: 0.0,
            volume: 1.0,
            mute: MuteMode::Unmuted,
            playback_rate: 1.0,
            active_quality: MediaQuality::Auto,
            ab_loop: None,
        }
    }
}
