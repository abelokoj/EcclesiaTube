//! Central reactive application store connecting the NSH 0.11 UI to real workspace crates:
//! SQLite WAL + FTS5 (`store`), live extraction (`extract`), community enrichment (`enrich`),
//! offline downloads (`downloads`), Ed25519 packs (`packs`), pure-native `libmpv` Direct2D
//! playback (`player` + `player-win`), encrypted sync (`sync`), and OS integrations (`platform`).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    AppIconStyle, AppSettings, AudioEnhancementSettings, AutoplayPolicy, BackendPreference,
    CaptionBoxStyle, CaptionColorPolicy, CaptionGeometry, ChannelDetails, ChannelFilterOverride,
    ChannelId, ChannelSummary, Comment, CommunityPost, DEFAULT_APP_FONT_SIZE_PT,
    DEFAULT_SIDEBAR_CHANNELS_GRID_COLUMNS, DEFAULT_SIDEBAR_WIDTH_PX, DeArrowBranding, DislikeStats,
    DownloadRecord, EnrichmentSource, ExternalPlayerPreset, FeedItem, FeedKind, FolderId,
    HeatmapBucket, HistoryEntry, IconColorMode, LandingPage, LayoutDensity, LiveChatEntry,
    LocalMediaFolder, LocalMediaItem, MAX_SIDEBAR_CHANNELS_GRID_COLUMNS, MAX_SIDEBAR_WIDTH_PX,
    MIN_SIDEBAR_CHANNELS_GRID_COLUMNS, MIN_SIDEBAR_WIDTH_PX, MediaPlatformKind, MediaQuality,
    MediaSource, MuteMode, PackId, PackKind, PlaybackSessionEvent, PlaybackSnapshot,
    PlaybackSourceKind, PlaybackState, PlayerEngineKind, PlaylistEntry, PlaylistId,
    PlaylistSummary, Profile, ProfileId, RecapPeriod, SavedSearch, ScreenshotDestination,
    ScreenshotFormat, SearchDurationFilter, SearchFilters, SearchHistoryEntry, SearchResultItem,
    SearchResults, SearchTypeFilter, ShortcutConflict, ShortcutPreset, ShortcutRegistry,
    ShortsBehavior, SidebarChannelsLayout, SponsorAction, SponsorCategory, SponsorSegment,
    StreamFormatMode, StreamManifest, StudyNoteRecord, Subscription, SubscriptionFolder,
    SyncTransportKind, TabBarStyle, TabId, ThemeFamily, ThemeMode, TranscriptCue, UiLayoutStyle,
    VideoDetails, VideoFilterPreset, VideoFilterSettings, VideoId, VideoPlayability, VideoRotation,
    VideoSummary, VideoTransformSettings, ViewingMode, WatchHistoryStats, WatchQueue,
    WatchedProgressMode, WheelAction, WorkspaceKind, YearRecapSummary, normalize_font_size_pt,
};
use ecclesia_tube_downloads::DownloadManager;
use ecclesia_tube_enrich::{
    EnrichmentHub, SponsorPlaybackTracker, StoryboardCalculator, extract_description_chapters,
    resolve_chapters, video_hash_prefix,
};
use ecclesia_tube_extract::{
    ChannelAboutDetails, ExploreCategory, ExtractionRouter, ExtractorConfig, InstanceHealth,
    LiveChatMode, PrimaryBackendMode, RssBatchConfig, RssChannelTarget,
    default_rustypipe_cache_dir, format_proxy_uri,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, PackManager, RuntimeBinary, WhisperModelTier, WhisperStatus,
};
use ecclesia_tube_platform::{
    DeepLinkTarget, SleepInhibitKind, SleepInhibitor, copy_image_to_clipboard, parse_deep_link,
};
use ecclesia_tube_player::{
    MAX_PLAYBACK_RATE, MIN_PLAYBACK_RATE, MpvRenderEngine, NativePlaybackTelemetry,
    build_external_command, is_libmpv_available, spawn_external_player,
};
#[cfg(target_os = "windows")]
use ecclesia_tube_player_win::InteractionCallback;
use ecclesia_tube_player_win::VideoSurfaceInteraction;
use ecclesia_tube_store::{
    ALL_CHANNELS_PROFILE_ID, DuplicatePolicy, ParentalLockPolicy, ParentalLockStatus,
    ParentalVerificationOutcome, Store,
};
use ecclesia_tube_sync::{SyncConfig, SyncCoordinator, SyncStatus};
use nsh_core::desktop::WindowMode;
use nsh_core::element::desktop::WindowRef;
use nsh_core::file_dialog::FileFilter;
use nsh_core::media_session::{MediaMetadata, MediaSessionPlaybackState};
use nsh_core::prelude::*;

use crate::app_icon::{ShellIconSyncPolicy, apply_icon_live};
use crate::ui::i18n::{UiLocale, apply_locale, install_translations, load_external_locale_packs};
use crate::ui::theme::{ThemePalette, active_palette_with_overrides, apply_theme_from_appearance};

/// Zero-overhead cross-thread queue waking NSH's single-threaded reactive engine directly from
/// the native Direct2D video surface pointer/wheel callbacks (0% idle CPU, sub-millisecond wakeup).
struct InteractionQueue {
    inner: Mutex<(VecDeque<VideoSurfaceInteraction>, Option<Waker>)>,
}

impl InteractionQueue {
    fn new() -> Self {
        Self {
            inner: Mutex::new((VecDeque::new(), None)),
        }
    }

    #[cfg(target_os = "windows")]
    fn push(&self, event: VideoSurfaceInteraction) {
        let waker = if let Ok(mut guard) = self.inner.lock() {
            if guard.0.len() < 128 {
                guard.0.push_back(event);
            }
            guard.1.take()
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    fn next(&self) -> impl std::future::Future<Output = VideoSurfaceInteraction> + '_ {
        std::future::poll_fn(|cx| {
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(ev) = guard.0.pop_front() {
                    return Poll::Ready(ev);
                }
                guard.1 = Some(cx.waker().clone());
            }
            Poll::Pending
        })
    }
}

fn shared_interaction_queue() -> &'static InteractionQueue {
    static QUEUE: OnceLock<InteractionQueue> = OnceLock::new();
    QUEUE.get_or_init(InteractionQueue::new)
}

/// Returns the process-wide shared [`MpvRenderEngine`] backing the native Direct2D video surface.
///
/// Uses [`MpvRenderEngine::new_lazy_shared`] so cold-start first paint never blocks on loading
/// `libmpv-2.dll`, while warming up the runtime asynchronously on a dedicated background thread.
pub(crate) fn shared_mpv_engine() -> Arc<MpvRenderEngine> {
    static ENGINE: OnceLock<Arc<MpvRenderEngine>> = OnceLock::new();
    Arc::clone(ENGINE.get_or_init(|| MpvRenderEngine::new_lazy_shared(None, None, None)))
}

/// Returns the shared Windows native-surface interaction sink waking NSH's reactive engine thread.
#[cfg(target_os = "windows")]
pub(crate) fn surface_interaction_callback() -> InteractionCallback {
    Arc::new(|event: VideoSurfaceInteraction| {
        shared_interaction_queue().push(event);
    })
}

/// Navigation route hosted inside each desktop workspace tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppRoute {
    /// Subscription feed for the active profile or folder.
    Subscriptions,
    /// Subscribed channels directory and nested folder manager.
    Channels,
    /// Trending and local discovery view.
    Explore,
    /// Global search results with filter bar.
    Search(String),
    /// Hashtag feed (`#topic`).
    Hashtag(String),
    /// Uploader channel detail view.
    Channel(ChannelId),
    /// Dedicated Watch stage for a video.
    Watch(VideoId),
    /// Ephemeral session Watch Queue (distinct from saved Playlists).
    Queue,
    /// Saved local and remote Playlists manager.
    Playlists,
    /// Remote public YouTube playlist detail view.
    RemotePlaylist(PlaylistId),
    /// Local searchable Watch History.
    History,
    /// Active offline download queue and completed offline library.
    Downloads,
    /// Offline-only filtered view of completed downloads.
    Offline,
    /// Dedicated Local Media Workspace hub for local videos, music, and audio files on disk.
    LocalMedia,
    /// 100% local Visual Year in Review (Recap) story replay view.
    Recap,
}

impl AppRoute {
    /// Returns a concise human-readable tab title for this route.
    #[must_use]
    pub(crate) fn default_title(&self) -> String {
        match self {
            Self::Subscriptions => "Subscriptions".to_owned(),
            Self::Channels => "Channels".to_owned(),
            Self::Explore => "Explore".to_owned(),
            Self::Search(q) if q.is_empty() => "Search".to_owned(),
            Self::Search(q) => format!("Search: {q}"),
            Self::Hashtag(tag) => format!("#{}", tag.trim_start_matches('#')),
            Self::Channel(id) => format!("Channel {}", id.as_str()),
            Self::Watch(id) => format!("Watch {}", id.as_str()),
            Self::Queue => "Watch Queue".to_owned(),
            Self::Playlists => "Playlists".to_owned(),
            Self::RemotePlaylist(id) => format!("Playlist {}", id.as_str()),
            Self::History => "History".to_owned(),
            Self::Downloads => "Downloads".to_owned(),
            Self::Offline => "Offline Library".to_owned(),
            Self::LocalMedia => "Local Media".to_owned(),
            Self::Recap => "Year in Review".to_owned(),
        }
    }
}

/// Active filter tab inside the Local Media Workspace hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum LocalMediaFilter {
    /// Every indexed local video, music, audio, and playlist file.
    #[default]
    All,
    /// Local video files only.
    Video,
    /// Local music files only.
    Music,
    /// Local spoken audio / podcast files only.
    Audio,
    /// Starred local favorites.
    Favorites,
    /// Recently played local items.
    Recent,
    /// Indexed folders management view.
    Folders,
}

/// Sort order inside the Local Media Workspace hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum LocalMediaSort {
    /// Recently played / modified first.
    #[default]
    Recent,
    /// Title A-Z.
    TitleAsc,
    /// Largest file size first.
    SizeDesc,
    /// Longest known duration first.
    DurationDesc,
    /// Highest local play count first.
    MostPlayed,
}

/// One desktop tab inside the 7-style power tab bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkspaceTab {
    /// Stable tab identifier.
    pub(crate) id: TabId,
    /// Current route shown in the tab.
    pub(crate) route: AppRoute,
    /// Displayed tab label.
    pub(crate) title: String,
    /// Optional tab group badge label (for example `"Study"` or `"Music"`).
    pub(crate) group: Option<String>,
    /// Pinned compact icon-only tab.
    pub(crate) pinned: bool,
    /// Whether this tab is currently playing audio.
    pub(crate) playing_audio: bool,
    /// Whether audio from this tab is muted.
    pub(crate) muted: bool,
    /// Route history stack for Back navigation.
    pub(crate) back_stack: Vec<AppRoute>,
    /// Route history stack for Forward navigation.
    pub(crate) forward_stack: Vec<AppRoute>,
}

/// Left navigation sidebar 3-click collapse cycle (`Expanded -> Rail -> Hidden -> Expanded`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SidebarMode {
    /// Full `174 px` navigation sidebar with icons, text labels, folders, and channels.
    Expanded,
    /// Compact `54 px` icon-only rail with hover tooltips on every navigation item.
    Rail,
    /// Completely hidden (`0 px`, unmounted) so Watch and Browse fill 100% width.
    Hidden,
}

/// Card vs list browse layout mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowseLayout {
    /// Responsive 16:9 card grid.
    Grid,
    /// Dense horizontal row list.
    List,
}

/// Sort order for Subscription and Explore feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedSort {
    /// Newest uploads first.
    Newest,
    /// Oldest uploads first.
    Oldest,
    /// Longest duration first.
    Longest,
    /// Shortest duration first.
    Shortest,
    /// Alphabetical title order.
    Title,
}

/// Sort options for local Playlists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaylistSort {
    /// Manual custom order.
    Custom,
    /// Most recently added first.
    DateAddedNewest,
    /// Oldest added first.
    DateAddedOldest,
    /// Title A-Z.
    TitleAsc,
    /// Title Z-A.
    TitleDesc,
    /// Shortest first.
    DurationAsc,
    /// Longest first.
    DurationDesc,
    /// Channel name A-Z.
    ChannelAsc,
}

/// Active tab inside the Watch page Context Drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchDrawerTab {
    /// Ephemeral Watch Queue and active Playlist order.
    Queue,
    /// 3-tier Chapters list.
    Chapters,
    /// Synced clickable searchable Transcript and timestamped Study Notes.
    Transcript,
    /// Live broadcast chat or archived replay feed.
    LiveChat,
    /// Related Up Next recommendations.
    UpNext,
}

/// Active anchored popover on the Watch Enhancement Bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnhancementPopover {
    /// No enhancement popover open.
    None,
    /// Audio Booster (`1x..10x` + Bass dB + Limiter) popover.
    AudioBoost,
    /// Real-time Video Filters (6 curated presets + 8 sliders + Reset) popover.
    VideoFilters,
    /// Playback speed fine-stepper, slider (`0.07x..=16.0x`), and quick presets popover.
    SpeedControl,
    /// Resolution and stream format picker popover.
    QualityPicker,
    /// Audio track language & output device selector popover.
    AudioTrackPicker,
    /// Subtitle/CC language, font scale, and external `.vtt`/`.srt` loader popover.
    SubtitlePicker,
    /// Precision A-B loop controls (Set A, Set B, Clear, finite repeats) popover.
    AbLoopControls,
    /// Clean URL share, timestamp toggle, QR SVG code, and Open-in-Browser popover.
    ShareAndQr,
    /// Opt-in SponsorBlock segment submission popover.
    SponsorSubmit,
    /// Per-channel playback speed, SponsorBlock whitelist, and filter override popover.
    ChannelOverrides,
}

/// Active tab inside the Explore discovery view (`Trending` or `Popular`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExploreTab {
    /// Regional trending discovery feed.
    Trending,
    /// Popular discovery feed (from configured proxy instance or trending fallback).
    Popular,
}

/// Active comments sort order on the Watch page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentsSort {
    /// Top community-ranked comments first.
    Top,
    /// Most recent comments first.
    Newest,
}

/// Flattened nested folder row preserving tree depth for indented sidebar and folder UIs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderTreeRow {
    /// Underlying subscription folder record.
    pub(crate) folder: SubscriptionFolder,
    /// Nesting depth (`0` for root folders).
    pub(crate) depth: usize,
}

/// Active interactive SponsorBlock skip prompt displayed when a category uses `PromptToSkip`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SponsorPromptState {
    /// SponsorBlock segment UUID.
    pub(crate) uuid: String,
    /// Segment category.
    pub(crate) category: SponsorCategory,
    /// Target timestamp jumped to when the user accepts the prompt.
    pub(crate) target_secs: f64,
}

/// Live countdown banner shown before automatically advancing to the next queued/related video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AutoplayNextCountdown {
    /// Video scheduled to play next when the countdown finishes.
    pub(crate) next_video: VideoSummary,
    /// Remaining whole seconds until auto-advance.
    pub(crate) seconds_remaining: u32,
}

/// Live transfer speed and ETA snapshot for an active offline download job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct DownloadLiveTelemetry {
    /// Rolling transfer speed in bytes per second.
    pub(crate) bytes_per_sec: u64,
    /// Estimated remaining duration in seconds, if known.
    pub(crate) eta_secs: Option<u64>,
}

/// Undo record capturing the most recently removed local playlist entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemovedPlaylistItemUndo {
    /// Playlist from which `entry` was removed.
    pub(crate) playlist_id: PlaylistId,
    /// Removed playlist entry snapshot.
    pub(crate) entry: PlaylistEntry,
}

/// Active mode for the Combine / Merge Playlist modal overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlaylistMergeSource {
    /// Merge a remote YouTube playlist (fetched on demand if `entries` is `None`) into a chosen
    /// saved local playlist, or save it as a new local playlist.
    Remote {
        /// Remote playlist summary metadata.
        summary: PlaylistSummary,
        /// Already-loaded entries if opened from `RemotePlaylist` view.
        entries: Option<Vec<PlaylistEntry>>,
    },
    /// Combine another saved playlist or a pasted YouTube playlist URL/ID into `target_id`.
    IntoTarget {
        /// Destination local playlist identifier.
        target_id: PlaylistId,
        /// Destination local playlist display title.
        target_title: String,
    },
}

/// Calculated total and remaining duration statistics for a playlist or watch queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PlaylistDurationStats {
    /// Total duration of all timed items in seconds.
    pub(crate) total_secs: u64,
    /// Remaining unwatched duration in seconds (accounting for per-video watch progress).
    pub(crate) remaining_secs: u64,
    /// Already watched duration in seconds across the collection.
    pub(crate) watched_secs: u64,
    /// Number of entries with known durations.
    pub(crate) known_count: usize,
    /// Total number of entries inspected.
    pub(crate) total_count: usize,
}

impl PlaylistDurationStats {
    /// Computes time in seconds required to finish `secs` at playback speed `speed`.
    #[must_use]
    pub(crate) fn time_at_speed(secs: u64, speed: f32) -> u64 {
        let clamped = f64::from(speed.clamp(0.25, 4.0));
        ((secs as f64) / clamped).round().max(0.0) as u64
    }
}

/// Formats a playlist or queue duration in seconds into compact human-readable form
/// (for example `"4h 32m"`, `"42m 15s"`, or `"1d 3h 15m"`).
#[must_use]
pub(crate) fn format_playlist_total_time(total_secs: u64) -> String {
    if total_secs == 0 {
        return "0m".to_owned();
    }
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins:02}m")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}

/// Extended Channel page tab selector covering Home, Videos, Shorts, Live, Playlists, Posts,
/// Releases, Podcasts, and About metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelExtraTab {
    /// Featured Home shelves (videos, shorts, and featured playlists).
    Home,
    /// Standard channel uploads.
    Videos,
    /// Channel Shorts.
    Shorts,
    /// Channel live streams & replays.
    Live,
    /// Public playlists created by this channel.
    Playlists,
    /// Community posts & polls.
    Posts,
    /// Music/album releases.
    Releases,
    /// Podcast collections.
    Podcasts,
    /// Extended channel About stats & external links.
    About,
}

/// Target library domain for multi-format file import/export operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DataExportKind {
    /// Subscriptions & folders (`OPML`, `NDJSON`, `Takeout CSV/JSON`, `Mobile JSON`, `Portable JSON`).
    Subscriptions,
    /// Local playlists (`Portable JSON`, `NDJSON`, `Takeout CSV`).
    Playlists,
    /// Watch History (`Portable JSON`, `NDJSON`, `Takeout JSON`).
    History,
    /// Search History (`Portable JSON`).
    SearchHistory,
}

/// All 11 categories in the standalone resizable Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SettingsCategory {
    /// General, startup, locale, and tab behavior.
    General,
    /// Themes, 6-variant v4 App Icon Picker, 7 tab styles, caption buttons, icon scale.
    Appearance,
    /// Playback engine (`libmpv` Direct2D / external), enhancements, quality, speed, loudness.
    Player,
    /// SponsorBlock, DeArrow, and opt-in Return Dislike.
    Enrichment,
    /// Granular 36+ Distraction-Free toggles and keyword/channel hiding.
    DistractionFree,
    /// Watch history, search history, clear data, and network privacy posture.
    Privacy,
    /// Argon2id passphrase-protected Parental Controls.
    Parental,
    /// Native Rust SOCKS5h/Tor and HTTP(S) proxy configuration.
    Proxy,
    /// Extraction router (`rustypipe`, conditional RSS, sidecar, self-hosted proxy).
    Extraction,
    /// Ed25519-signed optional runtime packs (`libmpv`, `yt-dlp`/`ffmpeg`, transcription, fonts).
    Packs,
    /// Local backup export/import, encrypted CRDT sync, keyboard shortcuts, and About diagnostics.
    DataAndAbout,
}

impl SettingsCategory {
    /// All 11 settings categories in sidebar navigation order.
    pub(crate) const ALL: [Self; 11] = [
        Self::General,
        Self::Appearance,
        Self::Player,
        Self::Enrichment,
        Self::DistractionFree,
        Self::Privacy,
        Self::Parental,
        Self::Proxy,
        Self::Extraction,
        Self::Packs,
        Self::DataAndAbout,
    ];
}

/// Toast rendered over the Watch stage when SponsorBlock auto-skips or prompts a segment.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SkippedSegmentToast {
    /// Segment category label.
    pub(crate) category: SponsorCategory,
    /// Timestamp to jump back to if the user presses Unskip.
    pub(crate) restore_secs: f64,
    /// End timestamp that was skipped to.
    pub(crate) skipped_to_secs: f64,
}

/// Timestamped personal study note bound to a video (persisted in SQLite v3 `study_notes`).
pub(crate) type StudyNote = StudyNoteRecord;

/// Live broadcast chat or archived VOD replay message displayed in the Watch drawer.
pub(crate) type LiveChatMessage = LiveChatEntry;

/// Observable runtime pack row shown in Settings -> Runtime Packs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackCardState {
    /// Pack identifier.
    pub(crate) id: PackId,
    /// Pack kind.
    pub(crate) kind: PackKind,
    /// Human-readable display title.
    pub(crate) title: String,
    /// Concise capability description.
    pub(crate) description: String,
    /// Installed version if verified on disk.
    pub(crate) installed_version: Option<String>,
    /// Discovered binary location (managed pack or system PATH), if any.
    pub(crate) discovered_path: Option<String>,
}

/// Central `Copy` reactive store provided via NSH context to every shell and view component.
#[derive(Clone, Copy)]
pub(crate) struct AppStore {
    pub(crate) is_in_memory: bool,
    pub(crate) root_owner: Owner,
    pub(crate) db: Stored<Rc<RefCell<Option<Store>>>>,
    pub(crate) packs_dir: Stored<PathBuf>,
    pub(crate) pack_manager: Stored<Rc<PackManager>>,
    pub(crate) extraction: Stored<Rc<RefCell<Option<Arc<ExtractionRouter>>>>>,
    pub(crate) enrichment: Stored<Rc<RefCell<Arc<EnrichmentHub>>>>,
    pub(crate) download_manager: Stored<Rc<RefCell<Option<DownloadManager>>>>,
    pub(crate) sleep_inhibitor: Stored<Rc<SleepInhibitor>>,
    pub(crate) sponsor_tracker: Stored<Rc<RefCell<SponsorPlaybackTracker>>>,
    pub(crate) shortcut_registry: Stored<Rc<RefCell<ShortcutRegistry>>>,
    pub(crate) watch_queue_model: Stored<Rc<RefCell<WatchQueue>>>,
    pub(crate) sync_coordinator: Stored<Rc<RefCell<SyncCoordinator>>>,
    pub(crate) mpv_engine: Stored<Option<Arc<MpvRenderEngine>>>,
    pub(crate) main_window: Stored<Rc<RefCell<Option<WindowRef>>>>,
    windowed_mode: Signal<WindowMode>,
    pre_fullscreen_viewing_mode: Signal<ViewingMode>,
    telemetry_gen: Signal<u64>,
    settings_persist_gen: Signal<u64>,
    seek_lock_until_ms: Signal<u64>,
    seek_lock_target_secs: Signal<f64>,
    hover_prefetch_gen: Signal<u64>,
    pub(crate) suggestions_gen: Signal<u64>,
    pub(crate) autoplay_countdown_gen: Signal<u64>,
    pub(crate) sponsor_muted_active: Signal<bool>,
    pub(crate) next_seq: Signal<u64>,
    pub(crate) search_gen: Signal<u64>,
    pub(crate) watch_gen: Signal<u64>,
    pub(crate) channel_gen: Signal<u64>,
    pub(crate) channel_tab_gen: Signal<u64>,
    pub(crate) last_history_saved_secs: Signal<u64>,

    /// Handle bound to the primary Watch scroll view for Scroll-Activated Sticky Mini-Player.
    pub(crate) watch_scroll_ref: ElementRef,
    /// Handle bound to the Zone 2 omnibar text input for `Ctrl+L` / `/` focus.
    pub(crate) omnibar_input_ref: ElementRef,

    /// Persisted user configuration.
    pub(crate) settings: Signal<AppSettings>,
    /// Active UI locale (`English` or `Arabic`, driving live LTR/RTL).
    pub(crate) locale: Signal<UiLocale>,
    /// Resolved OKLCH theme palette matching `settings.appearance.theme_family` + custom overrides.
    pub(crate) palette: Signal<ThemePalette>,
    /// Whether live icon switching also updates OS Start Menu / Desktop / Taskbar shortcuts.
    pub(crate) sync_shell_shortcuts: Signal<bool>,
    /// Whether a native `libmpv` dynamic library was loaded and initialized.
    pub(crate) libmpv_available: Signal<bool>,
    /// Diagnostic reason when `libmpv` could not be loaded at startup.
    pub(crate) libmpv_init_error: Signal<Option<String>>,

    /// Left navigation rail state.
    pub(crate) sidebar_mode: Signal<SidebarMode>,
    /// Live resizable expanded width of the left navigation sidebar in logical pixels (`148..=360`).
    pub(crate) sidebar_width_px: Signal<f32>,
    /// Quick Focus Mode override hiding recommendations, comments, and live chat.
    pub(crate) focus_mode: Signal<bool>,

    /// Configured local workspace profiles (`All Channels` first).
    pub(crate) profiles: Signal<Vec<Profile>>,
    /// Active profile identifier.
    pub(crate) active_profile_id: Signal<ProfileId>,
    /// Nested subscription folders in local storage.
    pub(crate) folders: Signal<Vec<SubscriptionFolder>>,
    /// Subscribed channels.
    pub(crate) subscriptions: Signal<Vec<Subscription>>,
    /// Multi-folder memberships per channel in the active profile (`channel_id -> Vec<FolderId>`).
    pub(crate) channel_folder_memberships: Signal<HashMap<String, Vec<FolderId>>>,
    /// Per-channel overrides (`channel_id -> ChannelFilterOverride`).
    pub(crate) channel_overrides: Signal<HashMap<String, ChannelFilterOverride>>,
    /// Optional active folder filter inside Subscriptions view.
    pub(crate) selected_folder_id: Signal<Option<FolderId>>,

    /// Open desktop workspace tabs.
    pub(crate) tabs: Signal<Vec<WorkspaceTab>>,
    /// Active tab identifier.
    pub(crate) active_tab_id: Signal<TabId>,
    /// Stack of recently closed tabs for `Ctrl+Shift+T` restore.
    pub(crate) closed_tabs: Signal<Vec<WorkspaceTab>>,

    /// Zone 2 Omnibar input text.
    pub(crate) omnibar_text: Signal<String>,
    /// Live opt-in autocomplete search suggestions.
    pub(crate) search_suggestions: Signal<Vec<String>>,
    /// Whether the autocomplete suggestion dropdown is currently visible.
    pub(crate) search_suggestions_open: Signal<bool>,
    /// Structured search filters.
    pub(crate) search_filters: Signal<SearchFilters>,
    /// Whether the search filter strip is expanded.
    pub(crate) search_filters_open: Signal<bool>,
    /// Latest global search results.
    pub(crate) search_results: Signal<SearchResults>,
    /// True while an async live search request is in flight.
    pub(crate) is_searching: Signal<bool>,
    /// True while loading the next search continuation page.
    pub(crate) search_loading_more: Signal<bool>,
    /// Last search network/backend error, if any.
    pub(crate) search_error: Signal<Option<String>>,
    /// Recorded local search queries.
    pub(crate) search_history: Signal<Vec<SearchHistoryEntry>>,
    /// Saved search presets persisted in SQLite v3.
    pub(crate) saved_searches: Signal<Vec<SavedSearch>>,

