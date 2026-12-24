//! Core domain models, strongly typed identifiers, settings, shortcuts, queue, filters,
//! workspace tab state, and service contracts for Ecclesia Tube.

pub mod appearance;
pub mod contracts;
pub mod enrichment;
pub mod error;
pub mod filter;
pub mod id;
pub mod library;
pub mod media;
pub mod queue;
pub mod settings;
pub mod shortcuts;
pub mod workspace;

pub use appearance::{
    AppIconStyle, CaptionBoxStyle, CaptionColorPolicy, CaptionGeometry, ICON_VARIANT_COUNT,
    IconColorMode, LayoutDensity, TabBarStyle, ThemeFamily, ThemeMode, UiLayoutStyle,
};
pub use contracts::{EnrichmentSource, MediaSource, PlayerBackend};
pub use enrichment::{
    DeArrowBranding, DislikeStats, HeatmapBucket, SponsorAction, SponsorCategory,
    SponsorCategoryRule, SponsorSegment, SponsorVoteKind, TranscriptCue,
};
pub use error::{CoreError, MediaError, PlayerError, ValidationError};
pub use filter::{
    ChannelFilterOverride, ContentFilterEngine, DistractionElement, FilterCompileError,
    FilterDecision, FilterReason, FilterSurface, VideoFilterContext,
};
pub use id::{ChannelId, DownloadId, FolderId, PackId, PlaylistId, ProfileId, TabId, VideoId};
pub use library::{
    ChannelWatchStat, DownloadKind, DownloadRecord, DownloadStatus, HistoryEntry, PackKind,
    Profile, SavedSearch, SearchDateFilter, SearchDurationFilter, SearchFeatureFilter,
    SearchFilters, SearchHistoryEntry, SearchResultItem, SearchResults, SearchSortOrder,
    SearchTypeFilter, StudyNoteRecord, Subscription, SubscriptionFolder, SyncTransportKind,
    WatchHistoryStats, WatchedProgressMode,
};
pub use media::{
    AbLoopRange, AudioStream, AudioTrack, CaptionTrack, ChannelDetails, ChannelSummary, Chapter,
    Comment, CommunityPost, ExternalPlayerPreset, FeedItem, FeedKind, LiveChatEntry, MediaQuality,
    MuteMode, PlaybackSnapshot, PlaybackState, PlayerCapabilities, PlayerEngineKind, PlaylistEntry,
    PlaylistSummary, StoryboardSpec, StreamFormatMode, StreamManifest, VideoDetails,
    VideoPlayability, VideoStream, VideoSummary, ViewingMode,
};
pub use queue::{QueueInsertPosition, QueueItem, QueueLoopMode, QueueShuffleMode, WatchQueue};
pub use settings::{
    AppSettings, AppearanceSettings, AudioEnhancementSettings, AutoplayPolicy, BackendPreference,
    CinemaDimmingSettings, ControlBarPlacement, CustomThemePaletteOverride, DistractionSettings,
    DownloadsSettings, EnhancementBarControls, EnrichmentSettings, ExternalLinkHandling,
    FeedSortOrder, GeneralSettings, HistorySort, LandingPage, LibraryUiSettings, ListLayout,
    MiniPlayerCorner, MiniPlayerSize, ParentalSettings, PlayerEnhancementSettings, PlayerSettings,
    PlaylistIndexSort, PlaylistItemSort, PrivacySettings, ProxyInstanceProtocol, ProxyProtocol,
    ProxySettings, ScreenshotDestination, ScreenshotFormat, ScrollMiniPlayerSettings,
    SettingsError, ShortcutSettings, ShortsBehavior, SidebarMode, SubscriptionsSettings,
    SyncSettings, ThumbnailPreference, VideoCodecPreference, VideoFilterPreset,
    VideoFilterSettings, VideoRotation, VideoTransformSettings, WheelAction, WheelControlSettings,
    WindowSettings,
};
pub use shortcuts::{
    ConflictPolicy, KeyChord, KeyCode, Modifiers, ParseKeyChordError, ShortcutAction,
    ShortcutConflict, ShortcutPreset, ShortcutRegistry, ShortcutScope,
};
pub use workspace::{
    AppRoute, ChannelTab, CloseTabMode, DiscoveryCategory, MAX_CLOSED_TABS_HISTORY,
    MAX_ROUTE_HISTORY_ENTRIES, RouteHistory, TabActivation, TabAudioState, TabGroup, TabPinState,
    TabSleepState, TabState, WorkspaceState,
};

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<VideoId>();
        assert_send_sync::<ChannelId>();
        assert_send_sync::<AppSettings>();
        assert_send_sync::<VideoDetails>();
        assert_send_sync::<StreamManifest>();
        assert_send_sync::<CoreError>();
        assert_send_sync::<ShortcutRegistry>();
        assert_send_sync::<WatchQueue>();
        assert_send_sync::<ContentFilterEngine>();
        assert_send_sync::<WorkspaceState>();
        assert_send_sync::<StudyNoteRecord>();
        assert_send_sync::<SavedSearch>();
        assert_send_sync::<ChannelWatchStat>();
        assert_send_sync::<WatchHistoryStats>();
        assert_send_sync::<CommunityPost>();
        assert_send_sync::<LiveChatEntry>();
        assert_send_sync::<HeatmapBucket>();
        assert_send_sync::<SponsorVoteKind>();
        assert_send_sync::<ProxyInstanceProtocol>();
        assert_send_sync::<CustomThemePaletteOverride>();
        assert_send_sync::<SyncSettings>();
        assert_send_sync::<UiLayoutStyle>();
        assert_send_sync::<ControlBarPlacement>();
        assert_send_sync::<EnhancementBarControls>();
    };

    #[test]
    fn app_icon_variants_round_trip_resource_ids() {
        assert_eq!(AppIconStyle::ALL.len(), ICON_VARIANT_COUNT);
        for (idx, style) in AppIconStyle::ALL.iter().enumerate() {
            let expected_id = u16::try_from(idx + 1).expect("icon count fits in u16");
            assert_eq!(style.resource_id(), expected_id);
            assert_eq!(AppIconStyle::from_resource_id(expected_id), Some(*style));
        }
        assert_eq!(AppIconStyle::from_resource_id(0), None);
        assert_eq!(AppIconStyle::from_resource_id(99), None);
    }

    #[test]
    fn validated_ids_reject_empty_and_whitespace() {
        assert!(VideoId::try_new("dQw4w9WgXcQ").is_ok());
        assert!(VideoId::try_new("").is_err());
        assert!(VideoId::try_new("   ").is_err());
        assert!(ChannelId::try_new("UC_x5XG1OV2P6uZZ5FSM9Ttw").is_ok());
        assert!(ChannelId::try_new("bad id with spaces").is_err());
    }

    #[test]
    fn default_settings_keep_privacy_and_focus_sane() {
        let settings = AppSettings::default();
        assert_eq!(
            settings.appearance.ui_layout_style,
            UiLayoutStyle::CinemaModern
        );
        assert_eq!(settings.appearance.app_icon, AppIconStyle::AluminumSapphire);
        assert_eq!(settings.appearance.tab_bar_style, TabBarStyle::Capsules);
        assert_eq!(settings.player.engine, PlayerEngineKind::Libmpv);
        assert!(!settings.enrichment.sponsorblock_enabled);
        assert!(!settings.enrichment.return_dislikes_enabled);
        assert!(settings.parental.passphrase_hash.is_none());
    }

    #[test]
    fn stream_manifest_supports_optional_stream_user_agent_with_default() {
        let manifest = StreamManifest {
            video_id: VideoId::try_new("dQw4w9WgXcQ").expect("valid id"),
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
            hls_manifest_url: None,
            captions: Vec::new(),
            storyboard: None,
            expires_at_unix: Some(1_800_000_000),
            stream_user_agent: Some("com.google.ios.youtube/19.29.1".to_owned()),
        };
        assert_eq!(
            manifest.stream_user_agent.as_deref(),
            Some("com.google.ios.youtube/19.29.1")
        );
    }
}
