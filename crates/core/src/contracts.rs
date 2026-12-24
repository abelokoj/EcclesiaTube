//! Core service trait boundaries decoupled from extraction, enrichment, and playback backends.

use std::time::Duration;

use crate::enrichment::{DeArrowBranding, DislikeStats, SponsorCategory, SponsorSegment};
use crate::error::{MediaError, PlayerError};
use crate::id::{ChannelId, PlaylistId, VideoId};
use crate::library::{SearchFilters, SearchResults};
use crate::media::{
    AbLoopRange, ChannelDetails, Comment, FeedItem, FeedKind, MediaQuality, MuteMode,
    PlaybackSnapshot, PlayerCapabilities, PlayerEngineKind, PlaylistEntry, PlaylistSummary,
    StreamManifest, VideoDetails,
};

/// Decoupled metadata, feed, search, and stream extraction boundary.
///
/// Implemented by in-process pure-Rust extractors (`rustypipe`, conditional ETag RSS),
/// optional signed sidecar packs (`yt-dlp`), and optional self-hosted proxy adapters.
pub trait MediaSource: Send + Sync {
    /// Human-readable stable identifier for diagnostics and fallback telemetry.
    fn source_name(&self) -> &'static str;

    /// Fetches full metadata, chapters, playability, and related items for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network, parsing, or playability resolution failure.
    fn fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError>;

    /// Resolves playable video, audio, HLS, caption, and storyboard streams for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if streams cannot be extracted or deciphered.
    fn resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError>;

    /// Fetches profile metadata for `channel_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] if the channel cannot be found or parsed.
    fn fetch_channel_details(&self, channel_id: &ChannelId) -> Result<ChannelDetails, MediaError>;

    /// Fetches recent items for `channel_id` in the requested [`FeedKind`] bucket.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parsing failure.
    fn fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError>;

    /// Executes a filtered search query with optional pagination `continuation`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parsing failure.
    fn search(
        &self,
        query: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError>;

    /// Fetches metadata and ordered entries for a remote playlist.
    ///
    /// # Errors
    /// Returns [`MediaError`] if the playlist cannot be fetched.
    fn fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError>;

    /// Fetches top-level comments for `video_id` with optional pagination `continuation`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parsing failure.
    fn fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError>;
}

/// Playback engine abstraction isolating native `libmpv` FFI and external desktop players.
pub trait PlayerBackend: Send {
    /// Identifies the concrete engine behind this backend.
    fn engine_kind(&self) -> PlayerEngineKind;

    /// Reports static capabilities supported by this engine.
    fn capabilities(&self) -> PlayerCapabilities;

    /// Returns the latest immutable playback snapshot.
    fn snapshot(&self) -> PlaybackSnapshot;

    /// Loads a resolved [`StreamManifest`] starting at `start_offset`.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine cannot initialize or open the stream.
    fn load(
        &mut self,
        manifest: &StreamManifest,
        start_offset: Duration,
    ) -> Result<(), PlayerError>;

    /// Starts or resumes playback.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine cannot transition to playing.
    fn play(&mut self) -> Result<(), PlayerError>;

    /// Pauses playback while retaining the current timestamp.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine cannot pause.
    fn pause(&mut self) -> Result<(), PlayerError>;

    /// Stops playback and releases active decode buffers.
    ///
    /// # Errors
    /// Returns [`PlayerError`] on teardown failure.
    fn stop(&mut self) -> Result<(), PlayerError>;

    /// Seeks to an absolute `position`.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if seeking fails or is unsupported for this stream.
    fn seek(&mut self, position: Duration) -> Result<(), PlayerError>;

    /// Sets linear playback volume (`0.0..=2.0`, clamped by engine capability).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `volume` is non-finite or negative.
    fn set_volume(&mut self, volume: f32) -> Result<(), PlayerError>;

    /// Sets audio mute state explicitly via [`MuteMode`].
    ///
    /// # Errors
    /// Returns [`PlayerError`] on engine failure.
    fn set_mute(&mut self, mode: MuteMode) -> Result<(), PlayerError>;

    /// Sets playback speed multiplier (`0.25..=10.0`).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `rate` is outside valid bounds.
    fn set_playback_rate(&mut self, rate: f32) -> Result<(), PlayerError>;

    /// Switches target video quality tier.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if switching fails.
    fn select_quality(&mut self, quality: MediaQuality) -> Result<(), PlayerError>;

    /// Selects a caption track by BCP-47 language code, or `None` to disable captions.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the caption track cannot be selected.
    fn select_caption(&mut self, language_code: Option<&str>) -> Result<(), PlayerError>;

    /// Sets or clears an inclusive A-B repeat loop range.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine does not support A-B looping or `range` is invalid.
    fn set_ab_loop(&mut self, range: Option<AbLoopRange>) -> Result<(), PlayerError>;
}

/// Community enrichment lookup contract (SponsorBlock, DeArrow, dislike stats).
pub trait EnrichmentSource: Send + Sync {
    /// Fetches crowd-sourced SponsorBlock segments for `video_id` matching `categories`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or response parsing failure.
    fn fetch_sponsor_segments(
        &self,
        video_id: &VideoId,
        categories: &[SponsorCategory],
    ) -> Result<Vec<SponsorSegment>, MediaError>;

    /// Fetches DeArrow title and thumbnail replacement metadata for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or response parsing failure.
    fn fetch_dearrow_branding(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<DeArrowBranding>, MediaError>;

    /// Fetches opt-in community dislike statistics for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or response parsing failure.
    fn fetch_dislike_stats(&self, video_id: &VideoId) -> Result<Option<DislikeStats>, MediaError>;
}