    /// Active Browse feed category tab (`Videos`/`Shorts`/`Live`/`Posts`).
    pub(crate) browse_feed_tab: Signal<FeedKind>,
    /// Grid vs List presentation in Browse views.
    pub(crate) browse_layout: Signal<BrowseLayout>,
    /// Feed sorting mode.
    pub(crate) browse_sort: Signal<FeedSort>,
    /// Cached subscription feed entries for the active workspace.
    pub(crate) feed_items: Signal<Vec<FeedItem>>,
    /// Channels that failed during the most recent RSS refresh (for one-click retry).
    pub(crate) feed_failed_channels: Signal<Vec<String>>,
    /// Cached DeArrow card branding keyed by `video_id` for browse & search cards.
    pub(crate) dearrow_card_cache: Signal<HashMap<String, DeArrowBranding>>,
    /// Active Explore sub-tab (`Trending` vs `Popular`).
    pub(crate) explore_tab: Signal<ExploreTab>,
    /// Active Explore discovery category (`All`, `Music`, `Gaming`, `News`, `Sports`, `Education`).
    pub(crate) explore_category: Signal<ExploreCategory>,
    /// Monotonic generation guard preventing stale Explore responses from overwriting newer tab/category switches.
    explore_generation: Signal<u64>,
    /// Live Explore / Trending / Popular discovery videos.
    pub(crate) explore_items: Signal<Vec<VideoSummary>>,
    /// True while Explore videos are loading.
    pub(crate) explore_loading: Signal<bool>,
    /// Last Explore error message, if any.
    pub(crate) explore_error: Signal<Option<String>>,
    /// Active hashtag currently displayed in `AppRoute::Hashtag`.
    pub(crate) active_hashtag: Signal<String>,
    /// Videos fetched for `active_hashtag`.
    pub(crate) hashtag_videos: Signal<Vec<VideoSummary>>,
    /// True while hashtag videos are loading.
    pub(crate) hashtag_loading: Signal<bool>,
    /// Active channel page details when viewing `AppRoute::Channel`.
    pub(crate) active_channel: Signal<Option<ChannelDetails>>,
    /// Videos fetched for the active channel view.
    pub(crate) channel_feed_items: Signal<Vec<FeedItem>>,
    /// True while active channel details/feed are loading.
    pub(crate) channel_loading: Signal<bool>,
    /// Active channel sub-tab (legacy `FeedKind`).
    pub(crate) channel_tab: Signal<FeedKind>,
    /// Active extended channel tab (`Home`/`Videos`/`Shorts`/`Live`/`Playlists`/`Posts`/`Releases`/`Podcasts`/`About`).
    pub(crate) channel_extra_tab: Signal<ChannelExtraTab>,
    /// Featured videos & shorts shown on the channel's Home tab.
    pub(crate) channel_home_videos: Signal<Vec<VideoSummary>>,
    /// Featured playlists shown on the channel's Home tab.
    pub(crate) channel_home_playlists: Signal<Vec<PlaylistSummary>>,
    /// Next continuation token for the active `Videos`/`Shorts`/`Live` channel tab.
    pub(crate) channel_continuation: Signal<Option<String>>,
    /// Public playlists fetched for the active channel.
    pub(crate) channel_playlists: Signal<Vec<PlaylistSummary>>,
    /// Next continuation token for channel `Playlists`.
    pub(crate) channel_playlists_continuation: Signal<Option<String>>,
    /// Community posts fetched for the active channel.
    pub(crate) channel_posts: Signal<Vec<CommunityPost>>,
    /// Next continuation token for channel `Posts`.
    pub(crate) channel_posts_continuation: Signal<Option<String>>,
    /// Album/single releases fetched for the active channel.
    pub(crate) channel_releases: Signal<Vec<PlaylistSummary>>,
    /// Next continuation token for channel `Releases`.
    pub(crate) channel_releases_continuation: Signal<Option<String>>,
    /// Podcast collections fetched for the active channel.
    pub(crate) channel_podcasts: Signal<Vec<PlaylistSummary>>,
    /// Next continuation token for channel `Podcasts`.
    pub(crate) channel_podcasts_continuation: Signal<Option<String>>,
    /// True while appending the next continuation page on the active channel tab.
    pub(crate) channel_loading_more: Signal<bool>,
    /// True while streaming all remaining continuation pages for the active channel tab.
    pub(crate) channel_loading_all: Signal<bool>,
    /// Extended channel About metadata (joined date, country, views, links).
    pub(crate) channel_about: Signal<Option<ChannelAboutDetails>>,
    /// In-channel filter text.
    pub(crate) channel_search: Signal<String>,
    /// Remote in-channel search results from `ExtractionRouter::search_channel`.
    pub(crate) channel_search_results: Signal<Vec<VideoSummary>>,
    /// True while remote in-channel search is running.
    pub(crate) channel_search_loading: Signal<bool>,
    /// Transient feed refresh or extraction banner text.
    pub(crate) feed_status_message: Signal<Option<String>>,

    /// Currently loaded video on the Watch stage.
    pub(crate) watch_video: Signal<Option<VideoDetails>>,
    /// Resolved playable stream manifest for the active video.
    pub(crate) watch_manifest: Signal<Option<StreamManifest>>,
    /// True while resolving streams for the active video.
    pub(crate) watch_loading: Signal<bool>,
    /// Stream resolution or playback error message, if any.
    pub(crate) watch_error: Signal<Option<String>>,
    /// Active player transport mode (`libmpv Direct2D`, `offline`, `external`, `idle`).
    pub(crate) watch_transport_mode: Signal<String>,
    /// Active `libmpv` audio track identifier (`"auto"`, numeric id, or `"no"`).
    pub(crate) active_audio_track_id: Signal<String>,
    /// Active subtitle language code (`None` = disabled).
    pub(crate) active_caption_lang: Signal<Option<String>>,
    /// Active secondary subtitle language code for Dual Subtitles (`None` = disabled).
    pub(crate) active_secondary_caption_lang: Signal<Option<String>>,
    /// Active source media platform for the currently loaded Watch item.
    pub(crate) active_media_platform: Signal<MediaPlatformKind>,
    /// Active local filesystem path when playing a local file or offline archive.
    pub(crate) active_local_media_path: Signal<Option<PathBuf>>,
    /// Active SQLite `local_media_items.id` when playing an indexed local library item.
    pub(crate) active_local_media_id: Signal<Option<String>>,
    /// Enumerated OS audio output devices `(id, label)` from `libmpv`.
    pub(crate) audio_output_devices: Signal<Vec<(String, String)>>,
    /// Most-replayed seekbar intensity buckets for the active video.
    pub(crate) watch_heatmap: Signal<Vec<HeatmapBucket>>,
    /// Active seekbar hover-preview storyboard sprite-sheet calculator.
    pub(crate) watch_storyboard: Signal<Option<StoryboardCalculator>>,
    /// Low-frequency discrete playback snapshot (`state`, `engine`, `volume`, `rate`, `quality`, `ab_loop`).
    pub(crate) playback: Signal<PlaybackSnapshot>,
    /// High-frequency current playback timestamp in seconds (updated on 200ms ticks without notifying `playback`).
    pub(crate) playback_pos_secs: Signal<f64>,
    /// High-frequency buffered horizon in seconds (updated on 200ms ticks without notifying `playback`).
    pub(crate) playback_buffered_secs: Signal<f64>,
    /// Known media duration in seconds (separated from `playback` to isolate scrubbar updates).
    pub(crate) playback_duration_secs: Signal<Option<f64>>,
    /// Live codec, hardware decode, FPS, and buffer telemetry for Stats for Nerds.
    pub(crate) native_telemetry: Signal<NativePlaybackTelemetry>,
    /// Whether the translucent bottom HUD is currently visible in true OS Fullscreen mode.
    pub(crate) fullscreen_hud_visible: Signal<bool>,
    fullscreen_hud_seq: Signal<u64>,
    /// Current Watch layout mode (`Standard`, `Theatre`, `FullWindow`, `Fullscreen`, etc.).
    pub(crate) viewing_mode: Signal<ViewingMode>,
    /// Audio-only mode toggle.
    pub(crate) audio_only: Signal<bool>,
    /// Whole-video continuous repeat loop toggle.
    pub(crate) watch_looping: Signal<bool>,
    /// Optional finite A-B loop repeat count (`None` = repeat indefinitely).
    pub(crate) watch_ab_repeats: Signal<Option<u32>>,
    /// Captions visibility toggle.
    pub(crate) captions_enabled: Signal<bool>,
    /// Technical Stats for Nerds HUD overlay toggle.
    pub(crate) stats_for_nerds: Signal<bool>,
    /// Toggle between DeArrow crowd-sourced title and creator original title.
    pub(crate) show_original_title: Signal<bool>,
    /// Active video's SponsorBlock segments.
    pub(crate) sponsor_segments: Signal<Vec<SponsorSegment>>,
    /// Active SponsorBlock skip/unskip toast.
    pub(crate) skipped_toast: Signal<Option<SkippedSegmentToast>>,
    /// Active SponsorBlock interactive skip prompt (`PromptToSkip` rule).
    pub(crate) sponsor_prompt: Signal<Option<SponsorPromptState>>,
    /// SponsorBlock point-of-interest highlight timestamp, if published for this video.
    pub(crate) sponsor_highlight_secs: Signal<Option<f64>>,
    /// Draft category for opt-in SponsorBlock segment submission.
    pub(crate) sponsor_submit_category: Signal<SponsorCategory>,
    /// Draft start time (seconds) for SponsorBlock segment submission.
    pub(crate) sponsor_submit_start: Signal<String>,
    /// Draft end time (seconds) for SponsorBlock segment submission.
    pub(crate) sponsor_submit_end: Signal<String>,
    /// Status feedback for opt-in SponsorBlock submit/vote calls.
    pub(crate) sponsor_submit_status: Signal<Option<String>>,
    /// Active Autoplay Next countdown state when a video reaches EOF.
    pub(crate) autoplay_next_countdown: Signal<Option<AutoplayNextCountdown>>,
    /// Recently played videos stack enabling Previous Video (`Shift+P`).
    pub(crate) watch_history_stack: Signal<Vec<VideoSummary>>,
    /// Active video's DeArrow replacement metadata.
    pub(crate) dearrow: Signal<Option<DeArrowBranding>>,
    /// Active video's opt-in dislike stats.
    pub(crate) dislike_stats: Signal<Option<DislikeStats>>,
    /// Active video's synced transcript cues.
    pub(crate) transcript_cues: Signal<Vec<TranscriptCue>>,
    /// Filter text for interactive transcript search.
    pub(crate) transcript_search: Signal<String>,
    /// Draft text for adding a timestamped study note.
    pub(crate) study_note_draft: Signal<String>,
    /// Saved timestamped study notes (persisted in SQLite v3).
    pub(crate) study_notes: Signal<Vec<StudyNote>>,
    /// Status feedback after exporting Study Notes to Markdown.
    pub(crate) notes_export_status: Signal<Option<String>>,
    /// Active video's comments.
    pub(crate) comments: Signal<Vec<Comment>>,
    /// Continuation token for loading more comments.
    pub(crate) comments_continuation: Signal<Option<String>>,
    /// True while loading the next comments page.
    pub(crate) comments_loading_more: Signal<bool>,
    /// Selected comments sort mode (`Top` vs `Newest`).
    pub(crate) comments_sort: Signal<CommentsSort>,
    /// Loaded nested replies keyed by parent `comment.id`.
    pub(crate) comment_replies: Signal<HashMap<String, Vec<Comment>>>,
    /// Filter text for comment search.
    pub(crate) comment_search: Signal<String>,
    /// Live chat or archived replay messages.
    pub(crate) live_chat: Signal<Vec<LiveChatMessage>>,
    /// Continuation token for loading more live chat messages.
    pub(crate) live_chat_continuation: Signal<Option<String>>,
    /// Active live chat fetch mode (`Live` vs `Replay`).
    pub(crate) live_chat_mode: Signal<LiveChatMode>,
    /// True while fetching live chat messages.
    pub(crate) live_chat_loading: Signal<bool>,
    /// Whether the Share popover includes the current `?t=<secs>` playback offset.
    pub(crate) share_include_timestamp: Signal<bool>,
    /// Pure-Rust generated SVG `data:image/svg+xml;base64,...` QR code for the Share URL.
    pub(crate) share_qr_data_uri: Signal<Option<String>>,
    /// Whether the right Watch Context Drawer is visible.
    pub(crate) context_drawer_open: Signal<bool>,
    /// Current width of the right Watch Context Drawer in logical pixels (`220..=640 px`).
    pub(crate) context_drawer_width_px: Signal<f32>,
    /// Active Watch Context Drawer tab.
    pub(crate) context_drawer_tab: Signal<WatchDrawerTab>,
    /// Whether the full video description is expanded.
    pub(crate) description_expanded: Signal<bool>,
    /// Active anchored popover on the Watch Enhancement Bar.
    pub(crate) active_enhancement_popover: Signal<EnhancementPopover>,
    /// True when the Watch scroll container has scrolled past the video stage.
    pub(crate) watch_scrolled_past_stage: Signal<bool>,
    /// Transient top-center OSD pill text for Mouse-Wheel / Enhancement feedback.
    pub(crate) watch_osd_text: Signal<Option<String>>,
    watch_osd_seq: Signal<u64>,

    /// Ephemeral Watch Queue (separate from saved Playlists).
    pub(crate) watch_queue: Signal<Vec<VideoSummary>>,
    /// Queue shuffle flag.
    pub(crate) queue_shuffle: Signal<bool>,
    /// Queue loop flag.
    pub(crate) queue_loop: Signal<bool>,
    /// Saved local Playlists.
    pub(crate) playlists: Signal<Vec<PlaylistSummary>>,
    /// Ordered entries per playlist id.
    pub(crate) playlist_entries: Signal<HashMap<String, Vec<PlaylistEntry>>>,
    /// Selected playlist in Playlists view.
    pub(crate) active_playlist_id: Signal<Option<PlaylistId>>,
    /// Active playlist sort order.
    pub(crate) playlist_sort: Signal<PlaylistSort>,
    /// Remote playlist header when viewing `AppRoute::RemotePlaylist`.
    pub(crate) remote_playlist_summary: Signal<Option<PlaylistSummary>>,
    /// Remote playlist ordered entries.
    pub(crate) remote_playlist_entries: Signal<Vec<PlaylistEntry>>,
    /// True while fetching a remote playlist.
    pub(crate) remote_playlist_loading: Signal<bool>,
    /// Optional continuation token for large remote playlists / podcasts.
    pub(crate) remote_playlist_continuation: Signal<Option<String>>,
    /// True while loading additional remote playlist entries.
    pub(crate) remote_playlist_loading_more: Signal<bool>,
    /// Grid vs List layout for Saved Playlists and Remote Public Playlist collections.
    pub(crate) playlist_view_layout: Signal<BrowseLayout>,
    /// Most recently removed playlist item available for one-click Undo.
    pub(crate) removed_playlist_undo: Signal<Option<RemovedPlaylistItemUndo>>,
    /// Video currently open in the Add-to-Playlist picker modal.
    pub(crate) playlist_picker_video: Signal<Option<VideoSummary>>,
    /// Active Combine / Merge Playlist modal state (`None` when closed).
    pub(crate) playlist_merge_source: Signal<Option<PlaylistMergeSource>>,
    /// Draft YouTube playlist URL or ID pasted inside the Combine Playlist modal.
    pub(crate) playlist_merge_url_draft: Signal<String>,
    /// True while fetching a remote playlist to save or combine.
    pub(crate) playlist_merge_busy: Signal<bool>,
    /// Selected playback speed multiplier for live playlist completion-time calculation.
    pub(crate) playlist_duration_speed: Signal<f32>,
    /// Draft name when creating a new playlist.
    pub(crate) new_playlist_name: Signal<String>,
    /// Draft name when creating a new profile.
    pub(crate) new_profile_name: Signal<String>,
    /// Selected workspace mode (`Online` vs `LocalMedia`) when creating a new workspace profile.
    pub(crate) new_profile_kind: Signal<WorkspaceKind>,
    /// Indexed folders in the dedicated Local Media workspace.
    pub(crate) local_media_folders: Signal<Vec<LocalMediaFolder>>,
    /// Indexed local video, music, and audio files in the Local Media workspace.
    pub(crate) local_media_items: Signal<Vec<LocalMediaItem>>,
    /// Active category tab inside the Local Media hub.
    pub(crate) local_media_filter: Signal<LocalMediaFilter>,
    /// Live search query inside the Local Media hub.
    pub(crate) local_media_search: Signal<String>,
    /// Sort order inside the Local Media hub.
    pub(crate) local_media_sort: Signal<LocalMediaSort>,
    /// Grid vs List layout inside the Local Media hub.
    pub(crate) local_media_layout: Signal<BrowseLayout>,
    /// True while recursively scanning local media folders on a background worker.
    pub(crate) local_media_scanning: Signal<bool>,
    /// True while FFmpeg is exporting a lossless A-B clip or audio snippet.
    pub(crate) clip_export_busy: Signal<bool>,
    /// Last A-B clip export status message.
    pub(crate) clip_export_status: Signal<Option<String>>,
    /// Discovered optional offline Whisper CLI & GGML models status.
    pub(crate) whisper_status: Signal<Option<WhisperStatus>>,
    /// True while offline Whisper transcription is generating subtitles.
    pub(crate) whisper_busy: Signal<bool>,
    /// Selected Whisper GGML model tier for offline subtitle generation.
    pub(crate) whisper_model_tier: Signal<WhisperModelTier>,
    /// Selected period for the Visual Year in Review (Recap).
    pub(crate) recap_period: Signal<RecapPeriod>,
    /// Available calendar years present in local history/sessions.
    pub(crate) recap_available_years: Signal<Vec<i32>>,
    /// Computed 100% local Year in Review summary snapshot.
    pub(crate) recap_summary: Signal<YearRecapSummary>,
    /// Active story slide index (`0..8`) in Visual Year in Review.
    pub(crate) recap_slide_index: Signal<usize>,
    /// Whether Visual Year in Review automatically advances slides.
    pub(crate) recap_auto_play: Signal<bool>,
    /// Monotonic generation token cancelling superseded Recap auto-advance timers.
    pub(crate) recap_tick_gen: Signal<u64>,
    /// Monotonic revision counter bumped when external drop-in locale packs are imported/reloaded.
    pub(crate) locale_catalog_rev: Signal<u64>,
    /// Draft name when creating a new folder.
    pub(crate) new_folder_name: Signal<String>,
    /// Watch history entries.
    pub(crate) history: Signal<Vec<HistoryEntry>>,
    /// Local-only aggregated Watch History statistics from SQLite.
    pub(crate) history_stats: Signal<WatchHistoryStats>,
    /// History search filter text.
    pub(crate) history_search: Signal<String>,
    /// History case-sensitive search flag.
    pub(crate) history_case_sensitive: Signal<bool>,
    /// Offline download records.
    pub(crate) downloads: Signal<Vec<DownloadRecord>>,
    /// Live bytes/sec and ETA telemetry per `download_id`.
    pub(crate) download_telemetry: Signal<HashMap<String, DownloadLiveTelemetry>>,

    /// Runtime pack status cards.
    pub(crate) packs: Signal<Vec<PackCardState>>,
    /// Status feedback during pack installation or uninstall.
    pub(crate) pack_install_status: Signal<Option<String>>,
    /// Encrypted CRDT sync config.
    pub(crate) sync_config: Signal<SyncConfig>,
    /// Encrypted CRDT sync observable status.
    pub(crate) sync_status: Signal<SyncStatus>,
    /// In-memory ECSP v1 encryption passphrase draft (never persisted to disk).
    pub(crate) sync_passphrase_draft: Signal<String>,
    /// In-memory WebDAV password draft (never persisted to disk).
    pub(crate) sync_webdav_password_draft: Signal<String>,
    /// Last encrypted sync result message.
    pub(crate) sync_message: Signal<Option<String>>,
    /// True while a background sync push/pull is running.
    pub(crate) sync_in_progress: Signal<bool>,
    /// Last exported JSON/status preview message.
    pub(crate) export_status: Signal<Option<String>>,

    /// Whether an Argon2id parental passphrase is stored in SQLite `parental_lock`.
    pub(crate) parental_has_passphrase: Signal<bool>,
    /// Active lockout cooldown remaining seconds after repeated invalid unlock attempts.
    pub(crate) parental_cooldown_secs: Signal<u64>,
    /// Whether Parental Controls are unlocked for this session.
    pub(crate) parental_unlocked: Signal<bool>,
    /// Parental passphrase input draft.
    pub(crate) parental_passphrase_draft: Signal<String>,
    /// Feedback message for Parental Lock verification.
    pub(crate) parental_status: Signal<Option<String>>,

    /// Last outbound proxy / Tor test result message.
    pub(crate) proxy_test_status: Signal<Option<String>>,
    /// True while an async proxy connectivity test is running.
    pub(crate) proxy_testing: Signal<bool>,
    /// Latency health results for configured self-hosted Invidious / Piped instances.
    pub(crate) proxy_instance_health: Signal<Vec<InstanceHealth>>,
    /// Opt-in GitHub release update check status text.
    pub(crate) update_status: Signal<Option<String>>,
    /// True while checking for updates.
    pub(crate) update_checking: Signal<bool>,
    /// Canonical release URL when an update is available.
    pub(crate) latest_release_url: Signal<Option<String>>,

    /// Centered `Ctrl+K` Command Palette visibility.
    pub(crate) command_palette_open: Signal<bool>,
    /// `Shift+?` Keyboard Shortcuts & Vim cheat-sheet modal visibility.
    pub(crate) shortcuts_modal_open: Signal<bool>,
    /// Detected shortcut binding conflicts from `ShortcutRegistry`.
    pub(crate) shortcut_conflicts: Signal<Vec<ShortcutConflict>>,
    /// Optional startup workspace profile picker modal visibility.
    pub(crate) startup_profile_picker_open: Signal<bool>,
    /// Title bar Tab List `[v]` popover visibility.
    pub(crate) tab_list_open: Signal<bool>,
    /// Title bar Workspace/Profile switcher popover visibility.
    pub(crate) profile_menu_open: Signal<bool>,
    /// Docked bottom-trailing Mini-Player visibility.
    pub(crate) mini_player_open: Signal<bool>,
    /// Detached floating aspect-locked `16:9` PiP window visibility.
    pub(crate) pip_window_open: Signal<bool>,
    /// Standalone resizable Settings window visibility.
    pub(crate) settings_window_open: Signal<bool>,
    /// Selected Settings category.
    pub(crate) settings_category: Signal<SettingsCategory>,
    /// Live search query filtering Settings entries.
    pub(crate) settings_search: Signal<String>,
    /// Optional Vim navigation preset (`h`/`j`/`k`/`l`, `g g`, `/`).
    pub(crate) vim_shortcuts_enabled: Signal<bool>,
    /// Non-intrusive global status notification text.
    pub(crate) status_toast: Signal<Option<String>>,
    status_toast_gen: Signal<u64>,
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn monotonic_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let elapsed = ORIGIN.get_or_init(Instant::now).elapsed();
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

fn build_fts_match_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    for token in raw.split_whitespace() {
        let cleaned: String = token
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if cleaned.len() >= 2 {
            terms.push(format!("\"{cleaned}\"*"));
        }
    }
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

fn open_app_store(in_memory: bool) -> (Option<Store>, PathBuf) {
    if !in_memory && let Some(root) = data_dir() {
        let db_path = root.join("library.db");
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(store) = Store::open(&db_path) {
            return (Some(store), root.join("packs"));
        }
    }
    let fallback_packs = std::env::temp_dir().join("ecclesia-tube-packs");
    let store = match Store::open_in_memory() {
        Ok(s) => Some(s),
        Err(err) => {
            log::error!("failed to initialize in-memory sqlite store: {err}");
            None
        }
    };
    (store, fallback_packs)
}

pub(crate) fn landing_page_to_route(page: LandingPage) -> AppRoute {
    match page {
        LandingPage::Subscriptions => AppRoute::Subscriptions,
        LandingPage::SubscribedChannels => AppRoute::Channels,
        LandingPage::Playlists => AppRoute::Playlists,
        LandingPage::History => AppRoute::History,
        LandingPage::Discovery => AppRoute::Explore,
        LandingPage::Downloads => AppRoute::Downloads,
        LandingPage::WatchQueue => AppRoute::Queue,
    }
}

pub(crate) fn build_extraction_router(
    settings: &AppSettings,
    packs_dir: &Path,
) -> Option<Arc<ExtractionRouter>> {
    let primary_mode = match settings.general.backend_preference {
        BackendPreference::LocalFirst => PrimaryBackendMode::RustyPipePrimary,
        BackendPreference::ProxyFirst => PrimaryBackendMode::ProxyInstancePrimary,
        BackendPreference::RssOnly => PrimaryBackendMode::ProxyAndSidecarOnly,
    };
    let config = ExtractorConfig {
        prefer_rss_for_feeds: settings.use_rss_feeds,
        allow_sidecar_fallback: settings.general.backend_fallback,
        sidecar_executable: None,
        proxy_instance_url: settings.custom_proxy_instance_url.clone(),
        piped_instance_url: settings.piped_instance_url.clone(),
        proxy_instance_protocol: settings.proxy_instance_protocol,
        proxy_instance_fallbacks: settings.proxy_fallback_instances.clone(),
        primary_mode,
        proxy: settings.proxy.clone(),
        packs_root: Some(packs_dir.to_path_buf()),
        binary_policy: BinarySearchPolicy::PackFirstThenSystem,
        rss_base_url: None,
        timeout_secs: 20,
        rustypipe_cache_dir: Some(default_rustypipe_cache_dir()),
        enable_memory_cache: true,
    };
    match ExtractionRouter::new(config, None) {
        Ok(router) => Some(Arc::new(router)),
        Err(err) => {
            log::warn!("failed to construct ExtractionRouter: {err}");
            None
        }
    }
}

fn build_enrichment_hub(settings: &AppSettings) -> Arc<EnrichmentHub> {
    if settings.proxy.enabled {
        Arc::new(EnrichmentHub::with_proxy(
            settings.enrichment.clone(),
            &settings.proxy,
        ))
    } else {
        Arc::new(EnrichmentHub::new(settings.enrichment.clone()))
    }
}

pub(crate) fn make_pack_cards(manager: &PackManager) -> Vec<PackCardState> {
    let installed = manager.list_installed().unwrap_or_default();
    let specs: [(&str, PackKind, &str, &str, Option<RuntimeBinary>); 4] = [
        (
            "libmpv-runtime",
            PackKind::LibmpvRuntime,
            "libmpv Hardware Playback Pack",
            "Native 0.42+ hardware-decoded video engine (D3D11 / Metal / VA-API), loudness normalization, A-B loop, and frame stepping.",
            Some(RuntimeBinary::Libmpv),
        ),
        (
            "extractor-downloads",
            PackKind::ExtractorAndDownloads,
            "Extractor & Offline Downloads Pack (yt-dlp + FFmpeg)",
            "Resilient fallback stream extraction and offline MP4 / MKV / Opus / subtitle archiving with FFmpeg muxing.",
            Some(RuntimeBinary::YtDlp),
        ),
        (
            "offline-transcription",
            PackKind::OfflineTranscription,
            "Offline Speech-to-Text Pack",
            "Local transcript generation and FTS5 study indexing for videos without published captions.",
            None,
        ),
        (
            "extra-fonts",
            PackKind::ExtraFonts,
            "Extended Subtitle & Multilingual Font Pack",
            "Additional Arabic, CJK, and editorial caption typography for crisp multi-script subtitles.",
            None,
        ),
    ];

    specs
        .into_iter()
        .filter_map(|(raw_id, kind, title, desc, bin)| {
            let id = PackId::try_new(raw_id).ok()?;
            let installed_version = installed
                .iter()
                .find(|r| r.id == id || r.kind == kind)
                .map(|r| r.version.clone());
            let discovered_path = bin
                .and_then(|b| manager.discover_binary(b, BinarySearchPolicy::PackFirstThenSystem))
                .map(|found| found.path.display().to_string());
            Some(PackCardState {
                id,
                kind,
                title: title.to_owned(),
                description: desc.to_owned(),
                installed_version,
                discovered_path,
            })
        })
        .collect()
}

fn default_playlists() -> Vec<PlaylistSummary> {
    let now = unix_now();
    let watch_later = PlaylistId::try_new("watch-later").ok();
    let favorites = PlaylistId::try_new("favorites").ok();
    let mut out = Vec::new();
    if let Some(id) = watch_later {
        out.push(PlaylistSummary {
            id,
            title: "Watch Later".to_owned(),
            description: "Quick-saved study and research videos.".to_owned(),
            item_count: 0,
            thumbnail_url: None,
            is_local: true,
            is_protected: true,
            updated_at_unix: now,
        });
    }
    if let Some(id) = favorites {
        out.push(PlaylistSummary {
            id,
            title: "Favorites".to_owned(),
            description: "Protected local favorites archive.".to_owned(),
            item_count: 0,
            thumbnail_url: None,
            is_local: true,
            is_protected: true,
            updated_at_unix: now,
        });
    }
    out
}

fn placeholder_video_details(video_id: VideoId, title_override: Option<String>) -> VideoDetails {
    let channel_id = ChannelId::try_new("UCunknown00000000000000")
        .or_else(|_| ChannelId::try_new("UC0000000001"))
        .unwrap_or_else(|_| unreachable!());
    let title = title_override.unwrap_or_else(|| format!("Video {}", video_id.as_str()));
    VideoDetails {
        summary: VideoSummary {
            id: video_id.clone(),
            title,
            channel_id,
            channel_name: "Loading channel...".to_owned(),
            duration_secs: None,
            view_count: None,
            published_unix: None,
            thumbnail_url: Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                video_id.as_str()
            )),
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        },
        description: String::new(),
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    }
}

/// Deterministic offline fixture details used strictly when `in_memory == true` (Headless tests).
fn build_test_video_details(video_id: VideoId, title_override: Option<String>) -> VideoDetails {
    let channel_id = ChannelId::try_new("UC_ecclesia_open_study")
        .or_else(|_| ChannelId::try_new("UC0000000001"))
        .unwrap_or_else(|_| unreachable!());
    let title =
        title_override.unwrap_or_else(|| format!("Local Stream Session ({})", video_id.as_str()));
    let description = concat!(
        "0:00 Overview and Architecture\n",
        "02:15 Local-First Privacy Guarantees\n",
        "05:40 Hardware-Decoded Zero-Airspace Playback\n",
        "09:10 Study Transcripts and Chapter Navigation\n\n",
        "Opened in Ecclesia Tube with zero telemetry and local SQLite WAL storage."
    )
    .to_owned();
    let chapters = extract_description_chapters(&description);
    let summary = VideoSummary {
        id: video_id,
        title,
        channel_id,
        channel_name: "Open Engineering Archive".to_owned(),
        duration_secs: Some(740),
        view_count: Some(48_200),
        published_unix: Some(unix_now() - 86_400),
        thumbnail_url: None,
        kind: FeedKind::Videos,
        is_live: false,
        is_upcoming: false,
    };
    VideoDetails {
        summary,
        description,
        like_count: Some(2_940),
        channel_verified: true,
        channel_avatar_url: None,
        chapters,
        playability: VideoPlayability::Playable,
        related: Vec::new(),
    }
}

fn default_test_transcript_cues() -> Vec<TranscriptCue> {
    vec![
        TranscriptCue {
            start_secs: 0.0,
            duration_secs: 18.0,
            text: "Welcome to this local-first video study session in Ecclesia Tube.".to_owned(),
        },
        TranscriptCue {
            start_secs: 135.0,
            duration_secs: 24.0,
            text: "All subscriptions, watch history, playlists, and notes stay in local SQLite WAL storage.".to_owned(),
        },
        TranscriptCue {
            start_secs: 340.0,
            duration_secs: 28.0,
            text: "Zero-airspace compositing keeps player overlays, menus, and the command palette crisp over video.".to_owned(),
        },
        TranscriptCue {
            start_secs: 550.0,
            duration_secs: 22.0,
            text: "Click any chapter or transcript cue to jump immediately and attach timestamped study notes.".to_owned(),
        },
    ]
}

pub(crate) fn resolve_screenshot_directory(custom_path: Option<&str>) -> PathBuf {
    if let Some(custom) = custom_path
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom.trim());
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join("Pictures").join("EcclesiaTube");
    }
    data_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("ecclesia-tube"))
        .join("screenshots")
}

impl AppStore {
    /// Initializes the reactive store backed by real local storage and live workspace engines.
    ///
    /// When `in_memory` is `false` (real desktop launch), zero synthetic demo videos are seeded:
    /// saved subscriptions, playlists, history, and downloads load from SQLite WAL storage,
    /// live YouTube Explore trending videos load asynchronously, and pure-native `libmpv` Direct2D
    /// playback drives video + audio with zero browser subprocesses.
    #[must_use]
    pub(crate) fn new(in_memory: bool) -> Self {
        let (store, packs_dir) = open_app_store(in_memory);
        let mut settings = store
            .as_ref()
            .and_then(|s| s.load_settings().ok())
            .unwrap_or_default();
        if !settings.player.enhancements.cinema.auto_enable_on_play {
            settings.player.enhancements.cinema.enabled = false;
        }
        let profiles = store
            .as_ref()
            .and_then(|s| s.list_profiles().ok())
            .unwrap_or_default();
        let active_profile_id = if !in_memory {
            ProfileId::try_new(&settings.general.default_profile_id)
                .ok()
                .filter(|pid| profiles.iter().any(|p| &p.id == pid))
        } else {
            None
        }
        .or_else(|| profiles.first().map(|p| p.id.clone()))
        .or_else(|| ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).ok())
        .unwrap_or_else(|| ProfileId::try_new("default").unwrap_or_else(|_| unreachable!()));

        if !in_memory {
            let ext_locales = data_dir()
                .unwrap_or_else(|| std::env::temp_dir().join("ecclesia-tube"))
                .join("locales");
            let _ = load_external_locale_packs(&ext_locales);
        }
        let initial_locale = UiLocale::from_tag(&settings.appearance.locale);
        apply_theme_from_appearance(&settings.appearance);
        let initial_palette = active_palette_with_overrides(
            settings.appearance.theme_mode,
            settings.appearance.theme_family,
            settings.appearance.accent_color_hex.as_deref(),
            settings.appearance.secondary_accent_hex.as_deref(),
        );
        install_translations(initial_locale);

        let mpv_engine = if in_memory {
            None
        } else {
            Some(shared_mpv_engine())
        };
        let libmpv_found = false;
        let libmpv_err = None;
        let pack_manager = Rc::new(PackManager::new(packs_dir.clone()));
        let packs = if in_memory {
            make_pack_cards(&pack_manager)
        } else {
            Vec::new()
        };
        let router = None;
        let hub = build_enrichment_hub(&settings);

        let starts_in_local = profiles
            .iter()
            .any(|p| p.id == active_profile_id && p.is_local_media());
        let initial_route = if in_memory {
            AppRoute::Subscriptions
        } else if starts_in_local {
            AppRoute::LocalMedia
        } else {
            landing_page_to_route(settings.general.landing_page)
        };
        let initial_tab_id = TabId::try_new("tab-1").unwrap_or_else(|_| unreachable!());
        let initial_tab = WorkspaceTab {
            id: initial_tab_id.clone(),
            title: initial_route.default_title(),
            route: initial_route,
            group: None,
            pinned: false,
            playing_audio: false,
            muted: false,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
        };

        let playlists = default_playlists();
        let active_playlist_id = playlists.first().map(|p| p.id.clone());
        let sync_config = SyncConfig {
            transport: settings.sync.transport,
            folder_path: settings.sync.folder_path.as_ref().map(PathBuf::from),
            webdav_url: settings.sync.webdav_url.clone(),
            device_name: if settings.sync.device_name.trim().is_empty() {
                "Desktop Workstation".to_owned()
            } else {
                settings.sync.device_name.clone()
            },
        };
        let sync_coordinator = SyncCoordinator::new(sync_config.clone());
        let sync_status = sync_coordinator.status().clone();
        let parental_has_passphrase = store
            .as_ref()
            .and_then(|s| s.has_parental_passphrase().ok())
            .unwrap_or(false)
            || settings.parental.passphrase_hash.is_some();
        let parental_unlocked = !parental_has_passphrase;

        let mut registry = ShortcutRegistry::from_preset(settings.shortcuts.preset);
        registry.apply_overrides(
            &settings.shortcuts.custom_bindings,
            &settings.shortcuts.unbound_actions,
        );
        let initial_conflicts = registry.detect_conflicts();
        let vim_enabled = settings.shortcuts.preset == ShortcutPreset::VimNavigation;
        let sponsor_tracker =
            SponsorPlaybackTracker::from_settings(&settings.enrichment, Vec::new());

        let effective_engine = settings.player.engine;
        let initial_loop = settings.player.enhancements.loop_video_default;
        let initial_sidebar_w = f32::from(
            settings
                .appearance
                .sidebar_width_px
                .clamp(MIN_SIDEBAR_WIDTH_PX, MAX_SIDEBAR_WIDTH_PX),
        );
        let playback = PlaybackSnapshot {
            engine: effective_engine,
            volume: settings.player.default_volume,
            playback_rate: settings.player.default_playback_rate,
            active_quality: settings.player.default_quality,
            ..PlaybackSnapshot::default()
        };

        let this = Self {
            is_in_memory: in_memory,
            root_owner: Owner::current(),
            db: stored(Rc::new(RefCell::new(store))),
            packs_dir: stored(packs_dir),
            pack_manager: stored(pack_manager),
            extraction: stored(Rc::new(RefCell::new(router))),
            enrichment: stored(Rc::new(RefCell::new(hub))),
            download_manager: stored(Rc::new(RefCell::new(None))),
            sleep_inhibitor: stored(Rc::new(SleepInhibitor::new())),
            sponsor_tracker: stored(Rc::new(RefCell::new(sponsor_tracker))),
            shortcut_registry: stored(Rc::new(RefCell::new(registry))),
            watch_queue_model: stored(Rc::new(RefCell::new(WatchQueue::new()))),
            sync_coordinator: stored(Rc::new(RefCell::new(sync_coordinator))),
            mpv_engine: stored(mpv_engine),
            main_window: stored(Rc::new(RefCell::new(None))),
            windowed_mode: signal(WindowMode::Normal),
            pre_fullscreen_viewing_mode: signal(ViewingMode::Standard),
            telemetry_gen: signal(0),
            settings_persist_gen: signal(0),
            seek_lock_until_ms: signal(0),
            seek_lock_target_secs: signal(0.0),
            hover_prefetch_gen: signal(0),
            suggestions_gen: signal(0),
            autoplay_countdown_gen: signal(0),
            sponsor_muted_active: signal(false),
            next_seq: signal(2),
            search_gen: signal(0),
            watch_gen: signal(0),
            channel_gen: signal(0),
            channel_tab_gen: signal(0),
            last_history_saved_secs: signal(0),

            watch_scroll_ref: element_ref(),
            omnibar_input_ref: element_ref(),

            settings: signal(settings),
            locale: signal(initial_locale),
            palette: signal(initial_palette),
            sync_shell_shortcuts: signal(!in_memory),
            libmpv_available: signal(libmpv_found),
            libmpv_init_error: signal(libmpv_err),

            sidebar_mode: signal(SidebarMode::Expanded),
            sidebar_width_px: signal(initial_sidebar_w),
            focus_mode: signal(false),

            profiles: signal(profiles),
            active_profile_id: signal(active_profile_id),
            folders: signal(Vec::new()),
            subscriptions: signal(Vec::new()),
            channel_folder_memberships: signal(HashMap::new()),
            channel_overrides: signal(HashMap::new()),
            selected_folder_id: signal(None),

            tabs: signal(vec![initial_tab]),
            active_tab_id: signal(initial_tab_id),
            closed_tabs: signal(Vec::new()),

            omnibar_text: signal(String::new()),
            search_suggestions: signal(Vec::new()),
            search_suggestions_open: signal(false),
            search_filters: signal(SearchFilters::default()),
            search_filters_open: signal(false),
            search_results: signal(SearchResults::default()),
            is_searching: signal(false),
            search_loading_more: signal(false),
            search_error: signal(None),
            search_history: signal(Vec::new()),
            saved_searches: signal(Vec::new()),

            browse_feed_tab: signal(FeedKind::Videos),
            browse_layout: signal(BrowseLayout::Grid),
            browse_sort: signal(FeedSort::Newest),
            feed_items: signal(Vec::new()),
            feed_failed_channels: signal(Vec::new()),
            dearrow_card_cache: signal(HashMap::new()),
            explore_tab: signal(ExploreTab::Trending),
            explore_category: signal(ExploreCategory::All),
            explore_generation: signal(0),
            explore_items: signal(Vec::new()),
            explore_loading: signal(false),
            explore_error: signal(None),
            active_hashtag: signal(String::new()),
            hashtag_videos: signal(Vec::new()),
            hashtag_loading: signal(false),
            active_channel: signal(None),
            channel_feed_items: signal(Vec::new()),
            channel_loading: signal(false),
            channel_tab: signal(FeedKind::Videos),
            channel_extra_tab: signal(ChannelExtraTab::Videos),
            channel_home_videos: signal(Vec::new()),
            channel_home_playlists: signal(Vec::new()),
            channel_continuation: signal(None),
            channel_playlists: signal(Vec::new()),
            channel_playlists_continuation: signal(None),
            channel_posts: signal(Vec::new()),
            channel_posts_continuation: signal(None),
            channel_releases: signal(Vec::new()),
            channel_releases_continuation: signal(None),
            channel_podcasts: signal(Vec::new()),
            channel_podcasts_continuation: signal(None),
            channel_loading_more: signal(false),
            channel_loading_all: signal(false),
            channel_about: signal(None),
            channel_search: signal(String::new()),
            channel_search_results: signal(Vec::new()),
            channel_search_loading: signal(false),
            feed_status_message: signal(None),

            watch_video: signal(None),
            watch_manifest: signal(None),
            watch_loading: signal(false),
            watch_error: signal(None),
            watch_transport_mode: signal("idle".to_owned()),
            active_audio_track_id: signal("auto".to_owned()),
            active_caption_lang: signal(None),
            active_secondary_caption_lang: signal(None),
            active_media_platform: signal(MediaPlatformKind::YouTube),
            active_local_media_path: signal(None),
            active_local_media_id: signal(None),
            audio_output_devices: signal(vec![(
                "auto".to_owned(),
                "System Default (Auto)".to_owned(),
            )]),
            watch_heatmap: signal(Vec::new()),
            watch_storyboard: signal(None),
            playback: signal(playback),
            playback_pos_secs: signal(0.0),
            playback_buffered_secs: signal(0.0),
            playback_duration_secs: signal(None),
            native_telemetry: signal(NativePlaybackTelemetry::default()),
            fullscreen_hud_visible: signal(true),
            fullscreen_hud_seq: signal(0),
            viewing_mode: signal(ViewingMode::Standard),
            audio_only: signal(false),
            watch_looping: signal(initial_loop),
            watch_ab_repeats: signal(None),
            captions_enabled: signal(false),
            stats_for_nerds: signal(false),
            show_original_title: signal(false),
            sponsor_segments: signal(Vec::new()),
            skipped_toast: signal(None),
            sponsor_prompt: signal(None),
            sponsor_highlight_secs: signal(None),
            sponsor_submit_category: signal(SponsorCategory::Sponsor),
            sponsor_submit_start: signal(String::new()),
            sponsor_submit_end: signal(String::new()),
            sponsor_submit_status: signal(None),
            autoplay_next_countdown: signal(None),
            watch_history_stack: signal(Vec::new()),
            dearrow: signal(None),
            dislike_stats: signal(None),
            transcript_cues: signal(Vec::new()),
            transcript_search: signal(String::new()),
            study_note_draft: signal(String::new()),
            study_notes: signal(Vec::new()),
            notes_export_status: signal(None),
            comments: signal(Vec::new()),
            comments_continuation: signal(None),
            comments_loading_more: signal(false),
            comments_sort: signal(CommentsSort::Top),
            comment_replies: signal(HashMap::new()),
            comment_search: signal(String::new()),
            live_chat: signal(Vec::new()),
            live_chat_continuation: signal(None),
            live_chat_mode: signal(LiveChatMode::Live),
            live_chat_loading: signal(false),
            share_include_timestamp: signal(true),
            share_qr_data_uri: signal(None),
            context_drawer_open: signal(true),
            context_drawer_width_px: signal(340.0),
            context_drawer_tab: signal(WatchDrawerTab::Chapters),
            description_expanded: signal(false),
            active_enhancement_popover: signal(EnhancementPopover::None),
            watch_scrolled_past_stage: signal(false),
            watch_osd_text: signal(None),
            watch_osd_seq: signal(0),

            watch_queue: signal(Vec::new()),
            queue_shuffle: signal(false),
            queue_loop: signal(false),
            playlists: signal(playlists),
            playlist_entries: signal(HashMap::new()),
            active_playlist_id: signal(active_playlist_id),
            playlist_sort: signal(PlaylistSort::Custom),
            remote_playlist_summary: signal(None),
            remote_playlist_entries: signal(Vec::new()),
            remote_playlist_loading: signal(false),
            remote_playlist_continuation: signal(None),
            remote_playlist_loading_more: signal(false),
            playlist_view_layout: signal(BrowseLayout::Grid),
            removed_playlist_undo: signal(None),
            playlist_picker_video: signal(None),
            playlist_merge_source: signal(None),
            playlist_merge_url_draft: signal(String::new()),
            playlist_merge_busy: signal(false),
            playlist_duration_speed: signal(1.0),
            new_playlist_name: signal(String::new()),
            new_profile_name: signal(String::new()),
            new_profile_kind: signal(WorkspaceKind::Online),
            local_media_folders: signal(Vec::new()),
            local_media_items: signal(Vec::new()),
            local_media_filter: signal(LocalMediaFilter::All),
            local_media_search: signal(String::new()),
            local_media_sort: signal(LocalMediaSort::Recent),
            local_media_layout: signal(BrowseLayout::Grid),
            local_media_scanning: signal(false),
            clip_export_busy: signal(false),
            clip_export_status: signal(None),
            whisper_status: signal(None),
            whisper_busy: signal(false),
            whisper_model_tier: signal(WhisperModelTier::Base),
            recap_period: signal(RecapPeriod::AllTime),
            recap_available_years: signal(Vec::new()),
            recap_summary: signal(YearRecapSummary::default()),
            recap_slide_index: signal(0),
            recap_auto_play: signal(true),
            recap_tick_gen: signal(0),
            locale_catalog_rev: signal(0),
            new_folder_name: signal(String::new()),
            history: signal(Vec::new()),
            history_stats: signal(WatchHistoryStats::default()),
            history_search: signal(String::new()),
            history_case_sensitive: signal(false),
            downloads: signal(Vec::new()),
            download_telemetry: signal(HashMap::new()),

            packs: signal(packs),
            pack_install_status: signal(None),
            sync_config: signal(sync_config),
            sync_status: signal(sync_status),
            sync_passphrase_draft: signal(String::new()),
            sync_webdav_password_draft: signal(String::new()),
            sync_message: signal(None),
            sync_in_progress: signal(false),
            export_status: signal(None),

            parental_has_passphrase: signal(parental_has_passphrase),
            parental_cooldown_secs: signal(0),
            parental_unlocked: signal(parental_unlocked),
            parental_passphrase_draft: signal(String::new()),
            parental_status: signal(None),

            proxy_test_status: signal(None),
            proxy_testing: signal(false),
            proxy_instance_health: signal(Vec::new()),
            update_status: signal(None),
            update_checking: signal(false),
            latest_release_url: signal(None),

            command_palette_open: signal(false),
            shortcuts_modal_open: signal(false),
            shortcut_conflicts: signal(initial_conflicts),
            startup_profile_picker_open: signal(false),
            tab_list_open: signal(false),
            profile_menu_open: signal(false),
            mini_player_open: signal(false),
            pip_window_open: signal(false),
            settings_window_open: signal(false),
            settings_category: signal(SettingsCategory::Appearance),
            settings_search: signal(String::new()),
            vim_shortcuts_enabled: signal(vim_enabled),
            status_toast: signal(None),
            status_toast_gen: signal(0),
        };

        if in_memory {
            this.seed_test_workspace();
        } else {
            // Wake NSH engine thread directly on video surface clicks, double-clicks, and wheel events.
            this.spawn_on_root(async move {
                loop {
                    let ev = shared_interaction_queue().next().await;
                    this.handle_surface_interaction(ev);
                }
            });
            // Defer non-critical startup I/O (SQLite hydration, pack discovery, libmpv packs-dir fallback,
            // DownloadManager start, ExtractionRouter construction, and Explore fetch) off first paint.
            this.spawn_on_root(async move {
                this.hydrate_from_sqlite();
                this.start_download_manager();
                let packs_dir_bg = this.packs_dir.with(|dir| dir.clone());
                let settings_bg = this.settings.get_untracked();
                let eng_bg = this.mpv_engine_arc();
                let packs_dir_worker = packs_dir_bg.clone();
                let proxy_uri = format_proxy_uri(&settings_bg.proxy, None);
                let player_bg = settings_bg.player.clone();
                let bg_init = blocking(move || {
                    let mgr = PackManager::new(packs_dir_worker.clone());
                    let cards = make_pack_cards(&mgr);
                    let mut audio_devices =
                        vec![("auto".to_owned(), "System Default (Auto)".to_owned())];
                    if let Some(ref eng) = eng_bg {
                        let _ = eng.ensure_initialized();
                        if !eng.is_available() {
                            let _ = eng.reload_runtime(None, Some(packs_dir_worker.clone()));
                        }
                        if eng.is_available() {
                            let _ = eng.update_proxy_url(proxy_uri);
                            let _ = eng.set_audio_delay_ms(player_bg.audio_delay_ms);
                            let _ = eng.set_skip_silence(player_bg.skip_silence);
                            let _ = eng.set_caption_style(
                                player_bg.caption_font_scale_percent,
                                f32::from(player_bg.caption_background_opacity) / 100.0,
                            );
                            let _ = eng.set_hdr_to_sdr(player_bg.disable_hdr_on_sdr_displays);
                            let _ = eng.set_audio_device(player_bg.audio_output_device.as_deref());
                            audio_devices = eng.list_audio_device_entries();
                        }
                    }
                    let libmpv_ready = eng_bg.as_ref().is_some_and(|e| e.is_available());
                    let libmpv_err = eng_bg.as_ref().and_then(|e| e.init_error());
                    let router = build_extraction_router(&settings_bg, &packs_dir_worker);
                    if let Some(ref r) = router {
                        r.warmup();
                    }
                    (cards, libmpv_ready, libmpv_err, router, audio_devices)
                })
                .await;
                if let Ok((cards, libmpv_ready, libmpv_err, router, audio_devices)) = bg_init {
                    this.packs.set(cards);
                    this.libmpv_available.set(libmpv_ready);
                    this.libmpv_init_error.set(libmpv_err);
                    this.audio_output_devices.set(audio_devices);
                    this.extraction.with(|cell| {
                        let mut guard = cell.borrow_mut();
                        if guard.is_none() {
                            *guard = router;
                        }
                    });
                }
                if let Some(deep_link) = crate::state_parity::take_startup_deep_link() {
                    this.handle_incoming_deep_link(&deep_link);
                }
                if this
                    .settings
                    .with_untracked(|s| s.general.choose_profile_at_startup)
                    && this.profiles.with_untracked(|p| p.len() > 1)
                {
                    this.startup_profile_picker_open.set(true);
                }
                this.refresh_explore();
                this.backfill_missing_subscription_avatars();
                if this
                    .settings
                    .with_untracked(|s| s.subscriptions.fetch_automatically_on_startup)
                    && !this.subscriptions.with_untracked(Vec::is_empty)
                {
                    this.refresh_feeds();
                }
                if this
                    .settings
                    .with_untracked(|s| s.general.check_for_updates)
                {
                    this.check_for_updates();
                }
            });
        }
        this
    }

    /// Hydrates real user subscriptions, folders, playlists, history, search history, study notes,
    /// saved searches, channel overrides, watch queue, parental status, downloads, and cached RSS
    /// feeds from local SQLite WAL storage.
    pub(crate) fn hydrate_from_sqlite(&self) {
        let profile_id = self.active_profile_id.get_untracked();
        let auto_prune_days = self
            .settings
            .with_untracked(|s| s.privacy.auto_prune_history_after_days);
        self.db.with(|db| {
            let guard = db.borrow();
            let Some(store) = guard.as_ref() else {
                return;
            };
            if let Some(days) = auto_prune_days
                && days > 0
            {
                let cutoff = unix_now().saturating_sub(i64::from(days) * 86_400);
                let _ = store.prune_history_older_than(cutoff);
            }
            if let Ok(profiles) = store.list_profiles()
                && !profiles.is_empty()
            {
                self.profiles.set(profiles);
            }
            if let Ok(has_lock) = store.has_parental_passphrase() {
                self.parental_has_passphrase.set(has_lock);
                if has_lock && self.parental_unlocked.get_untracked() {
                    self.parental_unlocked.set(false);
                }
            }
            if let Ok(ParentalLockStatus::CooldownActive { remaining_secs, .. }) =
                store.parental_lock_status(unix_now())
            {
                self.parental_cooldown_secs.set(remaining_secs);
            }
            if let Ok(folders) = store.list_folders(&profile_id) {
                self.folders.set(folders);
            }
            if let Ok(subs) = store.list_subscriptions(&profile_id) {
                let cids: Vec<ChannelId> = subs.iter().map(|s| s.channel_id.clone()).collect();
                let mut membership_map = HashMap::new();
                for cid in &cids {
                    if let Ok(fids) = store.list_channel_folders(&profile_id, cid)
                        && !fids.is_empty()
                    {
                        membership_map.insert(cid.as_str().to_owned(), fids);
                    }
                }
                self.channel_folder_memberships.set(membership_map);
                self.subscriptions.set(subs);
                if !cids.is_empty() {
                    let mut cached = Vec::new();
                    for kind in [FeedKind::Videos, FeedKind::Shorts, FeedKind::Live] {
                        if let Ok(mut part) = store.list_cached_feed(&cids, kind, 100, 0) {
                            cached.append(&mut part);
                        }
                    }
                    self.feed_items.set(cached);
                } else {
                    self.feed_items.set(Vec::new());
                }
            }
            if let Ok(overrides) = store.list_channel_overrides() {
                let mut map = HashMap::new();
                for ov in overrides {
                    map.insert(ov.filter.channel_id.as_str().to_owned(), ov.filter);
                }
                self.channel_overrides.set(map);
            }
            if let Ok(playlists) = store.list_playlists()
                && !playlists.is_empty()
            {
                let mut map = HashMap::new();
                for pl in &playlists {
                    if let Ok(items) = store.list_playlist_items(&pl.id) {
                        map.insert(pl.id.as_str().to_owned(), items);
                    }
                }
                self.active_playlist_id
                    .set(playlists.first().map(|p| p.id.clone()));
                self.playlists.set(playlists);
                self.playlist_entries.set(map);
            }
            if let Ok(hist) = store.list_history(None, 250, 0) {
                self.history.set(hist);
            }
            if let Ok(stats) = store.watch_history_stats() {
                self.history_stats.set(stats);
            }
            if let Ok(sh) = store.list_search_history(None, 25) {
                self.search_history.set(sh);
            }
            if let Ok(saved) = store.list_saved_searches() {
                self.saved_searches.set(saved);
            }
            if let Ok(lm_folders) = store.list_local_media_folders() {
                self.local_media_folders.set(lm_folders);
            }
            if let Ok(lm_items) = store.list_local_media_items(None) {
                self.local_media_items.set(lm_items);
            }
            if let Ok(years) = store.available_recap_years() {
                self.recap_available_years.set(years);
            }
            if let Ok(notes) = store.list_study_notes(None) {
                self.study_notes.set(notes);
            }
            if let Ok(dls) = store.list_downloads(None) {
                self.downloads.set(dls);
            }
        });
        self.load_persisted_watch_queue();
    }

    /// Populates deterministic offline study fixtures strictly for `in_memory == true` tests.
    fn seed_test_workspace(&self) {
        let now = unix_now();
        let Some(ch1) = ChannelId::try_new("UC_open_systems_lab").ok() else {
            return;
        };
        let Some(ch2) = ChannelId::try_new("UC_media_graphics_notes").ok() else {
            return;
        };
        let Some(ch3) = ChannelId::try_new("UC_audio_dsp_workshop").ok() else {
            return;
        };
        let Some(folder_id) = FolderId::try_new("folder-engineering").ok() else {
            return;
        };

        let profile_id = self.active_profile_id.get_untracked();
        self.folders.set(vec![SubscriptionFolder {
            id: folder_id.clone(),
            profile_id,
            parent_id: None,
            name: "Engineering & Study".to_owned(),
            sort_order: 0,
        }]);
        self.subscriptions.set(vec![
            Subscription {
                channel_id: ch1.clone(),
                channel_name: "Open Systems Lab".to_owned(),
                avatar_url: None,
                subscriber_count: Some(142_000),
                folder_id: Some(folder_id.clone()),
                rss_etag: None,
                subscribed_at_unix: now - 172_800,
            },
            Subscription {
                channel_id: ch2.clone(),
                channel_name: "Media Graphics Notes".to_owned(),
                avatar_url: None,
                subscriber_count: Some(86_400),
                folder_id: Some(folder_id),
                rss_etag: None,
                subscribed_at_unix: now - 86_400,
            },
            Subscription {
                channel_id: ch3.clone(),
                channel_name: "Audio DSP Workshop".to_owned(),
                avatar_url: None,
                subscriber_count: Some(54_200),
                folder_id: None,
                rss_etag: None,
                subscribed_at_unix: now - 43_200,
            },
        ]);

        let entries: Vec<FeedItem> = [
            (
                "ecclStudy01",
                "Zero-Airspace DirectComposition Video Pipelines in Pure Rust",
                ch1.clone(),
                "Open Systems Lab",
                1485u64,
                42_800u64,
                FeedKind::Videos,
                false,
            ),
            (
                "ecclStudy02",
                "OKLCH Perceptual Color Systems and WCAG Contrast Verification",
                ch2.clone(),
                "Media Graphics Notes",
                980u64,
                19_450u64,
                FeedKind::Videos,
                false,
            ),
            (
                "ecclStudy03",
                "Local-First SQLite WAL and FTS5 Indexing for Media Libraries",
                ch1,
                "Open Systems Lab",
                1920u64,
                31_600u64,
                FeedKind::Videos,
                false,
            ),
            (
                "ecclLive004",
                "Live Workshop: Loudness Normalization and Adaptive DASH Streams",
                ch3.clone(),
                "Audio DSP Workshop",
                0u64,
                1_280u64,
                FeedKind::Live,
                true,
            ),
            (
                "ecclShort05",
                "60-Second Tip: Frame-Stepping and A-B Looping for Lecture Review",
                ch3,
                "Audio DSP Workshop",
                58u64,
                8_910u64,
                FeedKind::Shorts,
                false,
            ),
            (
                "ecclStudy06",
                "Privacy-Preserving k-Anonymity Hash Prefixes Explained",
                ch2,
                "Media Graphics Notes",
                765u64,
                27_300u64,
                FeedKind::Videos,
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        .filter_map(
            |(idx, (vid, title, cid, cname, dur, views, kind, is_live))| {
                let id = VideoId::try_new(vid).ok()?;
                let summary = VideoSummary {
                    id,
                    title: title.to_owned(),
                    channel_id: cid,
                    channel_name: cname.to_owned(),
                    duration_secs: if is_live { None } else { Some(dur) },
                    view_count: Some(views),
                    published_unix: Some(now - (idx as i64) * 7_200),
                    thumbnail_url: None,
                    kind,
                    is_live,
                    is_upcoming: false,
                };
                Some(FeedItem {
                    video: summary,
                    feed_kind: kind,
                })
            },
        )
        .collect();

        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                for item in &entries {
                    let _ = store.index_fts_entry(
                        "video",
                        item.video.id.as_str(),
                        &item.video.title,
                        &item.video.channel_name,
                    );
                }
            }
        });
        let explore_copy: Vec<VideoSummary> = entries.iter().map(|i| i.video.clone()).collect();
        self.feed_items.set(entries);
        self.explore_items.set(explore_copy);
    }

    pub(crate) fn alloc_seq(&self) -> u64 {
        let mut id = 0;
        self.next_seq.update(|n| {
            *n += 1;
            id = *n;
        });
        id
    }

    pub(crate) fn router_arc(&self) -> Option<Arc<ExtractionRouter>> {
        let existing = self.extraction.with(|cell| cell.borrow().clone());
        if existing.is_some() || self.is_in_memory {
            return existing;
        }
        let snapshot = self.settings.get_untracked();
        let created = self
            .packs_dir
            .with(|dir| build_extraction_router(&snapshot, dir));
        if let Some(ref router) = created {
            router.warmup();
            self.extraction.with(|cell| {
                *cell.borrow_mut() = Some(Arc::clone(router));
            });
        }
        created
    }

    pub(crate) fn enrichment_arc(&self) -> Arc<EnrichmentHub> {
        self.enrichment.with(|cell| Arc::clone(&cell.borrow()))
    }

    /// Rebuilds the extraction router and enrichment hub after proxy/extraction/enrichment changes.
    pub(crate) fn rebuild_network_clients(&self, snapshot: &AppSettings) {
        if !self.is_in_memory {
            let next_router = self
                .packs_dir
                .with(|dir| build_extraction_router(snapshot, dir));
            if let Some(ref router) = next_router {
                router.warmup();
            }
            self.extraction.with(|cell| {
                *cell.borrow_mut() = next_router;
            });
        }
        let next_hub = build_enrichment_hub(snapshot);
        self.enrichment.with(|cell| {
            *cell.borrow_mut() = next_hub;
        });
    }

    /// Spawns an async task attached to the root application [`Owner`] so route transitions
    /// (which dispose the originating browse/search view owner) never cancel in-flight fetches.
    pub(crate) fn spawn_on_root<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + 'static,
    {
        self.root_owner.run(move || {
            drop(spawn(future));
        });
    }

    /// Returns `true` when running under deterministic in-memory Headless test mode.
    #[must_use]
    pub(crate) fn is_test_mode(&self) -> bool {
        self.is_in_memory
    }

    pub(crate) fn mpv_engine_arc(&self) -> Option<Arc<MpvRenderEngine>> {
        self.mpv_engine.with(|opt| opt.as_ref().map(Arc::clone))
    }

    /// Binds the main OS [`WindowRef`] so `ViewingMode::Fullscreen` and OS `WindowMode::FullScreen`
    /// (`F`, `F11`, double-click, HUD button) remain strictly synchronized in both directions.
    pub(crate) fn bind_main_window(&self, win: WindowRef) {
        let start = untracked(|| win.state()).map_or(WindowMode::Normal, |s| s.mode);
        if start != WindowMode::FullScreen {
            self.windowed_mode.set(start);
        }
        let this = *self;
        let win_clone = win.clone();
        win.on_mode_change(move |mode, minimized| {
            if minimized
                && !this.is_in_memory
                && this
                    .settings
                    .with_untracked(|s| s.general.hide_to_tray_on_minimize)
            {
                win_clone.hide();
                if this
                    .settings
                    .with_untracked(|s| s.player.audio_only_when_backgrounded)
                    && !this.audio_only.get_untracked()
                {
                    this.toggle_audio_only();
                }
                return;
            }
            if mode == WindowMode::FullScreen {
                let current = this.viewing_mode.get_untracked();
                if current != ViewingMode::Fullscreen {
                    this.pre_fullscreen_viewing_mode.set(current);
                }
                this.viewing_mode.set(ViewingMode::Fullscreen);
                this.reveal_fullscreen_hud();
            } else {
                this.windowed_mode.set(mode);
                if this.viewing_mode.get_untracked() == ViewingMode::Fullscreen {
                    let prev = this.pre_fullscreen_viewing_mode.get_untracked();
                    this.viewing_mode.set(prev);
                    this.fullscreen_hud_visible.set(true);
                }
            }
        });
        if !self.is_in_memory && self.settings.with_untracked(|s| s.general.start_minimized) {
            win.minimize();
        }
        self.main_window.with(|cell| {
            *cell.borrow_mut() = Some(win);
        });
    }

    /// Brings the main application OS window to the foreground (restoring from system tray or
    /// minimized state when needed).
    pub(crate) fn focus_main_window(&self) {
        self.main_window.with(|cell| {
            if let Some(win) = cell.borrow().as_ref() {
                win.show();
                win.restore();
                win.focus();
            }
        });
    }

    /// Returns `true` reactively when edge-to-edge Watch Fullscreen mode is active.
    #[must_use]
    pub(crate) fn is_fullscreen(&self) -> bool {
        matches!(self.viewing_mode.get(), ViewingMode::Fullscreen)
            && matches!(self.current_route(), AppRoute::Watch(_))
    }

    /// Non-tracking fullscreen query for event handlers and keyboard shortcuts.
    #[must_use]
    pub(crate) fn is_fullscreen_untracked(&self) -> bool {
        matches!(self.viewing_mode.get_untracked(), ViewingMode::Fullscreen)
    }

    /// Enters or exits true edge-to-edge OS Fullscreen mode (`WindowMode::FullScreen`).
    pub(crate) fn toggle_fullscreen(&self) {
        if self.is_fullscreen_untracked() {
            self.exit_fullscreen();
        } else {
            let prev = self.viewing_mode.get_untracked();
            if prev != ViewingMode::Fullscreen {
                self.pre_fullscreen_viewing_mode.set(prev);
            }
            self.active_enhancement_popover
                .set(EnhancementPopover::None);
            self.viewing_mode.set(ViewingMode::Fullscreen);
            self.main_window.with(|cell| {
                if let Some(win) = cell.borrow().as_ref()
                    && untracked(|| win.state()).is_some()
                {
                    win.set_mode(WindowMode::FullScreen);
                }
            });
            self.reveal_fullscreen_hud();
            self.show_osd("Fullscreen (Press Esc or F to exit)");
        }
    }

    /// Exits true OS Fullscreen mode and restores the window's prior Normal or Maximized mode.
    pub(crate) fn exit_fullscreen(&self) {
        if !self.is_fullscreen_untracked() {
            return;
        }
        let prev_view = self.pre_fullscreen_viewing_mode.get_untracked();
        let restore_win = self.windowed_mode.get_untracked();
        self.viewing_mode.set(prev_view);
        self.fullscreen_hud_visible.set(true);
        self.main_window.with(|cell| {
            if let Some(win) = cell.borrow().as_ref()
                && untracked(|| win.state()).is_some()
            {
                win.set_mode(restore_win);
            }
        });
        self.show_osd("Exited Fullscreen");
    }

    /// Shows the translucent fullscreen bottom HUD and auto-hides it after 3.5 seconds while
    /// actively playing in fullscreen (keeps it visible whenever paused).
    pub(crate) fn reveal_fullscreen_hud(&self) {
        self.fullscreen_hud_visible.set(true);
        if self.is_in_memory {
            return;
        }
        let next_seq = self.fullscreen_hud_seq.get_untracked().wrapping_add(1);
        self.fullscreen_hud_seq.set(next_seq);
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(Duration::from_millis(3500), move || {
                if this.fullscreen_hud_seq.get_untracked() == next_seq
                    && this.is_fullscreen_untracked()
                    && this
                        .playback
                        .with_untracked(|p| matches!(p.state, PlaybackState::Playing))
                {
                    this.fullscreen_hud_visible.set(false);
                }
            }));
        });
    }

    /// Processes pointer and wheel interactions arriving from the Windows Direct2D video surface.
    fn handle_surface_interaction(&self, event: VideoSurfaceInteraction) {
        match event {
            VideoSurfaceInteraction::Click => {
                if matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
                    self.toggle_play_pause();
                    if self.is_fullscreen_untracked() {
                        self.reveal_fullscreen_hud();
                    }
                }
            }
            VideoSurfaceInteraction::DoubleClick => {
                if matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
                    self.toggle_fullscreen();
                }
            }
            VideoSurfaceInteraction::PointerMove => {
                if self.is_fullscreen_untracked() {
                    self.reveal_fullscreen_hud();
                }
            }
            VideoSurfaceInteraction::Wheel {
                notches_y,
                dy,
                shift,
                ..
            } => {
                if !matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
                    return;
                }
                let wheel = self
                    .settings
                    .with_untracked(|s| s.player.enhancements.wheel);
                if !wheel.enabled {
                    return;
                }
                let action = if shift {
                    wheel.shift_action
                } else {
                    wheel.primary_action
                };
                // Negative `notches_y` / `dy` corresponds to scrolling UP.
                let raw = if notches_y.abs() > 0.001 {
                    -notches_y
                } else {
                    -dy / 120.0
                };
                if raw.abs() < 0.01 {
                    return;
                }
                let direction: i8 = if raw > 0.0 { 1 } else { -1 };
                match action {
                    WheelAction::Volume => {
                        let step = f32::from(wheel.volume_step_percent.clamp(1, 50)) / 100.0;
                        let cur = self.playback.with_untracked(|p| p.volume);
                        let next = (cur + f32::from(direction) * step).clamp(0.0, 1.0);
                        self.set_volume(next);
                        self.show_osd(format!("Volume {:.0}%", next * 100.0));
                    }
                    WheelAction::PlaybackSpeed => {
                        self.adjust_speed_fine(direction);
                    }
                    WheelAction::Seek => {
                        let step_secs = 5.0 * f64::from(direction);
                        self.seek_by(step_secs);
                    }
                    WheelAction::Disabled => {}
                }
                if self.is_fullscreen_untracked() {
                    self.reveal_fullscreen_hud();
                }
            }
        }
    }

    pub(crate) fn current_route_untracked(&self) -> AppRoute {
        let active_id = self.active_tab_id.get_untracked();
        self.tabs.with_untracked(|tabs| {
            tabs.iter()
                .find(|t| t.id == active_id)
                .map(|t| t.route.clone())
                .unwrap_or(AppRoute::Subscriptions)
        })
    }

    /// Toggles corner Mini-Player browsing: when invoked from Watch, docks the video cleanly
    /// while returning to the previous browse screen so it never overlaps Watch at scroll 0.
    pub(crate) fn toggle_mini_player(&self) {
        if matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
            if self.watch_video.with_untracked(Option::is_none) {
                return;
            }
            if self.is_fullscreen_untracked() {
                self.exit_fullscreen();
            }
            let active_id = self.active_tab_id.get_untracked();
            let dest = self.tabs.with_untracked(|tabs| {
                tabs.iter()
                    .find(|t| t.id == active_id)
                    .and_then(|t| {
                        t.back_stack
                            .iter()
                            .rev()
                            .find(|r| !matches!(r, AppRoute::Watch(_)))
                            .cloned()
                    })
                    .unwrap_or(AppRoute::Subscriptions)
            });
            self.navigate(dest);
            self.mini_player_open.set(true);
        } else {
            self.mini_player_open.update(|open| *open = !*open);
        }
    }

    /// Toggles the Scroll-Activated Sticky Mini-Player preference without overlapping Watch at
    /// scroll offset 0.
    pub(crate) fn toggle_sticky_mini_player(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.scroll_mini_player.enabled);
        self.update_settings(|s| {
            s.player.enhancements.scroll_mini_player.enabled = next;
        });
        self.show_osd(if next {
            "Sticky Mini-Player on Scroll: On"
        } else {
            "Sticky Mini-Player on Scroll: Off"
        });
    }

    /// Toggles captions visibility both in UI state and in the active native `libmpv` engine.
    pub(crate) fn toggle_captions(&self) {
        let next = !self.captions_enabled.get_untracked();
        if next && self.active_caption_lang.with_untracked(Option::is_none) {
            let preferred_lang = self
                .settings
                .with_untracked(|s| s.player.default_caption_language.clone());
            let auto_lang = self.watch_manifest.with_untracked(|opt| {
                opt.as_ref().and_then(|m| {
                    preferred_lang
                        .as_deref()
                        .and_then(|pref| {
                            m.captions
                                .iter()
                                .find(|c| c.language_code.eq_ignore_ascii_case(pref))
                                .map(|c| c.language_code.clone())
                        })
                        .or_else(|| m.captions.first().map(|c| c.language_code.clone()))
                })
            });
            if let Some(lang) = auto_lang {
                self.select_caption_track(Some(lang));
                return;
            }
        }
        self.captions_enabled.set(next);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_captions_visible(next);
            self.poll_native_telemetry_once();
        }
        self.show_osd(if next {
            "Captions: On"
        } else {
            "Captions: Off"
        });
    }

    /// Schedules the lightweight 200 ms telemetry poll STRICTLY while playing or buffering
    /// (0 timers firing while paused or idle).
    pub(crate) fn schedule_telemetry_tick(&self) {
        if self.is_in_memory {
            return;
        }
        let state = self.playback.with_untracked(|p| p.state);
        if !matches!(state, PlaybackState::Playing | PlaybackState::Buffering) {
            return;
        }
        let gen_id = self.telemetry_gen.get_untracked().wrapping_add(1);
        self.telemetry_gen.set(gen_id);
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(Duration::from_millis(200), move || {
                if this.telemetry_gen.get_untracked() != gen_id {
                    return;
                }
                this.poll_native_telemetry_once();
            }));
        });
    }

    pub(crate) fn cancel_telemetry_ticks(&self) {
        self.telemetry_gen.update(|g| *g = g.wrapping_add(1));
    }

    pub(crate) fn poll_native_telemetry_once(&self) {
        let Some(engine) = self.mpv_engine_arc() else {
            return;
        };
        if !engine.is_available() {
            return;
        }
        let tel = engine.snapshot();
        let prev = self.playback.get_untracked();

        if let Some(ref err_msg) = tel.error
            && !err_msg.is_empty()
        {
            self.watch_error.set(Some(err_msg.clone()));
        } else if matches!(tel.state, PlaybackState::Playing)
            && self.watch_error.with_untracked(Option::is_some)
        {
            self.watch_error.set(None);
        }

        let raw_pos = if tel.position_secs.is_finite() && tel.position_secs >= 0.0 {
            tel.position_secs
        } else {
            self.playback_pos_secs.get_untracked()
        };
        let now_ms = monotonic_ms();
        let lock_until = self.seek_lock_until_ms.get_untracked();
        let pos = if now_ms < lock_until {
            let target = self.seek_lock_target_secs.get_untracked();
            if (raw_pos - target).abs() <= 2.5 {
                self.seek_lock_until_ms.set(0);
                raw_pos
            } else {
                target
            }
        } else {
            raw_pos
        };
        let dur = tel
            .duration_secs
            .filter(|d| d.is_finite() && *d > 0.0)
            .or_else(|| self.playback_duration_secs.get_untracked());
        let buf = if tel.buffered_secs.is_finite() && tel.buffered_secs >= 0.0 {
            tel.buffered_secs
        } else {
            self.playback_buffered_secs.get_untracked()
        };

        // Update ONLY the fine-grained timeline signals on steady 200ms ticks (zero wakeups for
        // HUD chips, Enhancement Bar, System Tray, Metadata, Comments, or Sidebar).
        if (self.playback_pos_secs.get_untracked() - pos).abs() > 0.01 {
            self.playback_pos_secs.set(pos);
        }
        if (self.playback_buffered_secs.get_untracked() - buf).abs() > 0.05 {
            self.playback_buffered_secs.set(buf);
        }
        if self.playback_duration_secs.get_untracked() != dur {
            self.playback_duration_secs.set(dur);
        }

        let next_vol = tel.volume.clamp(0.0, 1.0);
        let next_mute = if tel.muted {
            MuteMode::Muted
        } else {
            MuteMode::Unmuted
        };
        let next_rate = tel
            .playback_rate
            .clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE);

        let discrete_changed = prev.state != tel.state
            || (prev.volume - next_vol).abs() > 0.005
            || prev.mute != next_mute
            || (prev.playback_rate - next_rate).abs() > 0.005
            || prev.duration_secs != dur;
        if discrete_changed {
            self.playback.update(|snap| {
                snap.state = tel.state;
                snap.position_secs = pos;
                snap.duration_secs = dur;
                snap.buffered_secs = buf;
                snap.volume = next_vol;
                snap.mute = next_mute;
                snap.playback_rate = next_rate;
            });
        }
        if self.watch_looping.get_untracked() != tel.looping {
            self.watch_looping.set(tel.looping);
        }
        if self.stats_for_nerds.get_untracked() {
            self.native_telemetry.set(tel.clone());
        }

        if prev.state != tel.state {
            self.sync_os_media_playback_state();
            self.sync_sleep_inhibitor();
            if matches!(tel.state, PlaybackState::Ended) {
                self.on_playback_ended();
            }
        }

        // Evaluate SponsorBlock rules (AutoSkip, PromptToSkip, MuteAudio, OverlayOnly) live.
        self.evaluate_sponsorblock_at(pos);

        // Periodically persist Watch History resume position when `WatchedProgressMode::Automatic`.
        let progress_mode = self.settings.with_untracked(|s| s.watched_progress_mode);
        let resume_threshold = self
            .settings
            .with_untracked(|s| s.privacy.resume_threshold_secs);
        if matches!(progress_mode, WatchedProgressMode::Automatic)
            && pos.is_finite()
            && pos >= resume_threshold as f64
        {
            let pos_u64 = pos as u64;
            let last = self.last_history_saved_secs.get_untracked();
            if pos_u64.abs_diff(last) >= 5
                && let Some(vid) = self.playback.with_untracked(|p| p.video_id.clone())
            {
                self.last_history_saved_secs.set(pos_u64);
                self.history.update(|hist| {
                    if let Some(entry) = hist.iter_mut().find(|h| h.video.id == vid) {
                        entry.progress_secs = pos_u64;
                    }
                });
                let now = unix_now();
                self.db.with(|db| {
                    if let Some(store) = db.borrow().as_ref() {
                        let _ = store.update_watch_progress(&vid, pos_u64, now);
                    }
                });
            }
        }

        // Keep polling ONLY while actively playing or buffering.
        if matches!(tel.state, PlaybackState::Playing | PlaybackState::Buffering) {
            self.schedule_telemetry_tick();
        }
    }

    /// Displays a transient top-center OSD pill over the video stage for 2 seconds.
    pub(crate) fn show_osd(&self, message: impl Into<String>) {
        let next_seq = self.watch_osd_seq.get_untracked().wrapping_add(1);
        self.watch_osd_seq.set(next_seq);
        self.watch_osd_text.set(Some(message.into()));
        let osd_sig = self.watch_osd_text;
        let seq_sig = self.watch_osd_seq;
        self.root_owner.run(move || {
            drop(set_timeout(Duration::from_millis(2000), move || {
                if seq_sig.get_untracked() == next_seq {
                    osd_sig.set(None);
                }
            }));
        });
    }

    /// Looks up a localized string for `key` in the active [`UiLocale`].
    #[must_use]
    pub(crate) fn tr(&self, key: &str) -> SharedString {
        crate::ui::i18n::tr(self.locale.get(), key)
    }

    /// Looks up a localized string for `key` and substitutes `%{name}` placeholders.
    #[must_use]
    pub(crate) fn tr_with(&self, key: &str, vars: &[(&str, &str)]) -> SharedString {
        crate::ui::i18n::tr_with(self.locale.get(), key, vars)
    }

    /// Returns the current [`AppRoute`] of the active tab.
    #[must_use]
    pub(crate) fn current_route(&self) -> AppRoute {
        let active_id = self.active_tab_id.get();
        self.tabs.with(|tabs| {
            tabs.iter()
                .find(|t| t.id == active_id)
                .map(|t| t.route.clone())
                .unwrap_or(AppRoute::Subscriptions)
        })
    }

    /// Returns the active [`ThemePalette`] reactively.
    #[must_use]
    pub(crate) fn current_palette(&self) -> ThemePalette {
        self.palette.get()
    }

    /// Returns the active [`IconColorMode`] reactively.
    #[must_use]
    pub(crate) fn current_icon_mode(&self) -> IconColorMode {
        self.settings.with(|s| s.appearance.icon_color_mode)
    }

    /// Returns the configured icon size clamped to `14..=36` logical pixels.
    #[must_use]
    pub(crate) fn current_icon_size_px(&self) -> f32 {
        let raw = self.settings.with(|s| s.appearance.icon_size_px);
        f32::from(raw.clamp(14, 36))
    }

    /// Updates [`AppSettings`] atomically, pushes live Player Enhancement changes directly to
    /// `libmpv` with 0 ms latency, and debounces SQLite disk writes (`250 ms`) so dragging sliders
    /// never blocks the UI thread with 60 transactions/second.
    pub(crate) fn update_settings(&self, mutate: impl FnOnce(&mut AppSettings)) {
        let before = self.settings.get_untracked();
        self.settings.update(mutate);
        let snapshot = self.settings.get_untracked();
        if self.is_in_memory {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref()
                    && let Err(err) = store.save_settings(&snapshot)
                {
                    log::warn!("failed to persist settings to sqlite: {err}");
                }
            });
        } else {
            let persist_gen = self.settings_persist_gen.get_untracked().wrapping_add(1);
            self.settings_persist_gen.set(persist_gen);
            let this = *self;
            self.root_owner.run(move || {
                drop(set_timeout(Duration::from_millis(250), move || {
                    if this.settings_persist_gen.get_untracked() != persist_gen {
                        return;
                    }
                    let latest = this.settings.get_untracked();
                    this.db.with(|db| {
                        if let Some(store) = db.borrow().as_ref()
                            && let Err(err) = store.save_settings(&latest)
                        {
                            log::warn!("failed to persist settings to sqlite: {err}");
                        }
                    });
                }));
            });
        }
        if before.proxy != snapshot.proxy
            || before.enrichment != snapshot.enrichment
            || before.general.backend_preference != snapshot.general.backend_preference
            || before.custom_proxy_instance_url != snapshot.custom_proxy_instance_url
            || before.piped_instance_url != snapshot.piped_instance_url
            || before.proxy_instance_protocol != snapshot.proxy_instance_protocol
            || before.proxy_fallback_instances != snapshot.proxy_fallback_instances
            || before.use_rss_feeds != snapshot.use_rss_feeds
        {
            self.rebuild_network_clients(&snapshot);
        }
        if before.enrichment != snapshot.enrichment {
            let segs = self.sponsor_segments.get_untracked();
            self.sponsor_tracker.with(|cell| {
                *cell.borrow_mut() =
                    SponsorPlaybackTracker::from_settings(&snapshot.enrichment, segs);
            });
        }
        if before.appearance.accent_color_hex != snapshot.appearance.accent_color_hex
            || before.appearance.secondary_accent_hex != snapshot.appearance.secondary_accent_hex
            || before.appearance.ui_scale_percent != snapshot.appearance.ui_scale_percent
            || before.appearance.font_family != snapshot.appearance.font_family
            || (before.appearance.font_size_pt - snapshot.appearance.font_size_pt).abs()
                > f32::EPSILON
        {
            self.apply_active_theme(&snapshot);
        }
        if before.player.prevent_display_sleep_during_playback
            != snapshot.player.prevent_display_sleep_during_playback
        {
            self.sync_sleep_inhibitor();
        }
        if let Some(engine) = self.mpv_engine_arc()
            && engine.is_available()
        {
            if before.proxy != snapshot.proxy {
                let uri = format_proxy_uri(&snapshot.proxy, None);
                let _ = engine.update_proxy_url(uri);
            }
            if before.player.enhancements.filters != snapshot.player.enhancements.filters {
                let _ = engine.set_filters(&snapshot.player.enhancements.filters);
            }
            if before.player.enhancements.transform != snapshot.player.enhancements.transform {
                let _ = engine.set_transform(&snapshot.player.enhancements.transform);
            }
            if before.player.enhancements.audio != snapshot.player.enhancements.audio {
                let _ = engine.set_audio_enhancement(&snapshot.player.enhancements.audio);
            }
            if before.player.enhancements.equalizer != snapshot.player.enhancements.equalizer {
                let _ = engine.set_audio_equalizer(&snapshot.player.enhancements.equalizer);
            }
            if before.player.enhancements.shaders != snapshot.player.enhancements.shaders {
                let _ = engine.set_video_quality_shaders(&snapshot.player.enhancements.shaders);
            }
            if before.player.loudness_normalization != snapshot.player.loudness_normalization {
                let _ = engine.set_loudness_normalization(snapshot.player.loudness_normalization);
            }
            if before.player.preserve_audio_pitch != snapshot.player.preserve_audio_pitch {
                let _ = engine.set_pitch_correction(snapshot.player.preserve_audio_pitch);
            }
            if before.player.audio_delay_ms != snapshot.player.audio_delay_ms {
                let _ = engine.set_audio_delay_ms(snapshot.player.audio_delay_ms);
            }
            if before.player.subtitle_delay_ms != snapshot.player.subtitle_delay_ms {
                let _ = engine.set_subtitle_delay_ms(snapshot.player.subtitle_delay_ms);
            }
            if before.player.skip_silence != snapshot.player.skip_silence {
                let _ = engine.set_skip_silence(snapshot.player.skip_silence);
            }
            if before.player.caption_font_scale_percent
                != snapshot.player.caption_font_scale_percent
                || before.player.caption_background_opacity
                    != snapshot.player.caption_background_opacity
                || before.player.caption_font_family != snapshot.player.caption_font_family
                || before.player.caption_color_hex != snapshot.player.caption_color_hex
                || (before.player.caption_border_size - snapshot.player.caption_border_size).abs()
                    > f32::EPSILON
                || before.player.caption_pos_percent != snapshot.player.caption_pos_percent
                || before.player.subtitle_style != snapshot.player.subtitle_style
            {
                let _ = engine.set_subtitle_style(
                    &snapshot.player.subtitle_style,
                    snapshot.player.caption_font_scale_percent,
                );
            }
            if before.player.disable_hdr_on_sdr_displays
                != snapshot.player.disable_hdr_on_sdr_displays
            {
                let _ = engine.set_hdr_to_sdr(snapshot.player.disable_hdr_on_sdr_displays);
            }
            if before.player.audio_output_device != snapshot.player.audio_output_device {
                let _ = engine.set_audio_device(snapshot.player.audio_output_device.as_deref());
            }
        }
    }

    pub(crate) fn apply_active_theme(&self, snapshot: &AppSettings) {
        apply_theme_from_appearance(&snapshot.appearance);
        self.palette.set(active_palette_with_overrides(
            snapshot.appearance.theme_mode,
            snapshot.appearance.theme_family,
            snapshot.appearance.accent_color_hex.as_deref(),
            snapshot.appearance.secondary_accent_hex.as_deref(),
        ));
    }

    /// Sets the global default application font family (`None` restores the OS system UI font)
    /// and applies it live across every open window without restart.
    pub(crate) fn set_app_font_family(&self, family: Option<String>) {
        let cleaned = family
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty());
        self.update_settings(|s| s.appearance.font_family = cleaned);
    }

    /// Sets the global default base application font size in logical points (`8.0..=32.0`,
    /// default `14.0 pt`, supporting decimals such as `12.34`) and applies it live across every open
    /// window.
    pub(crate) fn set_app_font_size_pt(&self, size_pt: f32) {
        let normalized = normalize_font_size_pt(size_pt);
        self.update_settings(|s| s.appearance.font_size_pt = normalized);
    }

    /// Adjusts the global default base application font size by `delta_pt`.
    pub(crate) fn adjust_app_font_size_pt(&self, delta_pt: f32) {
        let cur = self.settings.with_untracked(|s| s.appearance.font_size_pt);
        self.set_app_font_size_pt(cur + delta_pt);
    }

    /// Resets global application typography back to the OS system UI font at `14 pt`.
    pub(crate) fn reset_app_typography(&self) {
        self.update_settings(|s| {
            s.appearance.font_family = None;
            s.appearance.font_size_pt = DEFAULT_APP_FONT_SIZE_PT;
        });
    }

    /// Switches the active OKLCH theme family immediately and persists it.
    pub(crate) fn set_theme_family(&self, family: ThemeFamily) {
        let resolved_mode = match family {
            ThemeFamily::StudioLight
            | ThemeFamily::QuietLight
            | ThemeFamily::WarmPaper
            | ThemeFamily::HighContrastLight => ThemeMode::Light,
            ThemeFamily::CinemaDark
            | ThemeFamily::QuietDark
            | ThemeFamily::OledBlack
            | ThemeFamily::MidnightSlate
            | ThemeFamily::HighContrastDark => ThemeMode::Dark,
        };
        self.update_settings(|s| {
            s.appearance.theme_mode = resolved_mode;
            s.appearance.theme_family = family;
        });
        let snapshot = self.settings.get_untracked();
        self.apply_active_theme(&snapshot);
    }

    /// Switches theme polarity mode (`System`, `Light`, `Dark`).
    pub(crate) fn set_theme_mode(&self, mode: ThemeMode) {
        self.update_settings(|s| {
            s.appearance.theme_mode = mode;
        });
        let snapshot = self.settings.get_untracked();
        self.apply_active_theme(&snapshot);
    }

    /// Switches the active UI locale (`en` or `ar`), flipping LTR/RTL live.
    pub(crate) fn set_ui_locale(&self, locale: UiLocale) {
        self.update_settings(|s| s.appearance.locale = locale.tag().to_owned());
        apply_locale(locale);
        self.locale.set(locale);
    }

    /// Switches the active v4 application icon (`RT_GROUP_ICON 1..=6`) live across windows and OS shell.
    pub(crate) fn set_app_icon(&self, style: AppIconStyle) {
        self.update_settings(|s| s.appearance.app_icon = style);
        let policy = if self.sync_shell_shortcuts.get_untracked() {
            ShellIconSyncPolicy::SyncOsShellShortcuts
        } else {
            ShellIconSyncPolicy::ProcessWindowsOnly
        };
        apply_icon_live(style, policy);
        self.status_toast
            .set(Some(format!("App icon updated to {}", style.label())));
    }

    /// Switches the active title-bar tab strip style (`1..=7`).
    pub(crate) fn set_tab_bar_style(&self, style: TabBarStyle) {
        self.update_settings(|s| s.appearance.tab_bar_style = style);
    }

    /// Sets tab border visibility.
    pub(crate) fn set_tab_borders(&self, enabled: bool) {
        self.update_settings(|s| s.appearance.tab_borders = enabled);
    }

    /// Updates caption button geometry, box frame, or color policy.
    pub(crate) fn set_caption_geometry(&self, geometry: CaptionGeometry) {
        self.update_settings(|s| s.appearance.caption_geometry = geometry);
    }

    /// Updates caption button box frame style.
    pub(crate) fn set_caption_box_style(&self, style: CaptionBoxStyle) {
        self.update_settings(|s| s.appearance.caption_box_style = style);
    }

    /// Updates caption button color policy.
    pub(crate) fn set_caption_color_policy(&self, policy: CaptionColorPolicy) {
        self.update_settings(|s| s.appearance.caption_color_policy = policy);
    }

    /// Toggles Monochrome vs Luminous Colors icon mode.
    pub(crate) fn set_icon_color_mode(&self, mode: IconColorMode) {
        self.update_settings(|s| s.appearance.icon_color_mode = mode);
    }

    /// Sets SVG icon size in logical pixels (`14..=36`).
    pub(crate) fn set_icon_size_px(&self, px_size: u16) {
        self.update_settings(|s| s.appearance.icon_size_px = px_size.clamp(14, 36));
    }

    /// Sets spacing density preference.
    pub(crate) fn set_density(&self, density: LayoutDensity) {
        self.update_settings(|s| s.appearance.density = density);
    }

    /// Cycles the left navigation sidebar across 3 clicks:
    /// `Expanded (user width) -> Rail (54 px icons only) -> Hidden (0 px) -> Expanded`.
    pub(crate) fn cycle_sidebar_mode(&self) {
        self.sidebar_mode.update(|mode| {
            *mode = match *mode {
                SidebarMode::Expanded => SidebarMode::Rail,
                SidebarMode::Rail => SidebarMode::Hidden,
                SidebarMode::Hidden => SidebarMode::Expanded,
            };
        });
    }

    /// Updates the live expanded left sidebar width during drag (`148..=360 px`), snapping smoothly
    /// to compact `Rail` mode when dragged below `96 px` and expanding back past `120 px`.
    pub(crate) fn set_sidebar_width_live(&self, width_px: f32) {
        if !width_px.is_finite() {
            return;
        }
        if width_px < 96.0 {
            self.sidebar_mode.set(SidebarMode::Rail);
            return;
        }
        if matches!(self.sidebar_mode.get_untracked(), SidebarMode::Rail) && width_px >= 120.0 {
            self.sidebar_mode.set(SidebarMode::Expanded);
        }
        let clamped = width_px.clamp(
            f32::from(MIN_SIDEBAR_WIDTH_PX),
            f32::from(MAX_SIDEBAR_WIDTH_PX),
        );
        self.sidebar_width_px.set(clamped);
    }

    /// Persists the current live left sidebar width into settings after a drag finishes.
    pub(crate) fn commit_sidebar_width(&self) {
        let width_u16 = (self.sidebar_width_px.get_untracked().round() as u16)
            .clamp(MIN_SIDEBAR_WIDTH_PX, MAX_SIDEBAR_WIDTH_PX);
        self.update_settings(|s| s.appearance.sidebar_width_px = width_u16);
    }

    /// Resets the left sidebar expanded width back to the default `192 px` and persists it.
    pub(crate) fn reset_sidebar_width(&self) {
        self.sidebar_mode.set(SidebarMode::Expanded);
        self.sidebar_width_px
            .set(f32::from(DEFAULT_SIDEBAR_WIDTH_PX));
        self.update_settings(|s| s.appearance.sidebar_width_px = DEFAULT_SIDEBAR_WIDTH_PX);
    }

    /// Switches the left sidebar Channels display between `List` and `Grid` and persists it.
    pub(crate) fn set_sidebar_channels_layout(&self, layout: SidebarChannelsLayout) {
        self.update_settings(|s| s.appearance.sidebar_channels_layout = layout);
    }

    /// Sets the number of channel avatar columns per row in the sidebar Channels grid (`2..=5`).
    pub(crate) fn set_sidebar_channels_grid_columns(&self, cols: u8) {
        let clamped = cols.clamp(
            MIN_SIDEBAR_CHANNELS_GRID_COLUMNS,
            MAX_SIDEBAR_CHANNELS_GRID_COLUMNS,
        );
        self.update_settings(|s| s.appearance.sidebar_channels_grid_columns = clamped);
    }

    /// Returns the currently configured sidebar Channels grid column count (`2..=5`).
    #[must_use]
    pub(crate) fn sidebar_channels_grid_columns(&self) -> u8 {
        self.settings.with(|s| {
            let raw = s.appearance.sidebar_channels_grid_columns;
            if raw == 0 {
                DEFAULT_SIDEBAR_CHANNELS_GRID_COLUMNS
            } else {
                raw.clamp(
                    MIN_SIDEBAR_CHANNELS_GRID_COLUMNS,
                    MAX_SIDEBAR_CHANNELS_GRID_COLUMNS,
                )
            }
        })
    }

    /// Returns the currently active UI layout style (`CinemaModern` default or `ClassicDesktop`).
    #[must_use]
    pub(crate) fn ui_layout_style(&self) -> UiLayoutStyle {
        self.settings.with(|s| s.appearance.ui_layout_style)
    }

    /// Switches the active UI layout style live and persists it to settings.
    pub(crate) fn set_ui_layout_style(&self, style: UiLayoutStyle) {
        self.update_settings(|s| s.appearance.ui_layout_style = style);
        self.status_toast
            .set(Some(format!("UI Style: {}", style.display_name())));
    }

    /// Toggles live between `UiLayoutStyle::CinemaModern` and `UiLayoutStyle::ClassicDesktop`.
    pub(crate) fn toggle_ui_layout_style(&self) {
        let next = match self
            .settings
            .with_untracked(|s| s.appearance.ui_layout_style)
        {
            UiLayoutStyle::CinemaModern => UiLayoutStyle::ClassicDesktop,
            UiLayoutStyle::ClassicDesktop => UiLayoutStyle::CinemaModern,
        };
        self.set_ui_layout_style(next);
    }

    /// Toggles the right Watch Context Drawer completely open or hidden (`0 px`).
    pub(crate) fn toggle_context_drawer(&self) {
        let next = !self.context_drawer_open.get_untracked();
        self.context_drawer_open.set(next);
    }

    /// Updates the right Watch Context Drawer width (`220..=640 px`), or snaps it completely
    /// hidden (`context_drawer_open = false`) when dragged narrower than `150 px`.
    pub(crate) fn set_context_drawer_width(&self, width_px: f32) {
        if width_px < 150.0 {
            self.context_drawer_open.set(false);
            self.context_drawer_width_px.set(340.0);
        } else {
            let clamped = width_px.clamp(220.0, 640.0);
            if !self.context_drawer_open.get_untracked() {
                self.context_drawer_open.set(true);
            }
            self.context_drawer_width_px.set(clamped);
        }
    }

    /// Resets the right Watch Context Drawer to its default `340 px` width and opens it.
    pub(crate) fn reset_context_drawer_width(&self) {
        self.context_drawer_width_px.set(340.0);
        self.context_drawer_open.set(true);
    }

    /// Toggles Focus Mode (hides recommendations, comments, and live chat).
    pub(crate) fn toggle_focus_mode(&self) {
        let next = !self.focus_mode.get_untracked();
        self.focus_mode.set(next);
        self.status_toast.set(Some(if next {
            "Focus Mode enabled".to_owned()
        } else {
            "Focus Mode disabled".to_owned()
        }));
    }

    /// Navigates the active tab to `route`, recording its previous route on the Back stack.
    pub(crate) fn navigate(&self, route: AppRoute) {
        let active_id = self.active_tab_id.get_untracked();
        let next_title = route.default_title();
        let entering_watch = matches!(route, AppRoute::Watch(_));
        let entering_explore = matches!(route, AppRoute::Explore);
        if !entering_watch && self.is_fullscreen_untracked() {
            self.exit_fullscreen();
        }
        if entering_watch {
            self.mini_player_open.set(false);
        }
        self.active_enhancement_popover
            .set(EnhancementPopover::None);
        self.watch_scrolled_past_stage.set(false);
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id)
                && tab.route != route
            {
                let prev = std::mem::replace(&mut tab.route, route);
                tab.back_stack.push(prev);
                tab.forward_stack.clear();
                tab.title = next_title;
            }
        });
        if entering_explore
            && !self.is_in_memory
            && self.explore_items.with_untracked(Vec::is_empty)
            && !self.explore_loading.get_untracked()
        {
            self.refresh_explore();
        }
    }

    /// Resolves a human-readable workspace tab title for `route` using known channels,
    /// playlists, and video metadata before falling back to raw route IDs.
    #[must_use]
    pub(crate) fn resolve_route_title(&self, route: &AppRoute) -> String {
        match route {
            AppRoute::Channel(cid) => self
                .active_channel
                .with_untracked(|ch| {
                    ch.as_ref()
                        .filter(|d| &d.summary.id == cid && !d.summary.name.trim().is_empty())
                        .map(|d| d.summary.name.clone())
                })
                .or_else(|| {
                    self.subscriptions.with_untracked(|subs| {
                        subs.iter()
                            .find(|s| &s.channel_id == cid && !s.channel_name.trim().is_empty())
                            .map(|s| s.channel_name.clone())
                    })
                })
                .unwrap_or_else(|| route.default_title()),
            AppRoute::RemotePlaylist(pid) => self
                .remote_playlist_summary
                .with_untracked(|s| {
                    s.as_ref()
                        .filter(|p| &p.id == pid && !p.title.trim().is_empty())
                        .map(|p| p.title.clone())
                })
                .unwrap_or_else(|| route.default_title()),
            AppRoute::Watch(vid) => self
                .watch_video
                .with_untracked(|v| {
                    v.as_ref()
                        .filter(|d| &d.summary.id == vid && !d.summary.title.trim().is_empty())
                        .map(|d| d.summary.title.clone())
                })
                .unwrap_or_else(|| route.default_title()),
            _ => route.default_title(),
        }
    }

    /// Navigates Back within the active tab's history.
    pub(crate) fn go_back(&self) {
        let active_id = self.active_tab_id.get_untracked();
        let next_route = self.tabs.with_untracked(|tabs| {
            tabs.iter()
                .find(|t| t.id == active_id)
                .and_then(|t| t.back_stack.last().cloned())
        });
        let resolved_title = next_route.as_ref().map(|r| self.resolve_route_title(r));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id)
                && let Some(prev) = tab.back_stack.pop()
            {
                let cur = std::mem::replace(&mut tab.route, prev);
                tab.forward_stack.push(cur);
                tab.title = resolved_title
                    .clone()
                    .unwrap_or_else(|| tab.route.default_title());
            }
        });
    }

    /// Navigates Forward within the active tab's history.
    pub(crate) fn go_forward(&self) {
        let active_id = self.active_tab_id.get_untracked();
        let next_route = self.tabs.with_untracked(|tabs| {
            tabs.iter()
                .find(|t| t.id == active_id)
                .and_then(|t| t.forward_stack.last().cloned())
        });
        let resolved_title = next_route.as_ref().map(|r| self.resolve_route_title(r));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id)
                && let Some(next) = tab.forward_stack.pop()
            {
                let cur = std::mem::replace(&mut tab.route, next);
                tab.back_stack.push(cur);
                tab.title = resolved_title
                    .clone()
                    .unwrap_or_else(|| tab.route.default_title());
            }
        });
    }

    /// Opens a new tab at `route`, optionally focusing it immediately.
    pub(crate) fn open_tab(&self, route: AppRoute, title: Option<String>, focus: bool) {
        let seq = self.alloc_seq();
        let Ok(id) = TabId::try_new(format!("tab-{seq}")) else {
            return;
        };
        let label = title.unwrap_or_else(|| route.default_title());
        let tab = WorkspaceTab {
            id: id.clone(),
            route,
            title: label,
            group: None,
            pinned: false,
            playing_audio: false,
            muted: false,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
        };
        self.tabs.update(|tabs| tabs.push(tab));
        if focus {
            self.active_tab_id.set(id);
        }
    }

    /// Closes tab `tab_id` and pushes it to `closed_tabs`. When `tab_id` is the sole remaining
    /// tab, resets it cleanly back to the active workspace home route instead of closing the window.
    pub(crate) fn close_tab(&self, tab_id: &TabId) {
        let mut next_active: Option<TabId> = None;
        let mut removed_tab: Option<WorkspaceTab> = None;
        let mut closed_watch = false;
        let home_route = if self.is_local_workspace_untracked() {
            AppRoute::LocalMedia
        } else {
            AppRoute::Subscriptions
        };
        let home_title = if matches!(home_route, AppRoute::LocalMedia) {
            "Local Media".to_owned()
        } else {
            self.tr("nav.subscriptions").to_string()
        };

        self.tabs.update(|tabs| {
            if tabs.len() <= 1 {
                if let Some(only) = tabs.first_mut()
                    && &only.id == tab_id
                    && !only.pinned
                    && only.route != home_route
                {
                    closed_watch = matches!(only.route, AppRoute::Watch(_));
                    removed_tab = Some(only.clone());
                    only.route = home_route.clone();
                    only.title = home_title.clone();
                    only.playing_audio = false;
                    only.muted = false;
                }
                return;
            }
            if let Some(idx) = tabs.iter().position(|t| &t.id == tab_id) {
                let removed = tabs.remove(idx);
                closed_watch = matches!(removed.route, AppRoute::Watch(_));
                removed_tab = Some(removed);
                let fallback = idx.min(tabs.len() - 1);
                next_active = Some(tabs[fallback].id.clone());
            }
        });
        if let Some(tab) = removed_tab {
            self.closed_tabs.update(|stack| stack.push(tab));
        }
        if self.active_tab_id.get_untracked() == *tab_id
            && let Some(next) = next_active
        {
            self.active_tab_id.set(next);
        }
        if closed_watch
            && !matches!(self.current_route_untracked(), AppRoute::Watch(_))
            && let Some(engine) = self.mpv_engine_arc()
        {
            let _ = engine.pause();
            self.playback.update(|p| p.state = PlaybackState::Paused);
            self.sync_sleep_inhibitor();
        }
    }

    /// Closes all non-pinned tabs except `keep_tab_id`, pushing them onto `closed_tabs`.
    pub(crate) fn close_other_tabs(&self, keep_tab_id: &TabId) {
        let mut removed = Vec::new();
        self.tabs.update(|tabs| {
            let mut kept = Vec::with_capacity(tabs.len());
            for tab in tabs.drain(..) {
                if &tab.id == keep_tab_id || tab.pinned {
                    kept.push(tab);
                } else {
                    removed.push(tab);
                }
            }
            *tabs = kept;
        });
        if !removed.is_empty() {
            self.closed_tabs.update(|stack| stack.extend(removed));
        }
        self.active_tab_id.set(keep_tab_id.clone());
    }

    /// Reopens the most recently closed tab (`Ctrl+Shift+T`).
    pub(crate) fn reopen_closed_tab(&self) {
        let mut popped = None;
        self.closed_tabs.update(|stack| popped = stack.pop());
        if let Some(tab) = popped {
            let id = tab.id.clone();
            self.tabs.update(|tabs| tabs.push(tab));
            self.active_tab_id.set(id);
        }
    }

    /// Duplicates the active tab.
    pub(crate) fn duplicate_active_tab(&self) {
        let active_id = self.active_tab_id.get_untracked();
        let existing = self
            .tabs
            .with_untracked(|tabs| tabs.iter().find(|t| t.id == active_id).cloned());
        if let Some(tab) = existing {
            self.open_tab(tab.route, Some(tab.title), true);
        }
    }

    /// Toggles pin state for `tab_id`.
    pub(crate) fn toggle_pin_tab(&self, tab_id: &TabId) {
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| &t.id == tab_id) {
                tab.pinned = !tab.pinned;
            }
        });
    }

    /// Toggles mute state for `tab_id`.
    pub(crate) fn toggle_mute_tab(&self, tab_id: &TabId) {
        let mut is_active_muted = None;
        let active_id = self.active_tab_id.get_untracked();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| &t.id == tab_id) {
                tab.muted = !tab.muted;
                if tab.id == active_id {
                    is_active_muted = Some(tab.muted);
                }
            }
        });
        if let Some(muted) = is_active_muted {
            self.playback.update(|snap| {
                snap.mute = if muted {
                    MuteMode::Muted
                } else {
                    MuteMode::Unmuted
                };
            });
            if let Some(engine) = self.mpv_engine_arc() {
                let _ = engine.set_muted(muted);
            }
        }
    }

    /// Handles submitting text or a direct media URL into the Zone 2 omnibar.
    pub(crate) fn submit_omnibar(&self, raw_input: &str) {
        let trimmed = raw_input.trim();
        if trimmed.is_empty() {
            return;
        }
        self.omnibar_text.set(trimmed.to_owned());

        if trimmed.starts_with('#') && trimmed.len() > 1 && !trimmed.contains(' ') {
            self.open_hashtag(trimmed.to_owned());
            return;
        }

        if let Ok(target) = parse_deep_link(trimmed) {
            match target {
                DeepLinkTarget::Watch {
                    video_id,
                    start_secs,
                } => {
                    self.open_watch_by_id(video_id, None, start_secs.unwrap_or(0));
                    return;
                }
                DeepLinkTarget::Channel(channel_id) => {
                    self.open_channel(channel_id, None);
                    return;
                }
                DeepLinkTarget::ChannelHandle(handle) => {
                    self.execute_search(&handle);
                    return;
                }
                DeepLinkTarget::Playlist(playlist_id) => {
                    self.open_remote_playlist(playlist_id);
                    return;
                }
                DeepLinkTarget::Search(query) => {
                    self.execute_search(&query);
                    return;
                }
                DeepLinkTarget::LocalFile(path) => {
                    self.play_local_file_path(&path);
                    return;
                }
                DeepLinkTarget::ExternalMediaUrl(url) => {
                    self.open_external_media_url(url);
                    return;
                }
            }
        }

        self.execute_search(trimmed);
    }

    /// Runs live YouTube search via `ExtractionRouter::search` on a background thread (with local
    /// SQLite FTS5 / cached fallback when offline), or deterministic local search in test mode.
    pub(crate) fn execute_search(&self, query: &str) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut filters = self.search_filters.get_untracked();
        let parental_safe = self
            .settings
            .with_untracked(|s| s.parental.family_friendly_only);
        filters.family_safe_only = parental_safe;

        if self.settings.with_untracked(|s| s.remember_search_history) {
            let now = unix_now();
            self.search_history.update(|hist| {
                hist.retain(|h| !h.query.eq_ignore_ascii_case(trimmed));
                hist.insert(
                    0,
                    SearchHistoryEntry {
                        query: trimmed.to_owned(),
                        updated_at_unix: now,
                    },
                );
                hist.truncate(25);
            });
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.record_search_query(trimmed, now);
                }
            });
        }

        let local_items = self.collect_local_search_items(trimmed, &filters);

        if self.is_in_memory {
            self.is_searching.set(false);
            self.search_error.set(None);
            self.search_results.set(SearchResults {
                query: if parental_safe {
                    format!("{trimmed} (Family-Safe)")
                } else {
                    trimmed.to_owned()
                },
                items: local_items,
                continuation: None,
            });
            self.navigate(AppRoute::Search(trimmed.to_owned()));
            return;
        }

        let generation = self.search_gen.get_untracked().wrapping_add(1);
        self.search_gen.set(generation);
        self.is_searching.set(true);
        self.search_error.set(None);
        // Surface instant local FTS5 / library matches in < 5 ms while live search runs in parallel.
        self.search_results.set(SearchResults {
            query: trimmed.to_owned(),
            items: local_items.clone(),
            continuation: None,
        });
        self.navigate(AppRoute::Search(trimmed.to_owned()));

        let Some(router) = self.router_arc() else {
            self.is_searching.set(false);
            self.search_error
                .set(Some("Extraction router unavailable.".to_owned()));
            self.search_results.set(SearchResults {
                query: trimmed.to_owned(),
                items: local_items,
                continuation: None,
            });
            return;
        };

        let query_owned = trimmed.to_owned();
        let hide_shorts = self.settings.with_untracked(|s| {
            s.distraction.hide_shorts
                || matches!(
                    s.player.enhancements.shorts_behavior,
                    ShortsBehavior::HideCompletely
                )
        });
        let this = *self;
        self.spawn_on_root(async move {
            let q_bg = query_owned.clone();
            let f_bg = filters.clone();
            let outcome = blocking(move || router.search(&q_bg, &f_bg, None)).await;
            if this.search_gen.get_untracked() != generation {
                return;
            }
            this.is_searching.set(false);
            match outcome {
                Ok(Ok(mut results)) => {
                    if hide_shorts {
                        results.items.retain(|item| {
                            !matches!(
                                item,
                                SearchResultItem::Video(v) if matches!(v.kind, FeedKind::Shorts)
                            )
                        });
                    }
                    // Index discovered video titles into local SQLite FTS5 for instant future recall.
                    this.db.with(|db| {
                        if let Some(store) = db.borrow().as_ref() {
                            for item in &results.items {
                                if let SearchResultItem::Video(v) = item {
                                    let _ = store.index_fts_entry(
                                        "video",
                                        v.id.as_str(),
                                        &v.title,
                                        &v.channel_name,
                                    );
                                }
                            }
                        }
                    });
                    if parental_safe {
                        results.query = format!("{query_owned} (Family-Safe)");
                    }
                    this.search_error.set(None);
                    this.search_results.set(results);
                }
                Ok(Err(err)) => {
                    this.search_error.set(Some(err.to_string()));
                    this.search_results.set(SearchResults {
                        query: query_owned,
                        items: local_items,
                        continuation: None,
                    });
                }
                Err(join_err) => {
                    this.search_error
                        .set(Some(format!("Search worker interrupted: {join_err}")));
                    this.search_results.set(SearchResults {
                        query: query_owned,
                        items: local_items,
                        continuation: None,
                    });
                }
            }
        });
    }

    fn collect_local_search_items(
        &self,
        trimmed: &str,
        filters: &SearchFilters,
    ) -> Vec<SearchResultItem> {
        let lower = trimmed.to_ascii_lowercase();
        let mut items = Vec::new();
        if matches!(
            filters.kind,
            SearchTypeFilter::All | SearchTypeFilter::Video | SearchTypeFilter::Shorts
        ) {
            self.feed_items.with_untracked(|feed| {
                for entry in feed {
                    if matches!(filters.kind, SearchTypeFilter::Shorts)
                        && !matches!(entry.video.kind, FeedKind::Shorts)
                    {
                        continue;
                    }
                    if matches!(filters.kind, SearchTypeFilter::Video)
                        && matches!(entry.video.kind, FeedKind::Shorts)
                    {
                        continue;
                    }
                    if matches!(filters.duration, SearchDurationFilter::Short)
                        && entry.video.duration_secs.unwrap_or(999) >= 240
                    {
                        continue;
                    }
                    if matches!(filters.duration, SearchDurationFilter::Medium) {
                        let d = entry.video.duration_secs.unwrap_or(0);
                        if !(240..=1200).contains(&d) {
                            continue;
                        }
                    }
                    if matches!(filters.duration, SearchDurationFilter::Long)
                        && entry.video.duration_secs.unwrap_or(0) <= 1200
                    {
                        continue;
                    }
                    let matched = entry.video.title.to_ascii_lowercase().contains(&lower)
                        || entry
                            .video
                            .channel_name
                            .to_ascii_lowercase()
                            .contains(&lower);
                    if matched {
                        items.push(SearchResultItem::Video(entry.video.clone()));
                    }
                }
            });
        }

        if matches!(
            filters.kind,
            SearchTypeFilter::All | SearchTypeFilter::Video | SearchTypeFilter::Shorts
        ) {
            let mut seen_video_ids: std::collections::HashSet<String> = items
                .iter()
                .filter_map(|item| match item {
                    SearchResultItem::Video(v) => Some(v.id.as_str().to_owned()),
                    _ => None,
                })
                .collect();

            // Recall local Watch History entries in < 1 ms.
            self.history.with_untracked(|hist| {
                for entry in hist {
                    if seen_video_ids.contains(entry.video.id.as_str()) {
                        continue;
                    }
                    if entry.video.title.to_ascii_lowercase().contains(&lower)
                        || entry
                            .video
                            .channel_name
                            .to_ascii_lowercase()
                            .contains(&lower)
                    {
                        seen_video_ids.insert(entry.video.id.as_str().to_owned());
                        items.push(SearchResultItem::Video(entry.video.clone()));
                    }
                }
            });

            // Query local SQLite FTS5 index in < 2 ms for previously discovered videos.
            if let Some(fts_query) = build_fts_match_query(trimmed) {
                self.db.with(|db| {
                    if let Some(store) = db.borrow().as_ref()
                        && let Ok(hits) = store.search_fts(&fts_query, 12)
                    {
                        for (kind_tag, entity_id, hit_title) in hits {
                            if kind_tag != "video" || seen_video_ids.contains(&entity_id) {
                                continue;
                            }
                            if let Ok(vid) = VideoId::try_new(entity_id.clone()) {
                                seen_video_ids.insert(entity_id);
                                let fallback_ch = ChannelId::try_new("UC0000000001")
                                    .unwrap_or_else(|_| unreachable!());
                                items.push(SearchResultItem::Video(VideoSummary {
                                    id: vid.clone(),
                                    title: hit_title,
                                    channel_id: fallback_ch,
                                    channel_name: "Saved Library Match".to_owned(),
                                    duration_secs: None,
                                    view_count: None,
                                    published_unix: None,
                                    thumbnail_url: Some(format!(
                                        "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                                        vid.as_str()
                                    )),
                                    kind: FeedKind::Videos,
                                    is_live: false,
                                    is_upcoming: false,
                                }));
                            }
                        }
                    }
                });
            }
        }

        if matches!(
            filters.kind,
            SearchTypeFilter::All | SearchTypeFilter::Channel
        ) {
            self.subscriptions.with_untracked(|subs| {
                for sub in subs {
                    if sub.channel_name.to_ascii_lowercase().contains(&lower) {
                        items.push(SearchResultItem::Channel(ChannelSummary {
                            id: sub.channel_id.clone(),
                            name: sub.channel_name.clone(),
                            handle: None,
                            avatar_url: sub.avatar_url.clone(),
                            subscriber_count: sub.subscriber_count,
                            is_verified: true,
                        }));
                    }
                }
            });
        }

        if matches!(
            filters.kind,
            SearchTypeFilter::All | SearchTypeFilter::Playlist
        ) {
            self.playlists.with_untracked(|pls| {
                for pl in pls {
                    if pl.title.to_ascii_lowercase().contains(&lower) {
                        items.push(SearchResultItem::Playlist(pl.clone()));
                    }
                }
            });
        }

        self.db.with(|db| {
            let fts_query = format!("\"{}\"", trimmed.replace('"', ""));
            if let Some(store) = db.borrow().as_ref()
                && let Ok(hits) = store.search_fts(&fts_query, 10)
            {
                log::debug!(
                    "SQLite FTS5 returned {} local hits for `{trimmed}`",
                    hits.len()
                );
            }
        });
        items
    }

    /// Loads live Trending or Popular videos into the Explore view on a background thread.
    pub(crate) fn refresh_explore(&self) {
        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let active_tab = self.explore_tab.get_untracked();
        let active_category = self.explore_category.get_untracked();
        let region = self
            .settings
            .with_untracked(|s| s.general.region.trim().to_owned());
        let region_opt = (!region.is_empty()).then_some(region);
        let hide_shorts = self.settings.with_untracked(|s| {
            s.distraction.hide_shorts
                || matches!(
                    s.player.enhancements.shorts_behavior,
                    ShortsBehavior::HideCompletely
                )
        });
        let request_gen = self.explore_generation.get_untracked().wrapping_add(1);
        self.explore_generation.set(request_gen);
        self.explore_loading.set(true);
        self.explore_error.set(None);
        let this = *self;
        self.spawn_on_root(async move {
            let outcome = blocking(move || {
                router.fetch_explore(
                    active_category,
                    region_opt.as_deref(),
                    active_tab == ExploreTab::Popular,
                )
            })
            .await;
            if this.explore_generation.get_untracked() != request_gen {
                return;
            }
            this.explore_loading.set(false);
            match outcome {
                Ok(Ok(mut items)) => {
                    if hide_shorts {
                        items.retain(|v| !matches!(v.kind, FeedKind::Shorts));
                    }
                    let ids: Vec<VideoId> = items.iter().take(24).map(|v| v.id.clone()).collect();
                    this.explore_items.set(items);
                    this.explore_error.set(None);
                    this.prefetch_dearrow_for_videos(&ids);
                }
                Ok(Err(err)) => {
                    this.explore_error.set(Some(err.to_string()));
                }
                Err(err) => {
                    this.explore_error
                        .set(Some(format!("Explore fetch interrupted: {err}")));
                }
            }
        });
    }

    /// Opens a video on the Watch stage from a [`VideoSummary`] card (redirecting Shorts cleanly
    /// into the full Watch stage when `shorts_behavior == RedirectToWatchPlayer`).
    pub(crate) fn open_watch(&self, summary: VideoSummary) {
        let video_id = summary.id.clone();
        if self.is_in_memory {
            let title = summary.title.clone();
            let mut details = build_test_video_details(video_id.clone(), Some(title));
            details.summary = summary;
            let related: Vec<VideoSummary> = self.feed_items.with_untracked(|items| {
                items
                    .iter()
                    .filter(|item| item.video.id != video_id)
                    .map(|item| item.video.clone())
                    .take(6)
                    .collect()
            });
            details.related = related;
            self.mount_test_watch_session(details, 0);
            return;
        }
        let mut initial = placeholder_video_details(video_id, Some(summary.title.clone()));
        initial.summary = summary;
        self.mount_live_watch_session(initial, 0);
    }

    /// Opens a video on the Watch stage by [`VideoId`] with an optional start offset.
    pub(crate) fn open_watch_by_id(
        &self,
        video_id: VideoId,
        title_override: Option<String>,
        start_secs: u64,
    ) {
        if self.is_in_memory {
            if let Some(existing) = self.feed_items.with_untracked(|items| {
                items
                    .iter()
                    .find(|item| item.video.id == video_id)
                    .map(|item| item.video.clone())
            }) {
                let mut details = build_test_video_details(video_id, Some(existing.title.clone()));
                details.summary = existing;
                self.mount_test_watch_session(details, start_secs);
                return;
            }
            let details = build_test_video_details(video_id, title_override);
            self.mount_test_watch_session(details, start_secs);
            return;
        }

        let initial = placeholder_video_details(video_id, title_override);
        self.mount_live_watch_session(initial, start_secs);
    }

    /// Retries stream resolution and playback for the active video on the Watch stage.
    pub(crate) fn retry_active_watch(&self) {
        if let Some(details) = self.watch_video.get_untracked() {
            let pos = self.playback_pos_secs.get_untracked().max(0.0) as u64;
            self.mount_live_watch_session(details, pos);
        }
    }

    /// Mounts a real live video session: resolves streams + details + comments + opt-in
    /// SponsorBlock/DeArrow/RYD/transcripts on background threads and drives pure-native
    /// `libmpv` Direct2D playback directly with zero browser subprocesses.
    fn mount_live_watch_session(&self, initial: VideoDetails, start_secs: u64) {
        let video_id = initial.summary.id.clone();

        // Enforce Parental Controls allowed_video_ids whitelist when locked and configured.
        if !self.parental_unlocked.get_untracked() && self.parental_has_passphrase.get_untracked() {
            let allowed = self
                .settings
                .with_untracked(|s| s.parental.allowed_video_ids.clone());
            if !allowed.is_empty() && !allowed.iter().any(|id| id.trim() == video_id.as_str()) {
                self.status_toast.set(Some(
                    "Video is blocked by Parental Controls whitelist.".to_owned(),
                ));
                return;
            }
        }

        // Push previous video onto watch_history_stack for Shift+P Previous Video navigation.
        if let Some(prev) = self.watch_video.get_untracked()
            && prev.summary.id != video_id
        {
            self.watch_history_stack.update(|stack| {
                stack.push(prev.summary);
                if stack.len() > 32 {
                    let drop_n = stack.len() - 32;
                    stack.drain(0..drop_n);
                }
            });
        }

        self.cancel_autoplay_next();
        let title = initial.summary.title.clone();
        let generation = self.watch_gen.get_untracked().wrapping_add(1);
        self.watch_gen.set(generation);
        self.cancel_telemetry_ticks();

        let mut player_settings = self.settings.with_untracked(|s| s.player.clone());
        let ch_override = self.get_channel_override(&initial.summary.channel_id);
        if let Some(rate) = ch_override.playback_rate {
            player_settings.default_playback_rate =
                rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE);
        }
        let enh = &player_settings.enhancements;
        let should_autoplay = match enh.autoplay_policy {
            AutoplayPolicy::PreventAutoplay => false,
            AutoplayPolicy::PlayAlways | AutoplayPolicy::PauseInBackgroundTabs => {
                player_settings.autoplay_videos
            }
        };
        let effective_engine = player_settings.engine;

        if enh.cinema.auto_enable_on_play && should_autoplay {
            self.update_settings(|s| s.player.enhancements.cinema.enabled = true);
        }

        // Record in local Watch History (and SQLite WAL) when enabled and not `Never`.
        let progress_mode = self.settings.with_untracked(|s| s.watched_progress_mode);
        if self.settings.with_untracked(|s| s.remember_history) {
            let saved_progress = if matches!(progress_mode, WatchedProgressMode::Never) {
                0
            } else {
                start_secs
            };
            let entry = HistoryEntry {
                video: initial.summary.clone(),
                progress_secs: saved_progress,
                watched_at_unix: unix_now(),
                last_playlist_id: None,
            };
            self.record_history_entry(entry);
        }

        // Load persisted timestamped Study Notes for this video from SQLite v3.
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref()
                && let Ok(notes) = store.list_study_notes(Some(&video_id))
            {
                self.study_notes.set(notes);
            }
        });

        self.last_history_saved_secs.set(start_secs);
        self.sponsor_muted_active.set(false);
        self.sponsor_tracker.with(|cell| {
            cell.borrow_mut().reset_for_video(Vec::new());
        });
        self.watch_video.set(Some(initial.clone()));
        self.watch_manifest.set(None);
        self.watch_loading.set(true);
        self.watch_error.set(None);
        self.watch_transport_mode.set("loading".to_owned());
        self.active_audio_track_id.set("auto".to_owned());
        self.active_caption_lang.set(None);
        self.watch_heatmap.set(Vec::new());
        self.watch_storyboard.set(None);
        self.native_telemetry
            .set(NativePlaybackTelemetry::default());
        self.sponsor_segments.set(Vec::new());
        self.skipped_toast.set(None);
        self.sponsor_prompt.set(None);
        self.sponsor_highlight_secs.set(None);
        self.sponsor_submit_status.set(None);
        self.dearrow.set(None);
        self.dislike_stats.set(None);
        self.transcript_cues.set(Vec::new());
        self.comments.set(Vec::new());
        self.comments_continuation.set(None);
        self.comment_replies.set(HashMap::new());
        self.live_chat.set(Vec::new());
        self.live_chat_continuation.set(None);
        self.share_qr_data_uri.set(None);
        self.show_original_title.set(false);
        self.description_expanded.set(enh.auto_expand_description);
        self.watch_looping.set(enh.loop_video_default);
        self.watch_ab_repeats.set(None);
        self.active_enhancement_popover
            .set(EnhancementPopover::None);
        self.watch_scrolled_past_stage.set(false);
        self.captions_enabled
            .set(player_settings.captions_by_default);
        if !self.is_fullscreen_untracked() {
            self.viewing_mode.set(player_settings.default_viewing_mode);
        }

        let initial_snap = PlaybackSnapshot {
            engine: effective_engine,
            video_id: Some(video_id.clone()),
            state: if should_autoplay {
                PlaybackState::Buffering
            } else {
                PlaybackState::Paused
            },
            position_secs: start_secs as f64,
            duration_secs: initial.summary.duration_secs.map(|d| d as f64),
            buffered_secs: start_secs as f64,
            volume: player_settings.default_volume,
            mute: MuteMode::Unmuted,
            playback_rate: player_settings.default_playback_rate,
            active_quality: player_settings.default_quality,
            ab_loop: None,
        };
        self.playback_pos_secs.set(start_secs as f64);
        self.playback_buffered_secs.set(start_secs as f64);
        self.playback_duration_secs
            .set(initial.summary.duration_secs.map(|d| d as f64));
        self.playback.set(initial_snap);
        self.publish_os_media_session(&initial.summary.title, &initial.summary.channel_name);
        self.sync_sleep_inhibitor();

        // Mark active tab as playing audio and navigate cleanly.
        let pause_others = enh.pause_other_tabs_on_play;
        let active_id = self.active_tab_id.get_untracked();
        self.tabs.update(|tabs| {
            for tab in tabs.iter_mut() {
                if tab.id == active_id {
                    tab.playing_audio = should_autoplay;
                } else if pause_others {
                    tab.playing_audio = false;
                }
            }
        });
        self.navigate(AppRoute::Watch(video_id.clone()));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                tab.title = title.clone();
            }
        });

        let Some(router) = self.router_arc() else {
            self.watch_loading.set(false);
            self.watch_error
                .set(Some("Extraction router unavailable.".to_owned()));
            return;
        };

        let hub = self.enrichment_arc();
        let enrichment_settings = self.settings.with_untracked(|s| s.enrichment.clone());
        let proxy_settings = self.settings.with_untracked(|s| s.proxy.clone());
        let this = *self;

        // 1A. PRIORITY CRITICAL PATH: Resolve playable streams directly and start libmpv immediately.
        let router_streams = Arc::clone(&router);
        let hub_transcript = Arc::clone(&hub);
        let vid_streams = video_id.clone();
        let initial_title = title.clone();
        let proxy_transcript = proxy_settings.clone();
        let load_player_settings = player_settings.clone();
        self.spawn_on_root(async move {
            let vid_bg = vid_streams.clone();
            let outcome = blocking(move || router_streams.resolve_streams(&vid_bg)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            this.watch_loading.set(false);

            match outcome {
                Ok(Ok(manifest)) => {
                    this.watch_storyboard
                        .set(manifest.storyboard.clone().map(StoryboardCalculator::new));
                    this.watch_manifest.set(Some(manifest.clone()));
                    this.watch_error.set(None);

                    let current_ps = load_player_settings;
                    if matches!(current_ps.engine, PlayerEngineKind::External) {
                        this.watch_transport_mode.set("external".to_owned());
                        this.launch_active_in_external_player(current_ps.external_player);
                    } else if let Some(engine) = this.mpv_engine_arc() {
                        let m_bg = manifest.clone();
                        let ps_bg = current_ps;
                        let audio_only = this.audio_only.get_untracked();
                        let looping = this.watch_looping.get_untracked();
                        let start_f = start_secs as f64;
                        let eng_load = Arc::clone(&engine);
                        let packs_fallback = this.packs_dir.with(|dir| dir.clone());
                        let load_res = blocking(move || {
                            if eng_load.ensure_initialized().is_err() {
                                let _ = eng_load.reload_runtime(None, Some(packs_fallback));
                            }
                            eng_load.load_manifest_with_autoplay(
                                &m_bg,
                                &ps_bg,
                                start_f,
                                audio_only,
                                looping,
                                should_autoplay,
                            )
                        })
                        .await;
                        if this.watch_gen.get_untracked() != generation {
                            return;
                        }
                        let ready = engine.is_available();
                        this.libmpv_available.set(ready);
                        this.libmpv_init_error.set(engine.init_error());
                        if ready {
                            this.audio_output_devices
                                .set(engine.list_audio_device_entries());
                        }
                        match load_res {
                            Ok(Ok(())) => {
                                this.watch_transport_mode.set("libmpv Direct2D".to_owned());
                                this.watch_error.set(None);
                                this.playback.update(|snap| {
                                    snap.state = if should_autoplay {
                                        PlaybackState::Buffering
                                    } else {
                                        PlaybackState::Paused
                                    };
                                });
                                this.sync_sleep_inhibitor();
                                this.prefetch_next_queued_stream();
                                if should_autoplay {
                                    this.schedule_telemetry_tick();
                                } else {
                                    this.poll_native_telemetry_once();
                                }
                            }
                            Ok(Err(err)) => {
                                if !ready {
                                    this.watch_transport_mode.set("libmpv missing".to_owned());
                                    this.playback
                                        .update(|snap| snap.state = PlaybackState::Paused);
                                } else {
                                    this.watch_transport_mode.set("error".to_owned());
                                    this.watch_error
                                        .set(Some(format!("Native playback failed: {err}")));
                                    this.playback
                                        .update(|snap| snap.state = PlaybackState::Failed);
                                }
                            }
                            Err(join_err) => {
                                this.watch_error
                                    .set(Some(format!("Playback loader interrupted: {join_err}")));
                            }
                        }
                    } else {
                        this.watch_transport_mode.set("libmpv missing".to_owned());
                        this.playback
                            .update(|snap| snap.state = PlaybackState::Paused);
                    }

                    // Fetch live caption transcript from the first resolved caption track if available.
                    if let Some(track) = manifest.captions.first() {
                        let cap_url = track.url.clone();
                        let cap_lang = track.language_code.clone();
                        let vid_t = vid_streams.clone();
                        let title_t = this
                            .watch_video
                            .with_untracked(|v| v.as_ref().map(|d| d.summary.title.clone()))
                            .unwrap_or(initial_title);
                        let proxy_opt = proxy_transcript.enabled.then_some(proxy_transcript);
                        this.spawn_on_root(async move {
                            let res = blocking(move || {
                                hub_transcript
                                    .fetch_transcript_from_url(&cap_url, proxy_opt.as_ref())
                            })
                            .await;
                            if this.watch_gen.get_untracked() != generation {
                                return;
                            }
                            if let Ok(Ok(cues)) = res {
                                let now = unix_now();
                                this.db.with(|db| {
                                    if let Some(store) = db.borrow().as_ref() {
                                        let _ = store.save_transcript(
                                            &vid_t, &cap_lang, &title_t, &cues, now,
                                        );
                                    }
                                });
                                this.transcript_cues.set(cues);
                            }
                        });
                    }
                }
                Ok(Err(err)) => {
                    log::warn!("resolve_streams failed for {}: {err}", vid_streams.as_str());
                    this.watch_transport_mode.set("error".to_owned());
                    this.watch_error
                        .set(Some(format!("Stream extraction failed: {err}")));
                    this.playback
                        .update(|snap| snap.state = PlaybackState::Failed);
                }
                Err(join_err) => {
                    this.watch_error
                        .set(Some(format!("Stream worker interrupted: {join_err}")));
                }
            }
        });

        // 1B. PARALLEL METADATA PATH: Fetch rich video details, chapters, description, and related
        // recommendations without delaying video playback startup.
        let router_details = Arc::clone(&router);
        let vid_details = video_id.clone();
        self.spawn_on_root(async move {
            let vid_bg = vid_details.clone();
            let outcome = blocking(move || router_details.fetch_video_details(&vid_bg)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            if let Ok(Ok(mut details)) = outcome {
                if details.chapters.is_empty() && !details.description.is_empty() {
                    details.chapters = extract_description_chapters(&details.description);
                }
                let resolved_title = details.summary.title.clone();
                let is_live_stream = details.summary.is_live;
                // Re-apply per-channel playback speed override once the real channel_id resolves.
                let ch_ov = this.get_channel_override(&details.summary.channel_id);
                if let Some(ch_rate) = ch_ov.playback_rate {
                    this.set_playback_rate(ch_rate);
                }
                this.watch_video.set(Some(details.clone()));
                if let Some(dur) = details.summary.duration_secs {
                    let dur_f = dur as f64;
                    this.playback_duration_secs.set(Some(dur_f));
                    this.playback
                        .update(|snap| snap.duration_secs = Some(dur_f));
                }
                this.publish_os_media_session(
                    &details.summary.title,
                    &details.summary.channel_name,
                );
                if this.settings.with_untracked(|s| s.remember_history) {
                    let cur_pos = if matches!(
                        this.settings.with_untracked(|s| s.watched_progress_mode),
                        WatchedProgressMode::Never
                    ) {
                        0
                    } else {
                        this.playback_pos_secs
                            .get_untracked()
                            .max(start_secs as f64) as u64
                    };
                    this.record_history_entry(HistoryEntry {
                        video: details.summary.clone(),
                        progress_secs: cur_pos,
                        watched_at_unix: unix_now(),
                        last_playlist_id: None,
                    });
                }
                let cur_tab = this.active_tab_id.get_untracked();
                this.tabs.update(|tabs| {
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == cur_tab) {
                        tab.title = resolved_title.clone();
                    }
                });
                if is_live_stream
                    && !this
                        .settings
                        .with_untracked(|s| s.distraction.hide_live_chat)
                {
                    this.refresh_live_chat(LiveChatMode::Live);
                }
            }
        });

        // 1C. PARALLEL HEATMAP PATH: Fetch Most-Replayed seekbar intensity buckets.
        let router_hm = Arc::clone(&router);
        let vid_hm = video_id.clone();
        self.spawn_on_root(async move {
            let res = blocking(move || router_hm.fetch_video_heatmap(&vid_hm)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            if let Ok(Ok(buckets)) = res {
                this.watch_heatmap.set(buckets);
            }
        });

        // 2. Live Comments fetch (when not hidden by Distraction-Free)
        if !self
            .settings
            .with_untracked(|s| s.distraction.hide_comments)
        {
            let router_comments = Arc::clone(&router);
            let vid_comments = video_id.clone();
            self.spawn_on_root(async move {
                let res =
                    blocking(move || router_comments.fetch_comments(&vid_comments, None)).await;
                if this.watch_gen.get_untracked() != generation {
                    return;
                }
                if let Ok(Ok((comments, continuation))) = res {
                    this.comments.set(comments);
                    this.comments_continuation.set(continuation);
                }
            });
        }

        // 3. Opt-in Community Enrichment (SponsorBlock k-anonymity + Chapters + Highlight, DeArrow, RYD)
        if enrichment_settings.sponsorblock_enabled {
            let hub_sb = Arc::clone(&hub);
            let vid_sb = video_id.clone();
            self.spawn_on_root(async move {
                let res =
                    blocking(move || hub_sb.fetch_sponsor_bundle(&vid_sb, &SponsorCategory::ALL))
                        .await;
                if this.watch_gen.get_untracked() != generation {
                    return;
                }
                if let Ok(Ok(bundle)) = res {
                    let highlight = bundle
                        .segments
                        .iter()
                        .find(|seg| seg.category == SponsorCategory::PoiHighlight)
                        .map(|seg| seg.start_secs);
                    this.sponsor_highlight_secs.set(highlight);
                    this.sponsor_tracker.with(|cell| {
                        cell.borrow_mut().reset_for_video(bundle.segments.clone());
                    });
                    this.sponsor_segments.set(bundle.segments);
                    if !bundle.chapters.is_empty() {
                        this.watch_video.update(|opt| {
                            if let Some(details) = opt.as_mut() {
                                let resolved = resolve_chapters(
                                    &details.chapters,
                                    &details.description,
                                    &bundle.chapters,
                                );
                                if !resolved.chapters.is_empty() {
                                    details.chapters = resolved.chapters;
                                }
                            }
                        });
                    }
                }
            });
        }
        if enrichment_settings.dearrow_titles_enabled
            || enrichment_settings.dearrow_thumbnails_enabled
        {
            let hub_da = Arc::clone(&hub);
            let vid_da = video_id.clone();
            self.spawn_on_root(async move {
                let res = blocking(move || hub_da.fetch_dearrow_branding(&vid_da)).await;
                if this.watch_gen.get_untracked() != generation {
                    return;
                }
                if let Ok(Ok(brand)) = res {
                    this.dearrow.set(brand);
                }
            });
        }
        if enrichment_settings.return_dislikes_enabled {
            let hub_ryd = Arc::clone(&hub);
            let vid_ryd = video_id;
            self.spawn_on_root(async move {
                let res = blocking(move || hub_ryd.fetch_dislike_stats(&vid_ryd)).await;
                if this.watch_gen.get_untracked() != generation {
                    return;
                }
                if let Ok(Ok(stats)) = res {
                    this.dislike_stats.set(stats);
                }
            });
        }
    }

    /// Deterministic offline Watch session strictly for `in_memory == true` Headless tests.
    fn mount_test_watch_session(&self, details: VideoDetails, start_secs: u64) {
        let video_id = details.summary.id.clone();
        let title = details.summary.title.clone();
        let duration = details.summary.duration_secs.unwrap_or(740) as f64;
        let is_live = details.summary.is_live;

        let hash_prefix = video_hash_prefix(&video_id);
        let segments = vec![
            SponsorSegment {
                uuid: format!("sb-intro-{hash_prefix}"),
                category: SponsorCategory::Intro,
                start_secs: 18.0,
                end_secs: 42.0,
                votes: 14,
            },
            SponsorSegment {
                uuid: format!("sb-sponsor-{hash_prefix}"),
                category: SponsorCategory::Sponsor,
                start_secs: 195.0,
                end_secs: 255.0,
                votes: 38,
            },
            SponsorSegment {
                uuid: format!("sb-outro-{hash_prefix}"),
                category: SponsorCategory::Outro,
                start_secs: (duration - 35.0).max(300.0),
                end_secs: duration,
                votes: 21,
            },
        ];

        let dearrow_brand = DeArrowBranding {
            video_id: video_id.clone(),
            title: Some(format!("{} [Clean Title]", details.summary.title)),
            thumbnail_url: None,
            original_title_preferred: false,
        };

        let dislike = DislikeStats {
            likes: details.like_count.unwrap_or(1_240),
            dislikes: 34,
            rating: Some(4.86),
        };

        let cues = default_test_transcript_cues();
        let comments = vec![
            Comment {
                id: "c-1".to_owned(),
                author: "Clara M.".to_owned(),
                author_channel_id: None,
                author_avatar_url: None,
                text: "The breakdown at 02:15 on local-first SQLite storage is super clear.".to_owned(),
                published_label: "2 hours ago".to_owned(),
                like_count: 42,
                is_pinned: true,
                is_hearted: true,
                reply_count: 3,
            },
            Comment {
                id: "c-2".to_owned(),
                author: "David K.".to_owned(),
                author_channel_id: None,
                author_avatar_url: None,
                text: "Chapter markers plus searchable transcripts make reviewing long talks effortless.".to_owned(),
                published_label: "5 hours ago".to_owned(),
                like_count: 19,
                is_pinned: false,
                is_hearted: false,
                reply_count: 1,
            },
        ];
        let live_chat = if is_live {
            vec![
                LiveChatMessage {
                    id: "lc-1".to_owned(),
                    author: "AudioEng".to_owned(),
                    author_channel_id: None,
                    author_avatar_url: None,
                    timestamp_label: "12:01".to_owned(),
                    text: "Testing LUFS loudness normalization live on the stream.".to_owned(),
                    video_offset_secs: None,
                    is_owner: true,
                    is_moderator: false,
                    is_member: false,
                    highlight_badge: None,
                },
                LiveChatMessage {
                    id: "lc-2".to_owned(),
                    author: "Nadia".to_owned(),
                    author_channel_id: None,
                    author_avatar_url: None,
                    timestamp_label: "12:03".to_owned(),
                    text: "Zero dropped frames on D3D11 hardware decode.".to_owned(),
                    video_offset_secs: None,
                    is_owner: false,
                    is_moderator: true,
                    is_member: true,
                    highlight_badge: None,
                },
            ]
        } else {
            Vec::new()
        };

        if self.settings.with_untracked(|s| s.remember_history) {
            self.record_history_entry(HistoryEntry {
                video: details.summary.clone(),
                progress_secs: start_secs,
                watched_at_unix: unix_now(),
                last_playlist_id: None,
            });
        }

        let player_settings = self.settings.with_untracked(|s| s.player.clone());
        self.watch_video.set(Some(details));
        self.watch_loading.set(false);
        self.watch_error.set(None);
        self.sponsor_segments.set(segments);
        self.skipped_toast.set(None);
        self.dearrow.set(Some(dearrow_brand));
        self.dislike_stats.set(Some(dislike));
        self.transcript_cues.set(cues);
        self.comments.set(comments);
        self.live_chat.set(live_chat);
        self.show_original_title.set(false);
        self.description_expanded
            .set(player_settings.enhancements.auto_expand_description);
        self.watch_looping
            .set(player_settings.enhancements.loop_video_default);
        self.captions_enabled
            .set(player_settings.captions_by_default);
        self.viewing_mode.set(player_settings.default_viewing_mode);
        self.playback_pos_secs.set(start_secs as f64);
        self.playback_buffered_secs
            .set((start_secs as f64 + 90.0).min(duration));
        self.playback_duration_secs.set(Some(duration));
        self.playback.set(PlaybackSnapshot {
            engine: player_settings.engine,
            video_id: Some(video_id.clone()),
            state: if player_settings.autoplay_videos {
                PlaybackState::Playing
            } else {
                PlaybackState::Paused
            },
            position_secs: start_secs as f64,
            duration_secs: Some(duration),
            buffered_secs: (start_secs as f64 + 90.0).min(duration),
            volume: player_settings.default_volume,
            mute: MuteMode::Unmuted,
            playback_rate: player_settings.default_playback_rate,
            active_quality: player_settings.default_quality,
            ab_loop: None,
        });

        let active_id = self.active_tab_id.get_untracked();
        self.tabs.update(|tabs| {
            for tab in tabs.iter_mut() {
                tab.playing_audio = tab.id == active_id;
            }
        });
        self.navigate(AppRoute::Watch(video_id));
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                tab.title = title;
            }
        });
    }

    pub(crate) fn record_history_entry(&self, entry: HistoryEntry) {
        let vid = entry.video.id.clone();
        self.history.update(|hist| {
            hist.retain(|h| h.video.id != vid);
            hist.insert(0, entry.clone());
        });
        let source_kind = if entry.video.is_live || entry.video.kind == FeedKind::Live {
            PlaybackSourceKind::OnlineLive
        } else if entry.video.kind == FeedKind::Shorts {
            PlaybackSourceKind::OnlineShort
        } else {
            PlaybackSourceKind::OnlineVideo
        };
        let session_event = PlaybackSessionEvent {
            id: format!(
                "hist-{}-{}",
                entry.video.id.as_str(),
                entry.watched_at_unix / 3600
            ),
            media_id: entry.video.id.as_str().to_owned(),
            title: entry.video.title.clone(),
            creator_id: entry.video.channel_id.as_str().to_owned(),
            creator_name: entry.video.channel_name.clone(),
            thumbnail_url: entry.video.thumbnail_url.clone(),
            local_path: None,
            source_kind,
            watched_secs: if entry.progress_secs > 0 {
                entry.progress_secs
            } else {
                entry.video.duration_secs.unwrap_or(60).min(3600)
            },
            played_at_unix: entry.watched_at_unix,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.record_watch_history(&entry);
                let _ = store.record_playback_session(&session_event);
            }
        });
    }

    pub(crate) fn publish_os_media_session(&self, title: &str, channel: &str) {
        if self.is_in_memory
            || !self
                .settings
                .with_untracked(|s| s.player.enable_os_media_controls)
        {
            return;
        }
        set_media_metadata(
            MediaMetadata::new(title.to_owned())
                .artist(channel.to_owned())
                .album("Ecclesia Tube"),
        );
        self.sync_os_media_playback_state();
    }

    pub(crate) fn sync_os_media_playback_state(&self) {
        if self.is_in_memory
            || !self
                .settings
                .with_untracked(|s| s.player.enable_os_media_controls)
        {
            return;
        }
        let state = match self.playback.with_untracked(|p| p.state) {
            PlaybackState::Playing => MediaSessionPlaybackState::Playing,
            PlaybackState::Paused | PlaybackState::Buffering => MediaSessionPlaybackState::Paused,
            PlaybackState::Idle | PlaybackState::Ended | PlaybackState::Failed => {
                MediaSessionPlaybackState::None
            }
        };
        set_media_playback_state(state);
    }

    /// Synchronizes OS display/system sleep inhibition (`SleepInhibitor`) with playback state and
    /// user preference `player.prevent_display_sleep_during_playback`.
    pub(crate) fn sync_sleep_inhibitor(&self) {
        if self.is_in_memory {
            return;
        }
        let allow_inhibit = self
            .settings
            .with_untracked(|s| s.player.prevent_display_sleep_during_playback);
        let is_playing = self
            .playback
            .with_untracked(|p| matches!(p.state, PlaybackState::Playing));
        let kind = if allow_inhibit && is_playing {
            if self.audio_only.get_untracked() {
                Some(SleepInhibitKind::SystemOnly)
            } else {
                Some(SleepInhibitKind::DisplayAndSystem)
            }
        } else {
            None
        };
        self.sleep_inhibitor.with(|inh| {
            let _ = inh.set_inhibited(kind);
        });
    }

    /// Sets explicit Play (`true`) or Pause (`false`) on the active Watch session.
    pub(crate) fn set_playing(&self, playing: bool) {
        self.playback.update(|snap| {
            snap.state = if playing {
                PlaybackState::Playing
            } else {
                PlaybackState::Paused
            };
        });
        if let Some(engine) = self.mpv_engine_arc()
            && engine.is_available()
        {
            if playing {
                let _ = engine.play();
                self.schedule_telemetry_tick();
            } else {
                let _ = engine.pause();
                self.cancel_telemetry_ticks();
            }
        }
        if !playing && self.is_fullscreen_untracked() {
            self.fullscreen_hud_visible.set(true);
        }
        self.sync_os_media_playback_state();
        self.sync_sleep_inhibitor();
    }

    /// Toggles Play / Pause on the active Watch session.
    pub(crate) fn toggle_play_pause(&self) {
        let next_playing = !self
            .playback
            .with_untracked(|p| matches!(p.state, PlaybackState::Playing));
        self.set_playing(next_playing);
    }

    /// Schedules a debounced (`160 ms`) background stream prefetch when hovering a video card so
    /// clicking starts playback immediately on frame 1 (0 ms stream fetch, coalesced on click).
    pub(crate) fn schedule_hover_prefetch(&self, video_id: VideoId) {
        if self.is_in_memory {
            return;
        }
        let gen_id = self.hover_prefetch_gen.get_untracked().wrapping_add(1);
        self.hover_prefetch_gen.set(gen_id);
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(Duration::from_millis(160), move || {
                if this.hover_prefetch_gen.get_untracked() != gen_id {
                    return;
                }
                if let Some(router) = this.router_arc() {
                    router.prefetch_streams(&video_id);
                }
            }));
        });
    }

    /// Cancels any pending hover stream prefetch when the cursor leaves a card before `160 ms`.
    pub(crate) fn cancel_hover_prefetch(&self) {
        self.hover_prefetch_gen.update(|g| *g = g.wrapping_add(1));
    }

    /// Seeks to `target_secs`, evaluating SponsorBlock AutoSkip rules when enabled, updating the
    /// playhead optimistically on frame 0 with a 400 ms seek-lock so stale 200 ms telemetry polls
    /// never snap the thumb backward, and forwarding immediately to `libmpv`'s fast keyframe seek.
    pub(crate) fn seek_to(&self, target_secs: f64) {
        let mut clamped = target_secs.max(0.0);
        if let Some(dur) = self.playback_duration_secs.get_untracked() {
            clamped = clamped.min(dur);
        }

        let sb_enabled = self
            .settings
            .with_untracked(|s| s.enrichment.sponsorblock_enabled);
        let show_toast = self
            .settings
            .with_untracked(|s| s.enrichment.show_skip_toast);
        if sb_enabled {
            let channel_excluded = self.watch_video.with_untracked(|opt| {
                opt.as_ref().is_some_and(|d| {
                    self.get_channel_override(&d.summary.channel_id)
                        .exclude_sponsorblock
                })
            });
            if !channel_excluded {
                let rules = self
                    .settings
                    .with_untracked(|s| s.enrichment.sponsor_rules.clone());
                let hit = self.sponsor_segments.with_untracked(|segs| {
                    segs.iter()
                        .find(|seg| clamped >= seg.start_secs && clamped < seg.end_secs)
                        .cloned()
                });
                if let Some(seg) = hit {
                    let action = rules
                        .iter()
                        .find(|r| r.category == seg.category)
                        .map(|r| r.action)
                        .unwrap_or(SponsorAction::ShowInSeekBar);
                    if matches!(action, SponsorAction::AutoSkip) {
                        let restore = clamped;
                        clamped = seg.end_secs;
                        if show_toast {
                            self.skipped_toast.set(Some(SkippedSegmentToast {
                                category: seg.category,
                                restore_secs: restore,
                                skipped_to_secs: seg.end_secs,
                            }));
                        }
                    }
                }
            }
        }

        self.apply_optimistic_seek(clamped);
        if matches!(
            self.settings.with_untracked(|s| s.watched_progress_mode),
            WatchedProgressMode::Automatic
        ) {
            self.commit_seek_history();
        }
    }

    /// Fast scrub seek invoked on pointer-move drag events: updates the playhead optimistically
    /// and forwards a coalesced fast keyframe seek to `libmpv` with zero SQLite disk writes during
    /// dragging. Call [`Self::commit_seek_history`] on pointer release.
    pub(crate) fn seek_to_scrub(&self, target_secs: f64) {
        let mut clamped = target_secs.max(0.0);
        if let Some(dur) = self.playback_duration_secs.get_untracked() {
            clamped = clamped.min(dur);
        }
        self.apply_optimistic_seek(clamped);
    }

    fn apply_optimistic_seek(&self, clamped: f64) {
        self.seek_lock_target_secs.set(clamped);
        self.seek_lock_until_ms.set(monotonic_ms() + 400);
        self.playback_pos_secs.set(clamped);
        if let Some(dur) = self.playback_duration_secs.get_untracked() {
            self.playback_buffered_secs.set((clamped + 90.0).min(dur));
        }
        if self.is_in_memory {
            self.playback.update(|snap| {
                snap.position_secs = clamped;
                if let Some(dur) = snap.duration_secs {
                    snap.buffered_secs = (clamped + 90.0).min(dur);
                }
            });
        }
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.seek(clamped);
        }
    }

    /// Flushes the settled seek position into local Watch History and SQLite WAL storage once.
    pub(crate) fn commit_seek_history(&self) {
        let clamped = self.playback_pos_secs.get_untracked().max(0.0);
        if let Some(vid) = self.playback.with_untracked(|p| p.video_id.clone()) {
            let pos_u64 = clamped as u64;
            self.last_history_saved_secs.set(pos_u64);
            self.history.update(|hist| {
                if let Some(entry) = hist.iter_mut().find(|h| h.video.id == vid) {
                    entry.progress_secs = pos_u64;
                }
            });
            let now = unix_now();
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.update_watch_progress(&vid, pos_u64, now);
                }
            });
        }
    }

    /// Seeks relative to current playback position (`delta_secs`).
    pub(crate) fn seek_by(&self, delta_secs: f64) {
        let cur = self.playback_pos_secs.get_untracked();
        self.seek_to(cur + delta_secs);
        let sign = if delta_secs >= 0.0 { "+" } else { "" };
        self.show_osd(format!("Seek {sign}{delta_secs:.0}s"));
    }

    /// Rewinds back to the segment start when the user clicks Unskip on a SponsorBlock toast.
    pub(crate) fn unskip_last_segment(&self) {
        let tracker_restore = self.sponsor_tracker.with(|t| t.borrow_mut().unskip_last());
        let restore =
            tracker_restore.or_else(|| self.skipped_toast.get_untracked().map(|t| t.restore_secs));
        if let Some(target) = restore {
            self.skipped_toast.set(None);
            self.playback_pos_secs.set(target);
            self.playback.update(|snap| snap.position_secs = target);
            if let Some(engine) = self.mpv_engine_arc() {
                let _ = engine.seek(target);
            }
        }
    }

    /// Stops active playback, seeks back to `0:00`, and pauses the native video engine.
    pub(crate) fn stop_playback(&self) {
        self.set_playing(false);
        self.seek_to(0.0);
        self.show_osd("Playback stopped");
    }

    /// Sets playback rate (`0.07..=16.0`) and updates the live native player immediately.
    pub(crate) fn set_playback_rate(&self, rate: f32) {
        let clamped = rate.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE);
        self.playback.update(|snap| snap.playback_rate = clamped);
        self.update_settings(|s| s.player.default_playback_rate = clamped);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_rate(clamped);
        }
        self.show_osd(format!("Speed {clamped:.2}x"));
    }

    /// Adjusts playback speed by +/- one configured fine speed step (`enhancements.speed_step`).
    pub(crate) fn adjust_speed_fine(&self, direction: i8) {
        let step = self
            .settings
            .with_untracked(|s| s.player.enhancements.speed_step)
            .clamp(0.01, 1.0);
        let cur = self.playback.with_untracked(|p| p.playback_rate);
        let next = (cur + f32::from(direction) * step).clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE);
        let rounded = (next * 100.0).round() / 100.0;
        self.set_playback_rate(rounded);
    }

    /// Sets linear volume (`0.0..=1.0`) and forwards directly to `libmpv`.
    pub(crate) fn set_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        let muted = clamped <= 0.001;
        self.playback.update(|snap| {
            snap.volume = clamped;
            snap.mute = if muted {
                MuteMode::Muted
            } else {
                MuteMode::Unmuted
            };
        });
        self.update_settings(|s| s.player.default_volume = clamped);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_volume(clamped);
            let _ = engine.set_muted(muted);
        }
    }

    /// Toggles audio mute on both state and live `libmpv` engine.
    pub(crate) fn toggle_mute(&self) {
        let next_muted = self
            .playback
            .with_untracked(|p| !matches!(p.mute, MuteMode::Muted));
        self.playback.update(|snap| {
            snap.mute = if next_muted {
                MuteMode::Muted
            } else {
                MuteMode::Unmuted
            };
        });
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_muted(next_muted);
        }
        self.show_osd(if next_muted { "Muted" } else { "Unmuted" });
    }

    /// Toggles audio-only playback presentation mode on both UI and live `libmpv` engine.
    pub(crate) fn toggle_audio_only(&self) {
        let next = !self.audio_only.get_untracked();
        self.audio_only.set(next);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_audio_only(next);
        }
        self.show_osd(if next {
            "Audio-Only Mode"
        } else {
            "Video + Audio Mode"
        });
    }

    /// Toggles continuous whole-video repeat looping on the active video.
    pub(crate) fn toggle_loop_video(&self) {
        let next = !self.watch_looping.get_untracked();
        self.watch_looping.set(next);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_loop_video(next);
        }
        self.show_osd(if next {
            "Loop Video: On"
        } else {
            "Loop Video: Off"
        });
    }

    /// Toggles the Stats for Nerds telemetry overlay, immediately snapshotting live `libmpv`
    /// metrics when opened so paused videos still show current resolution and codec details.
    pub(crate) fn toggle_stats_for_nerds(&self) {
        let next = !self.stats_for_nerds.get_untracked();
        if next
            && let Some(engine) = self.mpv_engine_arc()
            && engine.is_available()
        {
            self.native_telemetry.set(engine.snapshot());
        }
        self.stats_for_nerds.set(next);
    }

    /// Toggles Lights-Out Cinema Dimming backdrop (`Alt+C`).
    pub(crate) fn toggle_cinema_dimming(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.cinema.enabled);
        self.update_settings(|s| s.player.enhancements.cinema.enabled = next);
        self.show_osd(if next {
            "Cinema Dimming On"
        } else {
            "Cinema Dimming Off"
        });
    }

    /// Toggles Volume Booster (`1x..10x`) enabled state (`Alt+B`).
    pub(crate) fn toggle_volume_boost(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.audio.boost_enabled);
        self.update_settings(|s| {
            s.player.enhancements.audio.boost_enabled = next;
            if next && s.player.enhancements.audio.volume_boost <= 1.01 {
                s.player.enhancements.audio.volume_boost = 2.0;
            }
        });
        let gain = self
            .settings
            .with_untracked(|s| s.player.enhancements.audio.volume_boost);
        self.show_osd(if next {
            format!("Boost {gain:.1}x")
        } else {
            "Volume Boost Off".to_owned()
        });
    }

    /// Toggles Real-Time Video Filters enabled state (`Alt+V`).
    pub(crate) fn toggle_video_filters(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.filters.enabled);
        self.update_settings(|s| s.player.enhancements.filters.enabled = next);
        self.show_osd(if next {
            "Video Filters On"
        } else {
            "Video Filters Off"
        });
    }

    /// Applies one of the curated [`VideoFilterPreset`] profiles immediately.
    pub(crate) fn apply_filter_preset(&self, preset: VideoFilterPreset) {
        self.update_settings(|s| {
            s.player.enhancements.filters = preset.to_settings();
        });
        self.show_osd(format!("Filter: {preset:?}"));
    }

    /// Resets all real-time Video Filters back to neutral defaults.
    pub(crate) fn reset_video_filters(&self) {
        self.update_settings(|s| {
            s.player.enhancements.filters = VideoFilterSettings::default();
        });
        self.show_osd("Filters Reset");
    }

    /// Resets Audio Booster (gain 1.0x, bass 0 dB, limiter enabled).
    pub(crate) fn reset_audio_enhancement(&self) {
        self.update_settings(|s| {
            s.player.enhancements.audio = AudioEnhancementSettings::default();
        });
        self.show_osd("Audio Boost Reset");
    }

    /// Toggles horizontal video mirror flip (`Alt+F`).
    pub(crate) fn flip_video_horizontal(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.transform.flip_horizontal);
        self.update_settings(|s| s.player.enhancements.transform.flip_horizontal = next);
        self.show_osd(if next {
            "Flipped Horizontally"
        } else {
            "Flip Off"
        });
    }

    /// Toggles vertical video mirroring (`vflip`).
    pub(crate) fn flip_video_vertical(&self) {
        let next = !self
            .settings
            .with_untracked(|s| s.player.enhancements.transform.flip_vertical);
        self.update_settings(|s| s.player.enhancements.transform.flip_vertical = next);
        self.show_osd(if next {
            "Flipped Vertically"
        } else {
            "Vertical Flip Off"
        });
    }

    /// Rotates video clockwise by 90 degrees (`0 -> 90 -> 180 -> 270 -> 0`, `Alt+R`).
    pub(crate) fn rotate_video_90(&self) {
        let next = self
            .settings
            .with_untracked(|s| s.player.enhancements.transform.rotation.next_clockwise());
        self.update_settings(|s| s.player.enhancements.transform.rotation = next);
        self.show_osd(format!("Rotate {} deg", next.degrees()));
    }

    /// Resets video flip and rotation back to upright unflipped defaults.
    pub(crate) fn reset_video_transform(&self) {
        self.update_settings(|s| {
            s.player.enhancements.transform = VideoTransformSettings {
                flip_horizontal: false,
                flip_vertical: false,
                rotation: VideoRotation::Deg0,
            };
        });
        self.show_osd("Transform Reset");
    }

    /// Resets all Player Enhancement Suite settings back to clean defaults.
    pub(crate) fn reset_player_enhancements(&self) {
        self.update_settings(|s| {
            s.player.enhancements = ecclesia_tube_core::PlayerEnhancementSettings::default();
        });
        self.watch_looping.set(false);
        self.status_toast
            .set(Some("Player Enhancements reset to defaults".to_owned()));
    }

    /// Captures a frame screenshot honoring configured [`ScreenshotFormat`] (`Png`/`Jpeg`/`Webp`),
    /// encoder quality, and [`ScreenshotDestination`] (`DefaultFolder`, `PromptFolder`, or
    /// native OS bitmap `Clipboard`).
    pub(crate) fn capture_screenshot(&self) {
        if self.watch_video.with_untracked(Option::is_none) {
            self.status_toast.set(Some(
                "Open a video on Watch before capturing a screenshot.".to_owned(),
            ));
            return;
        }
        let (fmt, quality, dest, custom_dir, copy_clip) = self.settings.with_untracked(|s| {
            (
                s.player.screenshot_format,
                s.player.screenshot_quality,
                s.player.screenshot_destination,
                s.player.screenshot_folder_path.clone(),
                s.player.enhancements.screenshot_copy_to_clipboard,
            )
        });
        let ext = match fmt {
            ScreenshotFormat::Png => "png",
            ScreenshotFormat::Jpeg => "jpg",
            ScreenshotFormat::Webp => "webp",
        };
        if self.is_in_memory {
            self.status_toast.set(Some(format!(
                "Screenshot requested ({})",
                ext.to_ascii_uppercase()
            )));
            return;
        }
        let Some(engine) = self.mpv_engine_arc() else {
            self.status_toast
                .set(Some("Native libmpv engine is not loaded.".to_owned()));
            return;
        };
        let vid = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.as_str().to_owned()))
            .unwrap_or_else(|| "frame".to_owned());
        let ts_secs = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let filename = format!("ecclesiatube-{vid}-{ts_secs}s.{ext}");
        let default_dir = resolve_screenshot_directory(custom_dir.as_deref());
        let this = *self;
        self.show_osd("Capturing Frame...");
        self.spawn_on_root(async move {
            if matches!(dest, ScreenshotDestination::Clipboard) {
                let outcome = blocking(move || -> Result<(u32, u32), String> {
                    let frame = engine
                        .capture_frame_bgra()
                        .ok_or_else(|| "no rendered video frame available".to_owned())?;
                    copy_image_to_clipboard(frame.width, frame.height, &frame.pixels)
                        .map_err(|e| e.to_string())?;
                    Ok((frame.width, frame.height))
                })
                .await;
                match outcome {
                    Ok(Ok((w, h))) => {
                        this.show_osd("Screenshot Copied to Clipboard");
                        this.status_toast.set(Some(format!(
                            "Copied {w}x{h} frame image directly to clipboard."
                        )));
                    }
                    Ok(Err(err)) => {
                        this.status_toast
                            .set(Some(format!("Clipboard screenshot failed: {err}")));
                    }
                    Err(err) => {
                        this.status_toast
                            .set(Some(format!("Screenshot worker error: {err}")));
                    }
                }
                return;
            }

            let target_path = if matches!(dest, ScreenshotDestination::PromptFolder) {
                let filter_label = match fmt {
                    ScreenshotFormat::Png => "PNG Image",
                    ScreenshotFormat::Jpeg => "JPEG Image",
                    ScreenshotFormat::Webp => "WebP Image",
                };
                match file_dialog()
                    .title("Save Video Screenshot")
                    .file_name(filename.clone())
                    .directory(default_dir.clone())
                    .filter(FileFilter::new(filter_label, [ext]))
                    .save_file()
                    .await
                {
                    Ok(Some(chosen)) => chosen,
                    Ok(None) => return,
                    Err(_) => default_dir.join(&filename),
                }
            } else {
                default_dir.join(&filename)
            };

            let path_bg = target_path.clone();
            let outcome = blocking(move || -> Result<PathBuf, String> {
                let bytes = engine
                    .capture_frame_encoded(fmt, quality)
                    .map_err(|e| e.to_string())?;
                if copy_clip && let Some(frame) = engine.capture_frame_bgra() {
                    let _ = copy_image_to_clipboard(frame.width, frame.height, &frame.pixels);
                }
                if let Some(parent) = path_bg.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path_bg, bytes).map_err(|e| e.to_string())?;
                Ok(path_bg)
            })
            .await;
            match outcome {
                Ok(Ok(saved_path)) => {
                    let path_str = saved_path.display().to_string();
                    this.show_osd("Screenshot Saved");
                    this.status_toast
                        .set(Some(format!("Screenshot saved to {path_str}")));
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Screenshot failed: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Screenshot worker error: {err}")));
                }
            }
        });
    }

    /// Scrolls the Watch view smoothly back up to the primary video stage.
    pub(crate) fn scroll_watch_to_top(&self) {
        self.watch_scroll_ref
            .scroll_to(Point::new(Points(0.0), Points(0.0)), !reduce_motion());
        self.watch_scrolled_past_stage.set(false);
    }

    /// Switches playback engine (`Libmpv` / `External`).
    pub(crate) fn set_player_engine(&self, engine: PlayerEngineKind) {
        self.update_settings(|s| s.player.engine = engine);
        self.playback.update(|snap| snap.engine = engine);
        if matches!(engine, PlayerEngineKind::External) {
            if let Some(eng) = self.mpv_engine_arc() {
                let _ = eng.pause();
            }
            self.cancel_telemetry_ticks();
            self.status_toast.set(Some(
                "External player mode active; click External on Watch to launch.".to_owned(),
            ));
        } else if !self.libmpv_available.get_untracked() && !self.is_in_memory {
            self.status_toast.set(Some(
                "libmpv-2.dll not found; check Settings -> Signed Packs or place libmpv-2.dll beside ecclesiatube.exe.".to_owned(),
            ));
        }
    }

    /// Switches video stream resolution tier and reloads the active native `libmpv` stream at the
    /// current timestamp when a manifest is loaded.
    pub(crate) fn set_quality(&self, quality: MediaQuality) {
        self.update_settings(|s| s.player.default_quality = quality);
        self.playback.update(|snap| snap.active_quality = quality);
        if !self.is_in_memory
            && let Some(manifest) = self.watch_manifest.get_untracked()
            && let Some(engine) = self.mpv_engine_arc()
            && engine.is_available()
        {
            let pos = self.playback_pos_secs.get_untracked();
            let playing = self
                .playback
                .with_untracked(|p| matches!(p.state, PlaybackState::Playing));
            let ps = self.settings.with_untracked(|s| s.player.clone());
            let audio_only = self.audio_only.get_untracked();
            let looping = self.watch_looping.get_untracked();
            let this = *self;
            self.spawn_on_root(async move {
                let res = blocking(move || {
                    engine.load_manifest_with_autoplay(
                        &manifest, &ps, pos, audio_only, looping, playing,
                    )
                })
                .await;
                if let Ok(Ok(())) = res
                    && playing
                {
                    this.schedule_telemetry_tick();
                }
            });
        }
    }

    /// Builds and spawns a sanitized external desktop player process for the active video via
    /// `ecclesia_tube_player::{build_external_command, spawn_external_player}`.
    pub(crate) fn launch_active_in_external_player(&self, preset: ExternalPlayerPreset) {
        let Some(video) = self.watch_video.get_untracked() else {
            return;
        };
        let url = format!(
            "https://www.youtube.com/watch?v={}",
            video.summary.id.as_str()
        );
        let pos = Duration::from_secs(self.playback_pos_secs.get_untracked().max(0.0) as u64);
        let rate = self.playback.with_untracked(|p| p.playback_rate);
        let (override_path, extra_args) = self.settings.with_untracked(|s| {
            (
                s.player.external_player_path.clone(),
                s.player.external_player_args.clone(),
            )
        });
        match build_external_command(
            preset,
            override_path.as_deref().map(std::path::Path::new),
            &url,
            pos,
            Some(rate),
            &extra_args,
        ) {
            Ok(cmd) => {
                if self.is_in_memory {
                    self.status_toast.set(Some(format!(
                        "External player ready: {} {}",
                        cmd.executable.display(),
                        cmd.args.join(" ")
                    )));
                    return;
                }
                self.set_playing(false);
                let exe_label = cmd.executable.display().to_string();
                let this = *self;
                self.spawn_on_root(async move {
                    let res = blocking(move || spawn_external_player(&cmd).map(|_| ())).await;
                    match res {
                        Ok(Ok(())) => {
                            this.status_toast
                                .set(Some(format!("Launched external player: {exe_label}")));
                        }
                        Ok(Err(err)) => {
                            this.status_toast
                                .set(Some(format!("External launch failed: {err}")));
                        }
                        Err(err) => {
                            this.status_toast
                                .set(Some(format!("External launch worker error: {err}")));
                        }
                    }
                });
            }
            Err(err) => {
                self.status_toast
                    .set(Some(format!("External launch error: {err}")));
            }
        }
    }

    /// Adds a timestamped personal study note for the active Watch video and persists it in SQLite v3.
    pub(crate) fn add_study_note(&self) {
        let draft = self.study_note_draft.get_untracked();
        let trimmed = draft.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(video) = self.watch_video.get_untracked() else {
            return;
        };
        let ts = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let now = unix_now();
        let seq = self.alloc_seq();
        let note = StudyNote {
            id: format!("note-{now}-{seq}"),
            video_id: video.summary.id.clone(),
            video_title: video.summary.title.clone(),
            timestamp_secs: ts,
            body: trimmed.to_owned(),
            created_at_unix: now,
            updated_at_unix: now,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.upsert_study_note(&note);
            }
        });
        self.study_notes.update(|notes| {
            notes.push(note);
            notes.sort_by_key(|n| (n.timestamp_secs, n.created_at_unix));
        });
        self.study_note_draft.set(String::new());
    }

    /// Appends a video to the Ephemeral Watch Queue and persists session queue state.
    pub(crate) fn enqueue_video(&self, video: VideoSummary) {
        let title = video.title.clone();
        self.watch_queue.update(|q| {
            if !q.iter().any(|v| v.id == video.id) {
                q.push(video);
            }
        });
        self.persist_watch_queue();
        self.status_toast
            .set(Some(format!("Added to Watch Queue: {title}")));
    }

    /// Removes an item from the Ephemeral Watch Queue by index.
    pub(crate) fn remove_from_queue(&self, index: usize) {
        self.watch_queue.update(|q| {
            if index < q.len() {
                q.remove(index);
            }
        });
        self.persist_watch_queue();
    }

    /// Moves an Ephemeral Watch Queue item up (`move_up = true`) or down (`move_up = false`).
    pub(crate) fn move_queue_item(&self, index: usize, move_up: bool) {
        self.watch_queue.update(|q| {
            if move_up && index > 0 && index < q.len() {
                q.swap(index, index - 1);
            } else if !move_up && index + 1 < q.len() {
                q.swap(index, index + 1);
            }
        });
        self.persist_watch_queue();
    }

    /// Reverses the Ephemeral Watch Queue order.
    pub(crate) fn reverse_queue(&self) {
        self.watch_queue.update(|q| q.reverse());
        self.persist_watch_queue();
    }

    /// Clears the Ephemeral Watch Queue without affecting any saved Playlist.
    pub(crate) fn clear_queue(&self) {
        self.watch_queue.set(Vec::new());
        self.persist_watch_queue();
        self.status_toast
            .set(Some("Watch Queue cleared".to_owned()));
    }

    /// Promotes the current Ephemeral Watch Queue into a new persistent Playlist.
    pub(crate) fn promote_queue_to_playlist(&self) {
        let items = self.watch_queue.get_untracked();
        if items.is_empty() {
            return;
        }
        let seq = self.alloc_seq();
        let Ok(id) = PlaylistId::try_new(format!("queue-playlist-{seq}")) else {
            return;
        };
        let now = unix_now();
        let cover_thumb = items.first().and_then(|v| v.thumbnail_url.clone());
        let summary = PlaylistSummary {
            id: id.clone(),
            title: format!("Saved Queue #{seq}"),
            description: "Promoted from session Watch Queue.".to_owned(),
            item_count: items.len(),
            thumbnail_url: cover_thumb,
            is_local: true,
            is_protected: false,
            updated_at_unix: now,
        };
        let entries: Vec<PlaylistEntry> = items
            .into_iter()
            .enumerate()
            .map(|(pos, video)| PlaylistEntry {
                entry_id: format!("pe-{seq}-{pos}"),
                video,
                position: pos,
                added_at_unix: now,
            })
            .collect();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_playlist(&summary);
                for entry in &entries {
                    let _ = store.add_playlist_item(&id, entry, DuplicatePolicy::AllowDuplicate);
                }
            }
        });
        self.playlists.update(|pls| pls.push(summary));
        self.playlist_entries.update(|map| {
            map.insert(id.as_str().to_owned(), entries);
        });
        self.active_playlist_id.set(Some(id));
        self.status_toast
            .set(Some("Queue promoted to saved Playlist".to_owned()));
    }

    /// Quick-saves a video into the default Watch Later playlist.
    pub(crate) fn quick_bookmark(&self, video: VideoSummary) {
        let target_id = self
            .playlists
            .with_untracked(|pls| pls.first().map(|p| p.id.clone()));
        let Some(pid) = target_id else {
            return;
        };
        self.add_to_playlist(&pid, video);
    }

    /// Adds a video to a specific saved Playlist and persists it to SQLite.
    pub(crate) fn add_to_playlist(&self, playlist_id: &PlaylistId, video: VideoSummary) {
        let seq = self.alloc_seq();
        let key = playlist_id.as_str().to_owned();
        let title = video.title.clone();
        let mut created_entry = None;
        self.playlist_entries.update(|map| {
            let list = map.entry(key.clone()).or_default();
            let pos = list.len();
            let entry = PlaylistEntry {
                entry_id: format!("entry-{seq}"),
                video,
                position: pos,
                added_at_unix: unix_now(),
            };
            created_entry = Some(entry.clone());
            list.push(entry);
        });
        if let Some(ref entry) = created_entry {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.add_playlist_item(
                        playlist_id,
                        entry,
                        DuplicatePolicy::AllowDuplicate,
                    );
                }
            });
        }
        self.playlists.update(|pls| {
            if let Some(pl) = pls.iter_mut().find(|p| p.id == *playlist_id) {
                pl.item_count += 1;
                pl.updated_at_unix = unix_now();
            }
        });
        self.status_toast
            .set(Some(format!("Saved to playlist: {title}")));
    }

    /// Creates a new local Playlist from `new_playlist_name` and persists it to SQLite.
    pub(crate) fn create_playlist(&self) {
        let name = self.new_playlist_name.get_untracked();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let seq = self.alloc_seq();
        let Ok(id) = PlaylistId::try_new(format!("playlist-{seq}")) else {
            return;
        };
        let summary = PlaylistSummary {
            id: id.clone(),
            title: trimmed.to_owned(),
            description: String::new(),
            item_count: 0,
            thumbnail_url: None,
            is_local: true,
            is_protected: false,
            updated_at_unix: unix_now(),
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_playlist(&summary);
            }
        });
        self.playlists.update(|pls| pls.push(summary));
        self.active_playlist_id.set(Some(id));
        self.new_playlist_name.set(String::new());
    }

    /// Removes duplicate videos inside `playlist_id`, preserving first occurrence.
    pub(crate) fn deduplicate_playlist(&self, playlist_id: &PlaylistId) {
        let key = playlist_id.as_str().to_owned();
        let mut next_len = 0usize;
        self.playlist_entries.update(|map| {
            if let Some(entries) = map.get_mut(&key) {
                let mut seen = Vec::new();
                entries.retain(|e| {
                    if seen.contains(&e.video.id) {
                        false
                    } else {
                        seen.push(e.video.id.clone());
                        true
                    }
                });
                next_len = entries.len();
            }
        });
        let now = unix_now();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.deduplicate_playlist(playlist_id, now);
            }
        });
        self.playlists.update(|pls| {
            if let Some(pl) = pls.iter_mut().find(|p| p.id == *playlist_id) {
                pl.item_count = next_len;
            }
        });
        self.status_toast
            .set(Some("Removed duplicate items from playlist".to_owned()));
    }

    /// Opens an uploader channel page and fetches live channel details + uploads on background thread.
    pub(crate) fn open_channel(&self, channel_id: ChannelId, known_name: Option<String>) {
        if self
            .settings
            .with_untracked(|s| s.parental.disable_channel_links)
            && !self.parental_unlocked.get_untracked()
        {
            self.status_toast.set(Some(
                "Channel navigation is locked by Parental Controls".to_owned(),
            ));
            return;
        }
        let sub_name = self.subscriptions.with_untracked(|subs| {
            subs.iter()
                .find(|s| s.channel_id == channel_id)
                .map(|s| s.channel_name.clone())
        });
        let name = known_name
            .or(sub_name)
            .unwrap_or_else(|| format!("Channel {}", channel_id.as_str()));
        let tab_label = name.clone();
        self.active_channel.set(Some(ChannelDetails {
            summary: ChannelSummary {
                id: channel_id.clone(),
                name: name.clone(),
                handle: None,
                avatar_url: None,
                subscriber_count: None,
                is_verified: false,
            },
            description: String::new(),
            banner_url: None,
            country: None,
        }));
        self.channel_tab.set(FeedKind::Videos);
        self.channel_extra_tab.set(ChannelExtraTab::Videos);
        self.channel_home_videos.set(Vec::new());
        self.channel_home_playlists.set(Vec::new());
        self.channel_continuation.set(None);
        self.channel_playlists.set(Vec::new());
        self.channel_playlists_continuation.set(None);
        self.channel_posts.set(Vec::new());
        self.channel_posts_continuation.set(None);
        self.channel_releases.set(Vec::new());
        self.channel_releases_continuation.set(None);
        self.channel_podcasts.set(Vec::new());
        self.channel_podcasts_continuation.set(None);
        self.channel_loading_more.set(false);
        self.channel_loading_all.set(false);
        self.channel_about.set(None);
        self.channel_search.set(String::new());
        self.channel_search_results.set(Vec::new());
        let local_channel_items: Vec<FeedItem> = self.feed_items.with_untracked(|items| {
            items
                .iter()
                .filter(|item| {
                    item.video.channel_id == channel_id && item.feed_kind == FeedKind::Videos
                })
                .cloned()
                .collect()
        });
        self.channel_feed_items.set(local_channel_items);
        let route = AppRoute::Channel(channel_id.clone());
        self.navigate(route.clone());
        self.set_tab_title_for_route(&route, tab_label);

        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.channel_gen.get_untracked().wrapping_add(1);
        self.channel_gen.set(generation);
        let tab_gen = self.channel_tab_gen.get_untracked().wrapping_add(1);
        self.channel_tab_gen.set(tab_gen);
        self.channel_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let cid_det = channel_id.clone();
            let cid_feed = channel_id.clone();
            let hint_name = name;
            let res = blocking(move || {
                let details = router.fetch_channel_details(&cid_det).ok();
                let resolved_name = details
                    .as_ref()
                    .map(|d| d.summary.name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(hint_name);
                let page = router
                    .fetch_channel_tab_page(&cid_feed, Some(&resolved_name), FeedKind::Videos, None)
                    .unwrap_or_default();
                (details, page)
            })
            .await;
            if this.channel_gen.get_untracked() != generation {
                return;
            }
            this.channel_loading.set(false);
            if let Ok((details_opt, page)) = res {
                if let Some(details) = details_opt {
                    let resolved_title = details.summary.name.clone();
                    let resolved_avatar = details.summary.avatar_url.clone();
                    let resolved_subs = details.summary.subscriber_count;
                    this.active_channel.set(Some(details));
                    this.sync_subscription_avatar(
                        &channel_id,
                        resolved_avatar,
                        (!resolved_title.trim().is_empty()).then_some(resolved_title.as_str()),
                        resolved_subs,
                    );
                    if !resolved_title.trim().is_empty() {
                        this.set_tab_title_for_route(
                            &AppRoute::Channel(channel_id),
                            resolved_title,
                        );
                    }
                }
                if this.channel_tab_gen.get_untracked() == tab_gen {
                    this.channel_continuation.set(page.continuation);
                    if !page.items.is_empty() {
                        let ids: Vec<VideoId> = page
                            .items
                            .iter()
                            .take(24)
                            .map(|f| f.video.id.clone())
                            .collect();
                        this.channel_feed_items.set(page.items);
                        this.prefetch_dearrow_for_videos(&ids);
                    }
                }
            }
        });
    }

    /// Updates the tab title of any open workspace tab currently pointing at `route`.
    pub(crate) fn set_tab_title_for_route(&self, route: &AppRoute, title: String) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let owned = trimmed.to_owned();
        self.tabs.update(|tabs| {
            for tab in tabs.iter_mut() {
                if &tab.route == route {
                    tab.title = owned.clone();
                }
            }
        });
    }

    /// Subscribes or unsubscribes from `channel_id` within the active profile and persists to SQLite.
    pub(crate) fn toggle_subscription(&self, channel_id: ChannelId, channel_name: String) {
        let profile_id = self.active_profile_id.get_untracked();
        let already = self
            .subscriptions
            .with_untracked(|subs| subs.iter().any(|s| s.channel_id == channel_id));
        if already {
            if self
                .settings
                .with_untracked(|s| s.parental.hide_unsubscribe_button)
                && !self.parental_unlocked.get_untracked()
            {
                return;
            }
            self.subscriptions
                .update(|subs| subs.retain(|s| s.channel_id != channel_id));
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.unsubscribe(&profile_id, &channel_id);
                }
            });
            self.status_toast
                .set(Some(format!("Unsubscribed from {channel_name}")));
        } else {
            let sub = Subscription {
                channel_id: channel_id.clone(),
                channel_name: channel_name.clone(),
                avatar_url: self.resolve_known_channel_avatar(&channel_id),
                subscriber_count: self.resolve_known_channel_subscriber_count(&channel_id),
                folder_id: self.selected_folder_id.get_untracked(),
                rss_etag: None,
                subscribed_at_unix: unix_now(),
            };
            self.subscriptions.update(|subs| subs.push(sub.clone()));
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.upsert_subscription(&profile_id, &sub);
                }
            });
            self.status_toast
                .set(Some(format!("Subscribed to {channel_name}")));
            if !self.is_in_memory {
                if sub.avatar_url.is_none() || sub.subscriber_count.is_none() {
                    self.backfill_missing_subscription_avatars();
                }
                self.refresh_feeds();
            }
        }
    }

    fn resolve_known_channel_subscriber_count(&self, channel_id: &ChannelId) -> Option<u64> {
        self.active_channel
            .with_untracked(|ch| {
                ch.as_ref()
                    .filter(|d| &d.summary.id == channel_id)
                    .and_then(|d| d.summary.subscriber_count)
            })
            .or_else(|| {
                self.search_results.with_untracked(|sr| {
                    sr.items.iter().find_map(|item| match item {
                        SearchResultItem::Channel(c) if &c.id == channel_id => c.subscriber_count,
                        _ => None,
                    })
                })
            })
            .or_else(|| {
                self.subscriptions.with_untracked(|subs| {
                    subs.iter()
                        .find(|s| &s.channel_id == channel_id)
                        .and_then(|s| s.subscriber_count)
                })
            })
    }

    fn resolve_known_channel_avatar(&self, channel_id: &ChannelId) -> Option<String> {
        self.active_channel
            .with_untracked(|ch| {
                ch.as_ref()
                    .filter(|d| &d.summary.id == channel_id)
                    .and_then(|d| d.summary.avatar_url.clone())
            })
            .or_else(|| {
                self.watch_video.with_untracked(|v| {
                    v.as_ref()
                        .filter(|d| &d.summary.channel_id == channel_id)
                        .and_then(|d| d.channel_avatar_url.clone())
                })
            })
            .or_else(|| {
                self.search_results.with_untracked(|sr| {
                    sr.items.iter().find_map(|item| match item {
                        SearchResultItem::Channel(c) if &c.id == channel_id => c.avatar_url.clone(),
                        _ => None,
                    })
                })
            })
            .or_else(|| {
                self.subscriptions.with_untracked(|subs| {
                    subs.iter()
                        .find(|s| &s.channel_id == channel_id)
                        .and_then(|s| s.avatar_url.clone())
                })
            })
    }

    /// Updates a subscribed channel's cached avatar URL, display name, and subscriber count in
    /// memory and SQLite whenever fresher metadata arrives from YouTube.
    pub(crate) fn sync_subscription_avatar(
        &self,
        channel_id: &ChannelId,
        avatar_url: Option<String>,
        resolved_name: Option<&str>,
        subscriber_count: Option<u64>,
    ) {
        let next_avatar = avatar_url
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty());
        if next_avatar.is_none() && subscriber_count.is_none() {
            return;
        }
        let mut updated_sub: Option<Subscription> = None;
        self.subscriptions.update(|subs| {
            if let Some(sub) = subs.iter_mut().find(|s| &s.channel_id == channel_id) {
                let name_changed = resolved_name
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .is_some_and(|n| {
                        sub.channel_name == sub.channel_id.as_str() && n != sub.channel_name
                    });
                let avatar_changed = next_avatar
                    .as_deref()
                    .is_some_and(|url| sub.avatar_url.as_deref() != Some(url));
                let subs_changed =
                    subscriber_count.is_some() && sub.subscriber_count != subscriber_count;
                if avatar_changed || name_changed || subs_changed {
                    if let Some(ref url) = next_avatar {
                        sub.avatar_url = Some(url.clone());
                    }
                    if let Some(count) = subscriber_count {
                        sub.subscriber_count = Some(count);
                    }
                    if name_changed
                        && let Some(n) = resolved_name.map(str::trim).filter(|n| !n.is_empty())
                    {
                        sub.channel_name = n.to_owned();
                    }
                    updated_sub = Some(sub.clone());
                }
            }
        });
        if let Some(sub) = updated_sub {
            let profile_id = self.active_profile_id.get_untracked();
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.upsert_subscription(&profile_id, &sub);
                }
            });
        }
    }

    /// Lazily resolves missing YouTube channel avatars and subscriber counts in the background for
    /// already-subscribed channels so the left sidebar displays real channel icons and subscriber
    /// counts in hover tooltips without manual visits.
    pub(crate) fn backfill_missing_subscription_avatars(&self) {
        if self.is_in_memory {
            return;
        }
        let missing: Vec<ChannelId> = self.subscriptions.with_untracked(|subs| {
            subs.iter()
                .filter(|s| {
                    let avatar_missing = s
                        .avatar_url
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty();
                    let subs_missing = s.subscriber_count.is_none();
                    (avatar_missing || subs_missing)
                        && s.channel_id.as_str().starts_with("UC")
                        && s.channel_id.as_str().len() == 24
                })
                .take(16)
                .map(|s| s.channel_id.clone())
                .collect()
        });
        if missing.is_empty() {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let this = *self;
        self.spawn_on_root(async move {
            let fetched = blocking(move || {
                let mut found: Vec<(ChannelId, Option<String>, String, Option<u64>)> = Vec::new();
                for cid in missing {
                    if let Ok(details) = router.fetch_channel_details(&cid)
                        && (details.summary.avatar_url.is_some()
                            || details.summary.subscriber_count.is_some())
                    {
                        found.push((
                            cid,
                            details.summary.avatar_url,
                            details.summary.name,
                            details.summary.subscriber_count,
                        ));
                    }
                }
                found
            })
            .await;
            if let Ok(items) = fetched {
                for (cid, avatar_url, name, subscriber_count) in items {
                    let resolved = (!name.trim().is_empty()).then_some(name.as_str());
                    this.sync_subscription_avatar(&cid, avatar_url, resolved, subscriber_count);
                }
            }
        });
    }

    /// Creates a new workspace profile and persists it to SQLite.
    pub(crate) fn create_profile(&self) {
        let name = self.new_profile_name.get_untracked();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let seq = self.alloc_seq();
        let Ok(id) = ProfileId::try_new(format!("profile-{seq}")) else {
            return;
        };
        let badge_hex = self
            .palette
            .with_untracked(|p| p.hex("icon-blue").to_owned());
        let profile = Profile {
            id: id.clone(),
            name: trimmed.to_owned(),
            badge_color_hex: badge_hex,
            is_all_channels: false,
            kind: ecclesia_tube_core::WorkspaceKind::Online,
            created_at_unix: unix_now(),
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_profile(&profile);
            }
        });
        self.profiles.update(|list| list.push(profile));
        self.active_profile_id.set(id);
        self.new_profile_name.set(String::new());
    }

    /// Triggers a real background conditional ETag/Last-Modified Atom/RSS refresh across
    /// `Videos`, `Shorts`, and `Live` feeds, persisting validators & cached items in SQLite WAL
    /// and tracking any failed channels for one-click retry.
    pub(crate) fn refresh_feeds(&self) {
        if self.is_in_memory {
            self.feed_status_message
                .set(Some("Local workspace feeds are up to date.".to_owned()));
            return;
        }
        let subs = self.subscriptions.get_untracked();
        let active_kind = self.browse_feed_tab.get_untracked();
        let kinds_to_poll: Vec<FeedKind> =
            if matches!(active_kind, FeedKind::Shorts | FeedKind::Live) {
                vec![active_kind, FeedKind::Videos]
            } else {
                vec![FeedKind::Videos, FeedKind::Shorts, FeedKind::Live]
            };
        let mut targets = Vec::new();
        let mut all_valid_channels: Vec<(ChannelId, String)> = Vec::new();
        let mut channel_names: HashMap<String, String> = HashMap::new();
        for s in subs {
            if !(s.channel_id.as_str().starts_with("UC") && s.channel_id.as_str().len() == 24) {
                continue;
            }
            channel_names.insert(s.channel_id.as_str().to_owned(), s.channel_name.clone());
            all_valid_channels.push((s.channel_id.clone(), s.channel_name.clone()));
            for &kind in &kinds_to_poll {
                targets.push(RssChannelTarget {
                    channel_id: s.channel_id.clone(),
                    channel_name: s.channel_name.clone(),
                    feed_kind: kind,
                    etag: if kind == FeedKind::Videos {
                        s.rss_etag.clone()
                    } else {
                        None
                    },
                    last_modified: None,
                });
            }
        }
        if targets.is_empty() {
            self.feed_status_message.set(Some(
                "No subscribed channels yet. Search for channels or open Explore to subscribe."
                    .to_owned(),
            ));
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let total = targets.len();
        self.feed_failed_channels.set(Vec::new());
        self.feed_status_message
            .set(Some(format!("Refreshing {total} channel feeds...")));
        let (concurrency, fallback_to_api) = self.settings.with_untracked(|s| {
            (
                usize::from(s.subscriptions.rss_poll_concurrency.clamp(1, 16)),
                s.subscriptions.rss_fallback_to_api_on_rate_limit,
            )
        });
        let router_deep = Arc::clone(&router);
        let this = *self;
        self.spawn_on_root(async move {
            let outcome = blocking(move || {
                let cfg = RssBatchConfig {
                    concurrency,
                    max_retries: 1,
                    base_backoff: Duration::from_millis(150),
                    ..RssBatchConfig::default()
                };
                router.refresh_subscriptions_rss(&targets, cfg, None)
            })
            .await;
            match outcome {
                Ok(report) => {
                    let rss_count = report.items.len();
                    let now = unix_now();

                    this.db.with(|db| {
                        if let Some(store) = db.borrow().as_ref() {
                            for val in &report.validators {
                                let _ = store.update_channel_rss_validators(
                                    &val.channel_id,
                                    val.etag.as_deref(),
                                    val.last_modified.as_deref(),
                                    now,
                                );
                            }
                            let mut by_channel: HashMap<(ChannelId, FeedKind), Vec<FeedItem>> =
                                HashMap::new();
                            for item in &report.items {
                                by_channel
                                    .entry((item.video.channel_id.clone(), item.feed_kind))
                                    .or_default()
                                    .push(item.clone());
                            }
                            for ((cid, kind), items) in by_channel {
                                let _ = store.upsert_feed_cache(&cid, kind, &items, now);
                            }
                        }
                    });
                    let pref_ids: Vec<VideoId> = report
                        .items
                        .iter()
                        .take(30)
                        .map(|i| i.video.id.clone())
                        .collect();
                    this.merge_feed_items_live(report.items);
                    this.prefetch_dearrow_for_videos(&pref_ids);

                    // Collect deduplicated channels that failed RSS (e.g. HTTP 503/429 outages).
                    let mut failed_by_channel: HashMap<String, String> = HashMap::new();
                    for (cid, err) in &report.failures {
                        failed_by_channel
                            .entry(cid.as_str().to_owned())
                            .or_insert_with(|| err.clone());
                    }

                    // Determine which channels should run full 2026 InnerTube tab fetches:
                    // 1. Any channel whose RSS feed failed when fallback-to-API is enabled.
                    // 2. Concise subscription lists (<= 8 channels) to load complete uploads
                    //    + real durations beyond YouTube's 15-item RSS cap.
                    let mut innertube_channels: Vec<(ChannelId, String)> = Vec::new();
                    let mut queued_ids: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    if fallback_to_api {
                        for (cid, cname) in &all_valid_channels {
                            if failed_by_channel.contains_key(cid.as_str())
                                && queued_ids.insert(cid.as_str().to_owned())
                            {
                                innertube_channels.push((cid.clone(), cname.clone()));
                            }
                        }
                    }
                    if all_valid_channels.len() <= 8 {
                        for (cid, cname) in &all_valid_channels {
                            if queued_ids.insert(cid.as_str().to_owned()) {
                                innertube_channels.push((cid.clone(), cname.clone()));
                            }
                        }
                    }

                    if !innertube_channels.is_empty() {
                        if !failed_by_channel.is_empty() {
                            this.feed_status_message.set(Some(format!(
                                "RSS unavailable for {} channel(s); loading directly via InnerTube...",
                                failed_by_channel.len()
                            )));
                        }
                        let extra = blocking(move || {
                            let mut merged = Vec::new();
                            let mut recovered: std::collections::HashSet<String> =
                                std::collections::HashSet::new();
                            for (cid, cname) in innertube_channels {
                                let mut channel_ok = false;
                                for &kind in &[FeedKind::Videos, FeedKind::Shorts, FeedKind::Live] {
                                    if let Ok(page) = router_deep.fetch_channel_tab_page(
                                        &cid,
                                        Some(&cname),
                                        kind,
                                        None,
                                    ) {
                                        channel_ok = true;
                                        merged.extend(page.items);
                                    }
                                }
                                if channel_ok {
                                    recovered.insert(cid.as_str().to_owned());
                                }
                            }
                            (merged, recovered)
                        })
                        .await;
                        if let Ok((deep_items, recovered)) = extra {
                            for cid_str in recovered {
                                failed_by_channel.remove(&cid_str);
                            }
                            if !deep_items.is_empty() {
                                let deep_count = deep_items.len();
                                let deep_now = unix_now();
                                this.db.with(|db| {
                                    if let Some(store) = db.borrow().as_ref() {
                                        let mut by_channel: HashMap<
                                            (ChannelId, FeedKind),
                                            Vec<FeedItem>,
                                        > = HashMap::new();
                                        for item in &deep_items {
                                            by_channel
                                                .entry((
                                                    item.video.channel_id.clone(),
                                                    item.feed_kind,
                                                ))
                                                .or_default()
                                                .push(item.clone());
                                        }
                                        for ((cid, kind), items) in by_channel {
                                            let _ =
                                                store.upsert_feed_cache(&cid, kind, &items, deep_now);
                                        }
                                    }
                                });
                                let deep_pref_ids: Vec<VideoId> = deep_items
                                    .iter()
                                    .take(30)
                                    .map(|i| i.video.id.clone())
                                    .collect();
                                this.merge_feed_items_live(deep_items);
                                this.prefetch_dearrow_for_videos(&deep_pref_ids);
                                this.feed_status_message.set(Some(format!(
                                    "Feed sync complete ({deep_count} full channel uploads loaded across Videos, Shorts & Live)"
                                )));
                            } else if failed_by_channel.is_empty() {
                                this.feed_status_message.set(Some(format!(
                                    "Feed sync complete ({rss_count} updated, {} unchanged)",
                                    report.not_modified_count
                                )));
                            }
                        }
                    } else {
                        this.feed_status_message.set(Some(format!(
                            "Feed sync complete ({rss_count} updated, {} unchanged, {} failed)",
                            report.not_modified_count,
                            failed_by_channel.len()
                        )));
                    }

                    // Only display the red retry banner for channels that failed BOTH RSS and
                    // InnerTube fallback, using readable channel names deduplicated per channel.
                    let mut remaining_failures: Vec<String> = failed_by_channel
                        .into_iter()
                        .map(|(cid_str, err)| {
                            let label = channel_names
                                .get(&cid_str)
                                .cloned()
                                .unwrap_or(cid_str);
                            format!("{label} ({err})")
                        })
                        .collect();
                    remaining_failures.sort();
                    this.feed_failed_channels.set(remaining_failures);
                }
                Err(err) => {
                    this.feed_status_message
                        .set(Some(format!("Feed refresh interrupted: {err}")));
                }
            }
        });
    }

    /// Displays a transient global status toast that automatically dismisses after `duration`
    /// unless replaced by a newer toast.
    pub(crate) fn show_transient_toast(&self, msg: impl Into<String>, duration: Duration) {
        let gen_id = self.status_toast_gen.get_untracked().wrapping_add(1);
        self.status_toast_gen.set(gen_id);
        self.status_toast.set(Some(msg.into()));
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(duration, move || {
                if this.status_toast_gen.get_untracked() == gen_id {
                    this.status_toast.set(None);
                }
            }));
        });
    }

    /// Merges newly fetched feed items into `self.feed_items` deduplicated by `(video.id, feed_kind)`,
    /// preserving known RSS timestamps while enriching missing duration and view metadata.
    pub(crate) fn merge_feed_items_live(&self, incoming: Vec<FeedItem>) {
        if incoming.is_empty() {
            return;
        }
        self.feed_items.update(|existing| {
            for mut item in incoming {
                if let Some(prev) = existing
                    .iter_mut()
                    .find(|e| e.video.id == item.video.id && e.feed_kind == item.feed_kind)
                {
                    if prev.video.published_unix.is_some() {
                        // Preserve exact RFC-3339 RSS timestamps over coarse relative estimates.
                        item.video.published_unix = prev.video.published_unix;
                    }
                    if prev.video.duration_secs.is_some() && item.video.duration_secs.is_none() {
                        item.video.duration_secs = prev.video.duration_secs;
                    }
                    if prev.video.view_count.is_some() && item.video.view_count.is_none() {
                        item.video.view_count = prev.video.view_count;
                    }
                    *prev = item;
                } else {
                    existing.push(item);
                }
            }
        });
    }

    fn parental_policy(&self) -> ParentalLockPolicy {
        self.settings.with_untracked(|s| ParentalLockPolicy {
            max_attempts_before_cooldown: s.parental.max_failed_attempts_before_cooldown.max(1),
            base_cooldown_secs: s.parental.cooldown_base_secs.max(5),
            max_cooldown_secs: 900,
        })
    }

    /// Sets a new Argon2id parental lock passphrase persisted directly in SQLite `parental_lock`
    /// (never written into exported `settings.toml` or sync bundles).
    pub(crate) fn set_parental_passphrase(&self) {
        let draft = self.parental_passphrase_draft.get_untracked();
        if draft.trim().len() < 4 {
            self.parental_status
                .set(Some("Passphrase must be at least 4 characters.".to_owned()));
            return;
        }
        let now = unix_now();
        let res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .set_parental_passphrase(draft.trim(), now)
                .map_err(|e| e.to_string()),
            None => Err("local sqlite store unavailable".to_owned()),
        });
        match res {
            Ok(()) => {
                self.parental_has_passphrase.set(true);
                self.parental_unlocked.set(false);
                self.parental_cooldown_secs.set(0);
                self.parental_passphrase_draft.set(String::new());
                self.parental_status.set(Some(
                    "Parental Lock enabled with Argon2id in SQLite.".to_owned(),
                ));
            }
            Err(err) => {
                self.parental_status
                    .set(Some(format!("Unable to set passphrase: {err}")));
            }
        }
    }

    /// Verifies the entered passphrase against SQLite `parental_lock` with exponential cooldown.
    pub(crate) fn unlock_parental_controls(&self) {
        let draft = self.parental_passphrase_draft.get_untracked();
        let policy = self.parental_policy();
        let now = unix_now();
        let res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .verify_parental_unlock(draft.trim(), &policy, now)
                .map_err(|e| e.to_string()),
            None => Err("local sqlite store unavailable".to_owned()),
        });
        match res {
            Ok(ParentalVerificationOutcome::NotConfigured) => {
                self.parental_has_passphrase.set(false);
                self.parental_unlocked.set(true);
                self.parental_cooldown_secs.set(0);
            }
            Ok(ParentalVerificationOutcome::Verified) => {
                self.parental_unlocked.set(true);
                self.parental_cooldown_secs.set(0);
                self.parental_passphrase_draft.set(String::new());
                self.parental_status.set(Some(
                    "Parental Controls unlocked for this session.".to_owned(),
                ));
            }
            Ok(ParentalVerificationOutcome::InvalidPassphrase {
                failed_attempts,
                cooldown_secs,
            }) => {
                self.parental_cooldown_secs.set(cooldown_secs);
                if cooldown_secs > 0 {
                    self.parental_status.set(Some(format!(
                        "Incorrect passphrase ({failed_attempts} attempts). Lockout cooldown: {cooldown_secs}s."
                    )));
                } else {
                    self.parental_status.set(Some(format!(
                        "Incorrect passphrase (attempt {failed_attempts})."
                    )));
                }
            }
            Ok(ParentalVerificationOutcome::CooldownActive { remaining_secs }) => {
                self.parental_cooldown_secs.set(remaining_secs);
                self.parental_status.set(Some(format!(
                    "Too many attempts. Try again in {remaining_secs}s."
                )));
            }
            Err(err) => {
                self.parental_status
                    .set(Some(format!("Verification error: {err}")));
            }
        }
    }

    /// Clears the SQLite Argon2id parental lock after verifying the entered current passphrase.
    pub(crate) fn clear_parental_lock(&self) {
        let draft = self.parental_passphrase_draft.get_untracked();
        let policy = self.parental_policy();
        let now = unix_now();
        if draft.trim().is_empty() {
            self.parental_status.set(Some(
                "Enter your current passphrase to remove Parental Lock.".to_owned(),
            ));
            return;
        }
        let res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .clear_parental_passphrase(draft.trim(), &policy, now)
                .map_err(|e| e.to_string()),
            None => Err("local sqlite store unavailable".to_owned()),
        });
        match res {
            Ok(
                ParentalVerificationOutcome::Verified | ParentalVerificationOutcome::NotConfigured,
            ) => {
                self.parental_has_passphrase.set(false);
                self.parental_unlocked.set(true);
                self.parental_cooldown_secs.set(0);
                self.parental_passphrase_draft.set(String::new());
                self.update_settings(|s| s.parental.passphrase_hash = None);
                self.parental_status
                    .set(Some("Parental Lock removed.".to_owned()));
            }
            Ok(ParentalVerificationOutcome::InvalidPassphrase { cooldown_secs, .. }) => {
                self.parental_cooldown_secs.set(cooldown_secs);
                self.parental_status.set(Some(
                    "Current passphrase did not match; Parental Lock unchanged.".to_owned(),
                ));
            }
            Ok(ParentalVerificationOutcome::CooldownActive { remaining_secs }) => {
                self.parental_cooldown_secs.set(remaining_secs);
                self.parental_status.set(Some(format!(
                    "Lockout cooldown active ({remaining_secs}s remaining)."
                )));
            }
            Err(err) => {
                self.parental_status
                    .set(Some(format!("Unable to clear Parental Lock: {err}")));
            }
        }
    }

    /// Re-scans installed Ed25519 packs and system binaries using `PackManager`, reloading `libmpv`
    /// live if it was previously unavailable.
    pub(crate) fn refresh_packs(&self) {
        let cards = self.pack_manager.with(|mgr| make_pack_cards(mgr));
        let found = if let Some(engine) = self.mpv_engine_arc() {
            if !engine.is_available() {
                let packs_dir = self.packs_dir.with(|dir| dir.clone());
                let _ = engine.reload_runtime(None, Some(packs_dir));
            }
            self.libmpv_init_error.set(engine.init_error());
            engine.is_available()
        } else {
            self.packs_dir.with(|dir| is_libmpv_available(Some(dir)))
        };
        self.libmpv_available.set(found);
        self.packs.set(cards);
        self.status_toast
            .set(Some("Runtime pack inventory refreshed".to_owned()));
    }

    /// Updates encrypted CRDT multi-device sync transport configuration and persists `settings.sync`.
    pub(crate) fn set_sync_transport(&self, transport: SyncTransportKind) {
        self.update_sync_settings(|s| s.transport = transport);
    }

    /// Exports local profiles JSON via `ecclesia_tube_store::Store::export_profiles_json`.
    pub(crate) fn export_local_backup_json(&self) {
        let result = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store.export_profiles_json().map_err(|e| e.to_string()),
            None => Err("local sqlite store unavailable".to_owned()),
        });
        match result {
            Ok(json) => {
                let bytes = json.len();
                drop(set_clipboard_text(json));
                self.export_status.set(Some(format!(
                    "Exported local profiles JSON ({bytes} bytes copied to clipboard)."
                )));
            }
            Err(err) => {
                self.export_status
                    .set(Some(format!("Export failed: {err}")));
            }
        }
    }

    /// Clears local watch history in memory and SQLite.
    pub(crate) fn clear_watch_history(&self) {
        self.history.set(Vec::new());
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.clear_history();
            }
        });
        self.status_toast
            .set(Some("Local watch history cleared".to_owned()));
    }

    /// Clears local search history in memory and SQLite.
    pub(crate) fn clear_search_history(&self) {
        self.search_history.set(Vec::new());
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.clear_search_history();
            }
        });
        self.status_toast
            .set(Some("Local search history cleared".to_owned()));
    }

    /// Updates a SponsorBlock category action in settings.
    pub(crate) fn set_sponsor_category_action(
        &self,
        category: SponsorCategory,
        action: SponsorAction,
    ) {
        self.update_settings(|s| {
            if let Some(rule) = s
                .enrichment
                .sponsor_rules
                .iter_mut()
                .find(|r| r.category == category)
            {
                rule.action = action;
            }
        });
    }

    /// Updates preferred stream transport mode (`AdaptiveDash`, `Progressive`, `AudioOnly`, `Hls`).
    pub(crate) fn set_stream_format_mode(&self, mode: StreamFormatMode) {
        self.update_settings(|s| s.player.format_mode = mode);
        let audio = matches!(mode, StreamFormatMode::AudioOnly);
        self.audio_only.set(audio);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_audio_only(audio);
        }
    }

    /// Opens the standalone resizable Settings window at `category` (honoring `lock_settings_view`).
    pub(crate) fn open_settings(&self, category: SettingsCategory) {
        if self
            .settings
            .with_untracked(|s| s.parental.lock_settings_view)
            && self.parental_has_passphrase.get_untracked()
            && !self.parental_unlocked.get_untracked()
            && category != SettingsCategory::Parental
        {
            self.settings_category.set(SettingsCategory::Parental);
            self.settings_window_open.set(true);
            self.parental_status.set(Some(
                "Unlock Parental Controls to modify other Settings sections.".to_owned(),
            ));
            return;
        }
        self.settings_category.set(category);
        self.settings_window_open.set(true);
    }
}
