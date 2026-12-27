//! Pure-vector `OnceLock`-cached SVG icon registry supporting Monochrome and
//! Luminous Colors (8-tone Day/Night/High-Contrast jewel palette) and `14..=36 px` scale.

use std::cell::RefCell;
use std::collections::HashMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ecclesia_tube_core::IconColorMode;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::ui::theme::ThemePalette;

/// Minimum allowed configurable UI icon size in logical pixels.
pub const MIN_ICON_PX: u16 = 14;

/// Maximum allowed configurable UI icon size in logical pixels.
pub const MAX_ICON_PX: u16 = 36;

/// Clamps a requested UI icon size into the supported `14..=36 px` range.
#[must_use]
pub const fn clamp_icon_size(size_px: u16) -> f32 {
    if size_px < MIN_ICON_PX {
        MIN_ICON_PX as f32
    } else if size_px > MAX_ICON_PX {
        MAX_ICON_PX as f32
    } else {
        size_px as f32
    }
}

/// Curated 8-tone jewel palette roles for opt-in Luminous Colors icon tinting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconTone {
    /// Cornflower blue (navigation, subscriptions, search, channels).
    Blue,
    /// Coral red (playback, live, watch, destructive actions).
    Coral,
    /// Emerald mint (SponsorBlock, downloads, offline library, verified, sync).
    Emerald,
    /// Lavender violet (playlists, queue, transcripts, chapters, DeArrow).
    Violet,
    /// Warm honey amber (favorites, quick bookmark, speed, warnings).
    Amber,
    /// Sky teal (audio, captions, loudness, PiP, mini-player).
    Teal,
    /// Warm rose (profiles, themes, appearance, app icons, likes).
    Rose,
    /// Cool slate-indigo (history, privacy, proxy, parental lock, packs, settings).
    Indigo,
}

impl IconTone {
    /// Corresponding semantic hex token key in `app/themes/*.toml`.
    #[must_use]
    pub const fn token_key(self) -> &'static str {
        match self {
            Self::Blue => "icon-blue",
            Self::Coral => "icon-coral",
            Self::Emerald => "icon-emerald",
            Self::Violet => "icon-violet",
            Self::Amber => "icon-amber",
            Self::Teal => "icon-teal",
            Self::Rose => "icon-rose",
            Self::Indigo => "icon-indigo",
        }
    }
}

/// Complete pure-vector icon catalog for Ecclesia Tube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconId {
    // Window caption controls (Precision Miter 4-button frame)
    /// `[v]` Tab list dropdown chevron (75-degree softly rounded vector).
    WindowTabDropdown,
    /// `[-]` Minimize horizontal rule.
    WindowMinimize,
    /// `[[]]` Maximize single square.
    WindowMaximize,
    /// `[[]]` Restore overlapping squares.
    WindowRestore,
    /// `[x]` Close 45-degree mitered cross.
    WindowClose,

    // Navigation & Shell
    /// Subscriptions home feed.
    Subscriptions,
    /// Subscribed channels list.
    Channels,
    /// Explore / Trending / Discovery compass.
    Explore,
    /// Ephemeral watch queue.
    Queue,
    /// Playlists stack.
    Playlists,
    /// Watch history clock.
    History,
    /// Downloads arrow-down tray.
    Downloads,
    /// Offline library drive/check.
    Offline,
    /// Nested subscription folder.
    Folder,
    /// Settings gear.
    Settings,
    /// Profile / Workspace switcher badge.
    Profile,
    /// Left sidebar expand/collapse toggle (smaller left strip shaded + 3 lines).
    Sidebar,
    /// Right panel / context drawer toggle (mirrored smaller right strip shaded + 3 lines).
    PanelRight,
    /// Back arrow (LTR left).
    ArrowBack,
    /// Forward arrow (LTR right).
    ArrowForward,
    /// Refresh circular arrows.
    Refresh,
    /// Search magnifying glass.
    Search,
    /// Search filter sliders.
    Filter,
    /// Command palette (`Ctrl+K`) spark/terminal glyph.
    Command,
    /// Plus / New tab / Create.
    Plus,
    /// Small close X for tabs/chips.
    CloseSmall,
    /// Checkmark (pure vector calligraphic check).
    Check,
    /// Chevron down.
    ChevronDown,
    /// Chevron right.
    ChevronRight,
    /// Grid layout.
    Grid,
    /// List layout.
    ListView,
    /// Pin tab / Pinned HUD thumbtack.
    Pin,
    /// Tilted unlocked pin indicating taskbar-style HUD auto-hide.
    PinAutoHide,
    /// Overflow vertical dots.
    More,

    // Watch Stage & Player HUD
    /// Play triangle.
    Play,
    /// Pause twin bars.
    Pause,
    /// Previous track.
    SkipBack,
    /// Next track.
    SkipForward,
    /// Volume on.
    VolumeHigh,
    /// Volume muted.
    VolumeMute,
    /// Subtitles / Captions frame.
    Captions,
    /// Playback speed gauge.
    Speed,
    /// Decrease playback speed indicator.
    SpeedDown,
    /// Increase playback speed indicator.
    SpeedUp,
    /// Stop playback square.
    StopSquare,
    /// Return from floating PiP back to the Watch tab.
    BackToTab,
    /// Quality / Resolution badge.
    Quality,
    /// Audio-only headphones.
    AudioOnly,
    /// Theater wide frame.
    Theater,
    /// Expand player frame with corner brackets (below-player enhancement bar).
    ExpandPlayer,
    /// Fullscreen expand corners.
    Fullscreen,
    /// Corner mini-player dock.
    MiniPlayer,
    /// Floating Picture-in-Picture window.
    PictureInPicture,
    /// A-B repeat loop.
    Loop,
    /// Shuffle queue.
    Shuffle,
    /// Camera screenshot.
    Screenshot,
    /// External player launch arrow.
    ExternalLink,
    /// Stats for Nerds telemetry chart.
    Stats,
    /// Audio volume booster (up to 10x gain + bass boost).
    VolumeBoost,
    /// Real-time video color/filter sliders.
    Sliders,
    /// Video filters framed sparkles icon.
    VideoFilters,
    /// Horizontal mirror flip transform.
    FlipHorizontal,
    /// Vertical mirror flip transform.
    FlipVertical,
    /// Clockwise 90-degree rotation transform.
    RotateCw,
    /// Cinema Dimming lights-out movie clapperboard toggle.
    CinemaDim,
    /// Whole-video continuous repeat loop.
    RepeatOne,
    /// Distraction-free player focus screen with eye overlay.
    FocusScreen,
    /// Diagnostics / Stats / Developer angle brackets (`</>`).
    CodeBrackets,

    // Enrichment, Study, Library & Privacy
    /// SponsorBlock shield.
    Shield,
    /// DeArrow clean-title wand.
    Sparkle,
    /// Bookmarks / Watch Later ribbon.
    Bookmark,
    /// Chapters list.
    Chapters,
    /// Interactive transcript lines.
    Transcript,
    /// Live chat / Comments bubble.
    Chat,
    /// Like thumb up.
    ThumbUp,
    /// Dislike thumb down.
    ThumbDown,
    /// Share arrow.
    Share,
    /// Distraction-Free eye-off focus icon.
    FocusMode,
    /// Parental lock padlock.
    Lock,
    /// Proxy / Tor globe.
    Globe,
    /// Optional runtime packs box.
    Package,
    /// Sync arrows.
    Sync,
    /// Keyboard shortcuts.
    Keyboard,
    /// Appearance palette / swatch.
    Palette,
    /// Trash / Delete.
    Trash,
    /// Live broadcast waves.
    RadioLive,
    /// Diagonal 3-line corner resize grip for resizable floating windows (e.g., PiP).
    ResizeCorner,
    /// QR code share matrix icon.
    QrCode,
    /// Open local directory folder icon.
    FolderOpen,
    /// Copy to clipboard overlapping pages icon.
    Copy,
    /// Edit / rename pencil icon.
    Edit,
    /// Undo curved return arrow icon.
    Undo,
    /// Export / upload / submit tray arrow icon.
    Upload,
    /// Warning / playability alert triangle icon.
    AlertTriangle,
    /// Keyboard shortcuts cheat-sheet help circle icon.
    HelpCircle,
    /// Hashtag exploration grid icon.
    Hash,
    /// Watch time analytics / heatmap bar chart icon.
    BarChart,
    /// Playlist / queue repeat icon.
    Repeat,
    /// Insert video next in queue icon.
    PlayNext,
    /// Saved search / favorite star icon.
    Star,
    /// Local music note glyph for the Local Media workspace.
    MusicNote,
    /// Local storage drive glyph for switching to the Local Media workspace.
    HardDrive,
    /// Scissors glyph for lossless A-B clip and audio snippet export.
    Scissors,
}

impl IconId {
    /// Semantic [`IconTone`] assigned when `IconColorMode::LuminousColors` is active.
    #[must_use]
    pub const fn tone(self) -> IconTone {
        match self {
            Self::Subscriptions
            | Self::Channels
            | Self::Explore
            | Self::ArrowBack
            | Self::ArrowForward
            | Self::Refresh
            | Self::Search
            | Self::Filter
            | Self::Sidebar
            | Self::PanelRight
            | Self::Grid
            | Self::ListView
            | Self::ExternalLink
            | Self::Share
            | Self::ChevronDown
            | Self::ChevronRight
            | Self::WindowTabDropdown => IconTone::Blue,

            Self::Play
            | Self::Pause
            | Self::StopSquare
            | Self::SkipBack
            | Self::SkipForward
            | Self::RadioLive
            | Self::Trash
            | Self::WindowClose
            | Self::CloseSmall => IconTone::Coral,

            Self::Shield
            | Self::Downloads
            | Self::Offline
            | Self::HardDrive
            | Self::Check
            | Self::Sync
            | Self::WindowMaximize
            | Self::WindowRestore => IconTone::Emerald,

            Self::Queue
            | Self::Playlists
            | Self::MusicNote
            | Self::Folder
            | Self::FolderOpen
            | Self::Chapters
            | Self::Transcript
            | Self::Sparkle
            | Self::Command
            | Self::Plus
            | Self::Hash
            | Self::PlayNext => IconTone::Violet,

            Self::Bookmark
            | Self::Speed
            | Self::SpeedDown
            | Self::SpeedUp
            | Self::Pin
            | Self::PinAutoHide
            | Self::Loop
            | Self::Scissors
            | Self::Repeat
            | Self::RepeatOne
            | Self::Shuffle
            | Self::CinemaDim
            | Self::AlertTriangle
            | Self::Star
            | Self::WindowMinimize => IconTone::Amber,

            Self::VolumeHigh
            | Self::VolumeMute
            | Self::VolumeBoost
            | Self::Captions
            | Self::AudioOnly
            | Self::Theater
            | Self::ExpandPlayer
            | Self::Fullscreen
            | Self::MiniPlayer
            | Self::PictureInPicture
            | Self::BackToTab
            | Self::Screenshot
            | Self::Sliders
            | Self::VideoFilters
            | Self::FlipHorizontal
            | Self::FlipVertical
            | Self::RotateCw
            | Self::Quality
            | Self::QrCode
            | Self::BarChart => IconTone::Teal,

            Self::Profile
            | Self::Palette
            | Self::ThumbUp
            | Self::ThumbDown
            | Self::Chat
            | Self::FocusMode
            | Self::FocusScreen
            | Self::Edit
            | Self::Undo => IconTone::Rose,

            Self::History
            | Self::Settings
            | Self::Lock
            | Self::Globe
            | Self::Package
            | Self::Keyboard
            | Self::Stats
            | Self::CodeBrackets
            | Self::More
            | Self::ResizeCorner
            | Self::Copy
            | Self::Upload
            | Self::HelpCircle => IconTone::Indigo,
        }
    }

    const fn svg_body(self) -> (&'static str, &'static str) {
        // Returns (stroke_linejoin, inner SVG elements on a 24x24 viewBox).
        match self {
            Self::WindowTabDropdown => ("round", r#"<path d="M6.5 9.5L12 15l5.5-5.5"/>"#),
            Self::WindowMinimize => ("miter", r#"<path d="M5 12h14"/>"#),
            Self::WindowMaximize => (
                "miter",
                r#"<rect x="5" y="5" width="14" height="14" rx="1"/>"#,
            ),
            Self::WindowRestore => (
                "miter",
                r#"<rect x="4.5" y="8" width="11.5" height="11.5" rx="1"/><path d="M8 8V5.5a1 1 0 0 1 1-1h10.5a1 1 0 0 1 1 1V16a1 1 0 0 1-1 1H16"/>"#,
            ),
            Self::WindowClose => ("miter", r#"<path d="M6 6l12 12M18 6L6 18"/>"#),

            Self::Subscriptions => (
                "round",
                r#"<rect x="3" y="8" width="18" height="12" rx="2"/><path d="M6 5h12M9 2h6"/><polygon points="10,11 16,14 10,17" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Channels => (
                "round",
                r#"<circle cx="9" cy="8" r="3.5"/><path d="M3 19a6 6 0 0 1 12 0"/><circle cx="17.5" cy="9" r="2.5"/><path d="M16 14.5a4.5 4.5 0 0 1 5 4.5"/>"#,
            ),
            Self::Explore => (
                "round",
                r#"<circle cx="12" cy="12" r="9"/><polygon points="16.2,7.8 14.1,14.1 7.8,16.2 9.9,9.9"/>"#,
            ),
            Self::Queue => (
                "round",
                r#"<path d="M4 6h16M4 11h11M4 16h8"/><polygon points="16,13 21,16 16,19" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Playlists => (
                "round",
                r#"<path d="M4 6h12M4 11h12M4 16h8"/><path d="M17 12v7"/><circle cx="15" cy="19" r="2"/><path d="M17 12l4-1"/>"#,
            ),
            Self::History => (
                "round",
                r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.49-6.01L3.5 8.5"/><path d="M3.5 3.5v5h5"/><path d="M12 7.5V12l3.2 2"/>"#,
            ),
            Self::Downloads => (
                "round",
                r#"<path d="M12 3v12m0 0l-4.5-4.5M12 15l4.5-4.5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>"#,
            ),
            Self::Offline => (
                "round",
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M8.5 12.5l2.5 2.5 5-5.5"/>"#,
            ),
            Self::Folder => (
                "round",
                r#"<path d="M3 7a2 2 0 0 1 2-2h4.2l2 2.4H19a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/>"#,
            ),
            Self::Settings => (
                "round",
                r#"<circle cx="12" cy="12" r="5.6" stroke-width="2.4"/><circle cx="12" cy="12" r="2.7" stroke-width="1.3"/><path d="M12 5.9V3.1M15.59 7.07l1.64-2.26M17.8 10.12l2.66-.86M17.8 13.88l2.66.86M15.59 16.93l1.64 2.26M12 18.1v2.8M8.41 16.93l-1.64 2.26M6.2 13.88l-2.66.86M6.2 10.12l-2.66-.86M8.41 7.07L6.77 4.81" stroke-width="2.1" stroke-linecap="butt"/>"#,
            ),
            Self::Profile => (
                "round",
                r#"<circle cx="12" cy="8.5" r="3.5"/><path d="M4.5 19.5a7.5 7.5 0 0 1 15 0"/>"#,
            ),
            Self::Sidebar => (
                "round",
                r#"<path d="M9.5 3.5H6A3.5 3.5 0 0 0 2.5 7v10A3.5 3.5 0 0 0 6 20.5h3.5Z" fill="currentColor" fill-opacity="0.22" stroke="none"/><rect x="2.5" y="3.5" width="19" height="17" rx="3.5" stroke-width="1.8"/><path d="M9.5 3.5v17" stroke-width="1.8"/><path d="M4.8 7.5h2.6M4.8 10.5h2.6M4.8 13.5h2.6" stroke-width="1.6"/>"#,
            ),
            Self::PanelRight => (
                "round",
                r#"<path d="M14.5 3.5H18A3.5 3.5 0 0 1 21.5 7v10A3.5 3.5 0 0 1 18 20.5h-3.5Z" fill="currentColor" fill-opacity="0.22" stroke="none"/><rect x="2.5" y="3.5" width="19" height="17" rx="3.5" stroke-width="1.8"/><path d="M14.5 3.5v17" stroke-width="1.8"/><path d="M16.6 7.5h2.6M16.6 10.5h2.6M16.6 13.5h2.6" stroke-width="1.6"/>"#,
            ),
            Self::ArrowBack => ("round", r#"<path d="M19 12H5m0 0l6-6m-6 6l6 6"/>"#),
            Self::ArrowForward => ("round", r#"<path d="M5 12h14m0 0l-6-6m6 6l-6 6"/>"#),
            Self::Refresh => (
                "round",
                r#"<path d="M20 12a8 8 0 1 1-2.34-5.66L20 8.5"/><path d="M20 3.5v5h-5"/>"#,
            ),
            Self::Search => (
                "round",
                r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.1 15.1L20.5 20.5"/>"#,
            ),
            Self::Filter => (
                "round",
                r#"<path d="M3.5 5h17l-6.5 7.5V19l-4-2v-4.5L3.5 5Z"/>"#,
            ),
            Self::Command => (
                "round",
                r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3Z"/>"#,
            ),
            Self::Plus => ("round", r#"<path d="M12 5v14M5 12h14"/>"#),
            Self::CloseSmall => ("round", r#"<path d="M7 7l10 10M17 7L7 17"/>"#),
            Self::Check => ("round", r#"<path d="M5 12.5l4.5 4.5L19.5 7"/>"#),
            Self::ChevronDown => ("round", r#"<path d="M6 9l6 6 6-6"/>"#),
            Self::ChevronRight => ("round", r#"<path d="M9 6l6 6-6 6"/>"#),
            Self::Grid => (
                "round",
                r#"<rect x="3.5" y="3.5" width="7" height="7" rx="1.2"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.2"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.2"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.2"/>"#,
            ),
            Self::ListView => (
                "round",
                r#"<path d="M8 6h12M8 12h12M8 18h12"/><circle cx="4" cy="6" r="1" fill="currentColor"/><circle cx="4" cy="12" r="1" fill="currentColor"/><circle cx="4" cy="18" r="1" fill="currentColor"/>"#,
            ),
            Self::Pin => (
                "round",
                r#"<path d="M12 16.5V21" stroke-width="2"/><path d="M8.5 4h7l-.8 5 2.8 3v2H6.5v-2l2.8-3-.8-5Z" fill="currentColor" stroke-width="1.6"/>"#,
            ),
            Self::PinAutoHide => (
                "round",
                r#"<g transform="rotate(38 12 12)"><path d="M12 16.5V21" stroke-width="1.9"/><path d="M8.5 4.5h7l-.8 4.8 2.8 2.9v1.8H6.5v-1.8l2.8-2.9-.8-4.8Z" stroke-width="1.9"/></g>"#,
            ),
            Self::More => (
                "round",
                r#"<circle cx="12" cy="5.5" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="18.5" r="1.4" fill="currentColor" stroke="none"/>"#,
            ),

            Self::Play => (
                "round",
                r#"<path d="M7.5 5.2L19 12 7.5 18.8Z" fill="currentColor" stroke-width="1.3"/>"#,
            ),
            Self::Pause => (
                "round",
                r#"<rect x="6.4" y="4.8" width="3.8" height="14.4" rx="1.2" fill="currentColor" stroke="none"/><rect x="13.8" y="4.8" width="3.8" height="14.4" rx="1.2" fill="currentColor" stroke="none"/>"#,
            ),
            Self::SkipBack => (
                "round",
                r#"<rect x="5.4" y="5.4" width="2.2" height="13.2" rx="0.9" fill="currentColor" stroke="none"/><path d="M18.4 6L9.4 12l9 6Z" fill="currentColor" stroke-width="1.2"/>"#,
            ),
            Self::SkipForward => (
                "round",
                r#"<path d="M5.6 6l9 6-9 6Z" fill="currentColor" stroke-width="1.2"/><rect x="16.4" y="5.4" width="2.2" height="13.2" rx="0.9" fill="currentColor" stroke="none"/>"#,
            ),
            Self::VolumeHigh => (
                "round",
                r#"<path d="M4.4 9.2h3.4l4.7-4c.5-.4 1.2-.1 1.2.5v12.6c0 .6-.7.9-1.2.5l-4.7-4H4.4c-.6 0-1-.4-1-1v-3.6c0-.6.4-1 1-1Z" fill="currentColor" stroke="none"/><path d="M16.5 8.8a4.6 4.6 0 0 1 0 6.4M19.1 6.2a8.2 8.2 0 0 1 0 11.6" stroke-width="1.9"/>"#,
            ),
            Self::VolumeMute => (
                "round",
                r#"<path d="M4.4 9.2h3.4l4.7-4c.5-.4 1.2-.1 1.2.5v12.6c0 .6-.7.9-1.2.5l-4.7-4H4.4c-.6 0-1-.4-1-1v-3.6c0-.6.4-1 1-1Z" fill="currentColor" stroke="none"/><path d="M16.4 9.5l4.8 5M21.2 9.5l-4.8 5" stroke-width="2"/>"#,
            ),
            Self::Captions => (
                "round",
                r#"<rect x="2.5" y="5" width="19" height="14" rx="2.4" stroke-width="2"/><path d="M11.05 10.1a2.35 2.35 0 1 0 0 3.8M16.68 10.1a2.35 2.35 0 1 0 0 3.8" stroke-width="1.9"/>"#,
            ),
            Self::Speed => (
                "round",
                r#"<path d="M19.23 10.28A7.8 7.8 0 0 1 17.98 18.21H6.02A7.8 7.8 0 0 1 15.66 6.31" stroke-width="2.2"/><circle cx="11.8" cy="14.4" r="1.85" fill="currentColor" stroke="none"/><polygon points="10.82,13.47 18.8,7 12.78,15.33" fill="currentColor" stroke="none"/>"#,
            ),
            Self::SpeedDown => (
                "round",
                r#"<path d="M19.38 12.97A7.6 7.6 0 0 1 17.62 18.39H5.98A7.6 7.6 0 0 1 4.75 10.65M8 6.92A7.6 7.6 0 0 1 11.8 5.9" stroke-width="2.15"/><circle cx="12" cy="14.6" r="1.8" fill="currentColor" stroke="none"/><polygon points="11,15.5 5.1,7.4 13,13.7" fill="currentColor" stroke="none"/><path d="M17.2 3.2a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 1 0 0-8.4ZM14.9 6.65h4.6v1.5h-4.6v-1.5Z" fill="currentColor" fill-rule="evenodd" stroke="none"/>"#,
            ),
            Self::SpeedUp => (
                "round",
                r#"<path d="M19.25 10.65A7.6 7.6 0 0 1 18.02 18.39H6.38A7.6 7.6 0 0 1 4.62 12.97M12.2 5.9a7.6 7.6 0 0 1 3.8 1.02" stroke-width="2.15"/><circle cx="12" cy="14.6" r="1.8" fill="currentColor" stroke="none"/><polygon points="11,13.7 18.9,7.4 13,15.5" fill="currentColor" stroke="none"/><path d="M6.8 3.2a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 1 0 0-8.4ZM6.05 5.1h1.5v1.55H9.1v1.5H7.55V9.7h-1.5V8.15H4.5v-1.5h1.55V5.1Z" fill="currentColor" fill-rule="evenodd" stroke="none"/>"#,
            ),
            Self::StopSquare => (
                "miter",
                r#"<rect x="5" y="5" width="14" height="14" fill="currentColor" stroke="none"/>"#,
            ),
            Self::BackToTab => (
                "round",
                r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M15 14l-5-5m0 0h4.5M10 9v4.5"/>"#,
            ),
            Self::Quality => (
                "round",
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M7 15V9m0 3h3m0-3v6M14 9h2a2 2 0 0 1 2 2v2a2 2 0 0 1-2 2h-2V9z"/>"#,
            ),
            Self::AudioOnly => (
                "round",
                r#"<path d="M4 13a8 8 0 0 1 16 0"/><rect x="3" y="13" width="4" height="6" rx="1.5"/><rect x="17" y="13" width="4" height="6" rx="1.5"/>"#,
            ),
            Self::Theater => (
                "round",
                r#"<rect x="2.5" y="4.5" width="19" height="15" rx="2.4" stroke-width="2"/><path d="M2.5 16h19" stroke-width="1.8"/><path d="M9.6 8L6.8 10.4l2.8 2.4M14.4 8l2.8 2.4-2.8 2.4" stroke-width="1.95"/>"#,
            ),
            Self::ExpandPlayer => (
                "miter",
                r#"<rect x="3" y="5" width="18" height="14" stroke-width="2.1"/><path d="M6.5 11.2V8.2h3M17.5 12.8v3h-3" stroke-width="2.1" stroke-linecap="square"/>"#,
            ),
            Self::Fullscreen => (
                "round",
                r#"<path d="M4.6 9.6V4.6h5M4.6 4.6l5.6 5.6M19.4 14.4v5h-5M19.4 19.4l-5.6-5.6" stroke-width="2.1"/>"#,
            ),
            Self::MiniPlayer => (
                "round",
                r#"<rect x="2.5" y="4.5" width="19" height="15" rx="2.4" stroke-width="2"/><rect x="11.6" y="11.2" width="7.2" height="5.4" rx="1.1" fill="currentColor" stroke="none"/>"#,
            ),
            Self::PictureInPicture => (
                "miter",
                r#"<rect x="7" y="8.5" width="14" height="11" stroke-width="2.1"/><rect x="3" y="3.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="6.1" y="3.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="9.2" y="3.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="12.3" y="3.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="15.4" y="3.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="3" y="6.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="3" y="9.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="3" y="12.8" width="2" height="2" fill="currentColor" stroke="none"/><rect x="3" y="15.8" width="2" height="2" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Loop => (
                "round",
                r#"<path d="M17 2l3 3-3 3"/><path d="M4 11V9a4 4 0 0 1 4-4h12"/><path d="M7 22l-3-3 3-3"/><path d="M20 13v2a4 4 0 0 1-4 4H4"/>"#,
            ),
            Self::Shuffle => (
                "round",
                r#"<path d="M16 4h4v4M4 19L20 4M16 20h4v-4M14.5 14.5L20 20M4 5l5.5 5.5"/>"#,
            ),
            Self::Screenshot => (
                "round",
                r#"<path d="M3.5 8.2a1.8 1.8 0 0 1 1.8-1.8h2.6l1.3-2h5.6l1.3 2h2.6a1.8 1.8 0 0 1 1.8 1.8v9.4a1.8 1.8 0 0 1-1.8 1.8H5.3a1.8 1.8 0 0 1-1.8-1.8V8.2Z" stroke-width="2.15"/><circle cx="12" cy="13" r="3.5" stroke-width="2.15"/>"#,
            ),
            Self::ExternalLink => (
                "round",
                r#"<path d="M14 4h6v6M10 14L20 4"/><path d="M18 13v6a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 19V7.5A1.5 1.5 0 0 1 5.5 6H11"/>"#,
            ),
            Self::Stats => ("round", r#"<path d="M4 19h16M7 16v-5M12 16V7M17 16v-8"/>"#),
            Self::VolumeBoost => (
                "round",
                r#"<polygon points="13.4,5.6 8.8,13 12,13 10.6,18.4 15.2,11 12,11" fill="currentColor" stroke="none"/><path d="M7.5 8.2a5.8 5.8 0 0 0 0 7.6M4.7 5.4a9.4 9.4 0 0 0 0 13.2M16.5 8.2a5.8 5.8 0 0 1 0 7.6M19.3 5.4a9.4 9.4 0 0 1 0 13.2" stroke-width="2"/>"#,
            ),
            Self::Sliders => (
                "round",
                r#"<path d="M4 7h16M4 12h16M4 17h16"/><circle cx="9" cy="7" r="2" fill="currentColor"/><circle cx="15" cy="12" r="2" fill="currentColor"/><circle cx="10" cy="17" r="2" fill="currentColor"/>"#,
            ),
            Self::VideoFilters => (
                "miter",
                r#"<rect x="3" y="5" width="18" height="14" stroke-width="2.1"/><path d="M9.6 9.9l.95 2.55 2.55.95-2.55.95-.95 2.55-.95-2.55-2.55-.95 2.55-.95.95-2.55Z" fill="currentColor" stroke="none"/><path d="M15.2 7.3l.68 1.82 1.82.68-1.82.68-.68 1.82-.68-1.82-1.82-.68 1.82-.68.68-1.82Z" fill="currentColor" stroke="none"/>"#,
            ),
            Self::FlipHorizontal => (
                "miter",
                r#"<path d="M9.2 5H5v14h4.2M12 3v18" stroke-width="2.1" stroke-linecap="butt"/><rect x="14.4" y="4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="17.4" y="4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="17.4" y="7.5" width="2" height="2" fill="currentColor" stroke="none"/><rect x="17.4" y="11" width="2" height="2" fill="currentColor" stroke="none"/><rect x="17.4" y="14.5" width="2" height="2" fill="currentColor" stroke="none"/><rect x="17.4" y="18" width="2" height="2" fill="currentColor" stroke="none"/><rect x="14.4" y="18" width="2" height="2" fill="currentColor" stroke="none"/>"#,
            ),
            Self::FlipVertical => (
                "miter",
                r#"<path d="M5 9.2V5h14v4.2M3 12h18" stroke-width="2.1" stroke-linecap="butt"/><rect x="4" y="14.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="4" y="17.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="7.5" y="17.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="11" y="17.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="14.5" y="17.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="18" y="17.4" width="2" height="2" fill="currentColor" stroke="none"/><rect x="18" y="14.4" width="2" height="2" fill="currentColor" stroke="none"/>"#,
            ),
            Self::RotateCw => (
                "round",
                r#"<path d="M20 11a8 8 0 1 1-2.34-5.66L20 7.7"/><path d="M20 3v4.7h-4.7"/><rect x="9" y="10" width="6" height="5" rx="1"/>"#,
            ),
            Self::CinemaDim => (
                "round",
                r#"<path d="M3.5 9.8h17v8.2a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V9.8Z" stroke-width="2.1"/><path d="M3.5 9.8V6.2c0-.6.5-1 1-1h2.4l2 4.6H3.5ZM8.6 5.2h2.7l2 4.6h-2.7l-2-4.6ZM13 5.2h2.7l2 4.6H15l-2-4.6ZM17.4 5.2h2.1c.6 0 1 .4 1 1v3.6h-1.1l-2-4.6Z" fill="currentColor" stroke="none"/>"#,
            ),
            Self::RepeatOne => (
                "miter",
                r#"<path d="M5.5 11.2V7.2h10.5M18.5 12.8v4H8" stroke-width="2.2" stroke-linecap="butt"/><polygon points="15.4,4 20.1,7.2 15.4,10.4" fill="currentColor" stroke="none"/><polygon points="8.6,13.6 3.9,16.8 8.6,20" fill="currentColor" stroke="none"/>"#,
            ),
            Self::FocusScreen => (
                "miter",
                r#"<path d="M9.6 18.5H3.5V5h15.5v4.6" stroke-width="2.1" stroke-linecap="butt"/><rect x="5.9" y="8" width="6.2" height="3.8" fill="currentColor" stroke="none"/><circle cx="7.4" cy="14.9" r="1.4" fill="currentColor" stroke="none"/><path d="M10.1 15.8c1.4-2.5 3.6-3.8 6.3-3.8s4.9 1.3 6.3 3.8c-1.4 2.5-3.6 3.8-6.3 3.8s-4.9-1.3-6.3-3.8ZM16.4 13.3a2.5 2.5 0 1 0 0 5 2.5 2.5 0 1 0 0-5Z" fill="currentColor" fill-rule="evenodd" stroke="none"/><circle cx="16.4" cy="15.8" r="1.25" fill="currentColor" stroke="none"/>"#,
            ),
            Self::CodeBrackets => (
                "miter",
                r#"<path d="M9.6 6.8L4.4 12l5.2 5.2M14.4 6.8l5.2 5.2-5.2 5.2" stroke-width="2.3" stroke-linecap="butt"/>"#,
            ),

            Self::Shield => (
                "round",
                r#"<path d="M12 3l7 3v5.5c0 4.5-3 8-7 9.5-4-1.5-7-5-7-9.5V6l7-3z"/><path d="M9 12l2 2 4-4"/>"#,
            ),
            Self::Sparkle => (
                "round",
                r#"<path d="M12 3l2.2 6.2L20.5 11l-6.3 1.8L12 19l-2.2-6.2L3.5 11l6.3-1.8L12 3z"/>"#,
            ),
            Self::Bookmark => (
                "round",
                r#"<path d="M6 4a1.5 1.5 0 0 1 1.5-1.5h9A1.5 1.5 0 0 1 18 4v17l-6-4-6 4V4z"/>"#,
            ),
            Self::Chapters => (
                "round",
                r#"<path d="M4 6h4v4H4zM4 14h4v4H4zM11 7h9M11 10h6M11 15h9M11 18h6"/>"#,
            ),
            Self::Transcript => (
                "round",
                r#"<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 8h8M8 12h8M8 16h5"/>"#,
            ),
            Self::Chat => (
                "round",
                r#"<path d="M4 5.5A2.5 2.5 0 0 1 6.5 3h11A2.5 2.5 0 0 1 20 5.5v8A2.5 2.5 0 0 1 17.5 16H9l-5 4V5.5z"/>"#,
            ),
            Self::ThumbUp => (
                "round",
                r#"<path d="M7 11v9H4v-9h3zm0 0l4-7a2 2 0 0 1 3 1.8V10h4.5a2 2 0 0 1 1.9 2.5l-1.4 5.5A2 2 0 0 1 17 20H7"/>"#,
            ),
            Self::ThumbDown => (
                "round",
                r#"<path d="M17 13V4h3v9h-3zm0 0l-4 7a2 2 0 0 1-3-1.8V14H5.5a2 2 0 0 1-1.9-2.5L5 6A2 2 0 0 1 7 4h10"/>"#,
            ),
            Self::Share => (
                "round",
                r#"<circle cx="18" cy="5.5" r="2.5"/><circle cx="6" cy="12" r="2.5"/><circle cx="18" cy="18.5" r="2.5"/><path d="M8.3 10.8l7.4-4.1M8.3 13.2l7.4 4.1"/>"#,
            ),
            Self::FocusMode => (
                "round",
                r#"<path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6Z"/><circle cx="12" cy="12" r="2.5"/><path d="M3.5 3.5l17 17"/>"#,
            ),
            Self::Lock => (
                "round",
                r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7.5a4 4 0 0 1 8 0V11"/>"#,
            ),
            Self::Globe => (
                "round",
                r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18"/>"#,
            ),
            Self::Package => (
                "round",
                r#"<path d="M12 2.5L20 7v10l-8 4.5L4 17V7l8-4.5z"/><path d="M4 7l8 4.5L20 7M12 11.5v10"/>"#,
            ),
            Self::Sync => (
                "round",
                r#"<path d="M20 7a8.5 8.5 0 0 0-14.5-2M4 3v4h4M4 17a8.5 8.5 0 0 0 14.5 2M20 21v-4h-4"/>"#,
            ),
            Self::Keyboard => (
                "round",
                r#"<rect x="2.5" y="5.5" width="19" height="13" rx="2" stroke-width="2"/><rect x="5.2" y="8.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="8.1" y="8.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="11.05" y="8.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="14" y="8.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="16.9" y="8.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="5.2" y="11.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="8.1" y="11.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="11.05" y="11.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="14" y="11.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="16.9" y="11.2" width="1.9" height="2" fill="currentColor" stroke="none"/><rect x="7.4" y="14.3" width="9.2" height="1.9" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Palette => (
                "round",
                r#"<path d="M12 3a9 9 0 1 0 0 18h1.5a2.5 2.5 0 0 0 0-5H12a2 2 0 0 1 0-4h4.5A4.5 4.5 0 0 0 12 3z"/><circle cx="7.5" cy="10.5" r="1" fill="currentColor"/><circle cx="11" cy="7.5" r="1" fill="currentColor"/><circle cx="15" cy="8.5" r="1" fill="currentColor"/>"#,
            ),
            Self::Trash => (
                "round",
                r#"<path d="M4 6h16M9 6V4h6v2M6 6l1 14a1.5 1.5 0 0 0 1.5 1.5h7A1.5 1.5 0 0 0 17 20l1-14"/>"#,
            ),
            Self::RadioLive => (
                "round",
                r#"<circle cx="12" cy="12" r="2" fill="currentColor"/><path d="M8.5 8.5a5 5 0 0 0 0 7M15.5 8.5a5 5 0 0 1 0 7M5.5 5.5a9 9 0 0 0 0 13M18.5 5.5a9 9 0 0 1 0 13"/>"#,
            ),
            Self::ResizeCorner => ("round", r#"<path d="M20 14l-6 6M20 9l-11 11M20 19l-1 1"/>"#),
            Self::QrCode => (
                "round",
                r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><path d="M14 14h3v3h-3zM18 18h3v3h-3zM14 20h1M20 14h1"/>"#,
            ),
            Self::FolderOpen => (
                "round",
                r#"<path d="M3 7a2 2 0 0 1 2-2h4.2l2 2.4H19a2 2 0 0 1 2 2V11H5.2L3 18.5V7Z"/><path d="M5.2 11h15.8l-1.8 7a2 2 0 0 1-1.9 1.5H5a2 2 0 0 1-2-2l2.2-6.5Z"/>"#,
            ),
            Self::Copy => (
                "round",
                r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M6 15H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v1"/>"#,
            ),
            Self::Edit => (
                "round",
                r#"<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5Z"/>"#,
            ),
            Self::Undo => (
                "round",
                r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#,
            ),
            Self::Upload => (
                "round",
                r#"<path d="M12 15V3m0 0L7.5 7.5M12 3l4.5 4.5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>"#,
            ),
            Self::AlertTriangle => (
                "round",
                r#"<path d="M10.3 3.9L2.8 17a2 2 0 0 0 1.7 3h15a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4M12 17h.01"/>"#,
            ),
            Self::HelpCircle => (
                "round",
                r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9.2a2.7 2.7 0 0 1 5.1.9c0 1.8-2.6 2.2-2.6 3.7"/><path d="M12 17.5h.01"/>"#,
            ),
            Self::Hash => (
                "round",
                r#"<path d="M4 9h16M4 15h16M10 3L8 21M16 3l-2 18"/>"#,
            ),
            Self::BarChart => (
                "round",
                r#"<path d="M4 20h16"/><rect x="6" y="12" width="3" height="8" rx="0.5"/><rect x="10.5" y="7" width="3" height="13" rx="0.5"/><rect x="15" y="4" width="3" height="16" rx="0.5"/>"#,
            ),
            Self::Repeat => (
                "round",
                r#"<path d="M17 2l4 4-4 4"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/>"#,
            ),
            Self::PlayNext => (
                "round",
                r#"<path d="M4 6h12M4 11h12M4 16h7"/><polygon points="15,13 21,16.5 15,20" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Star => (
                "round",
                r#"<polygon points="12,3 14.9,8.9 21.4,9.8 16.7,14.4 17.8,20.9 12,17.8 6.2,20.9 7.3,14.4 2.6,9.8 9.1,8.9"/>"#,
            ),
            Self::MusicNote => (
                "round",
                r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
            ),
            Self::HardDrive => (
                "round",
                r#"<line x1="22" y1="12" x2="2" y2="12"/><path d="M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><circle cx="6" cy="16" r="1" fill="currentColor" stroke="none"/><circle cx="10" cy="16" r="1" fill="currentColor" stroke="none"/>"#,
            ),
            Self::Scissors => (
                "round",
                r#"<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><line x1="20" y1="4" x2="8.12" y2="15.88"/><line x1="14.47" y1="14.48" x2="20" y2="20"/><line x1="8.12" y1="8.12" x2="12" y2="12"/>"#,
            ),
        }
    }
}

/// Builds and caches a `data:image/svg+xml;base64,...` URI for `id` tinted to `hex_color`
/// inside a lock-free thread-local lookup table (zero heap allocations and zero locks on hit).
#[must_use]
pub fn cached_svg_uri(id: IconId, hex_color: &str) -> SharedString {
    thread_local! {
        static CACHE: RefCell<HashMap<IconId, Vec<(String, SharedString)>>> =
            RefCell::new(HashMap::with_capacity(80));
    }

    CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        let bucket = map.entry(id).or_default();
        if let Some((_, hit)) = bucket.iter().find(|(c, _)| c == hex_color) {
            return hit.clone();
        }

        let (join, body) = id.svg_body();
        let stroke_width = match id {
            IconId::WindowMinimize
            | IconId::WindowMaximize
            | IconId::WindowRestore
            | IconId::WindowClose => "1.55",
            _ => "1.75",
        };
        let rendered_body = body.replace("currentColor", hex_color);
        let markup = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="{hex_color}" stroke-width="{stroke_width}" stroke-linecap="round" stroke-linejoin="{join}">{rendered_body}</svg>"#
        );
        let uri = SharedString::from(format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(markup.as_bytes())
        ));
        bucket.push((hex_color.to_owned(), uri.clone()));
        uri
    })
}

/// Resolves the icon hex tint for `id` under `mode` and `palette`.
#[must_use]
pub fn resolve_icon_hex<'a>(
    id: IconId,
    mode: IconColorMode,
    palette: &'a ThemePalette,
    monochrome_token: &str,
) -> &'a str {
    match mode {
        IconColorMode::Monochrome => palette.hex(monochrome_token),
        IconColorMode::LuminousColors => palette.luminous_hex(id.tone()),
    }
}

/// Renders a static pure-vector SVG icon tinted to `hex_color` at `size_px`.
pub fn icon_svg_tinted(id: IconId, hex_color: &str, size_px: f32) -> Svg {
    let uri = cached_svg_uri(id, hex_color);
    svg(ImageSrc::from(uri)).size(px(size_px))
}

/// Renders a reactive pure-vector SVG icon reading `palette_fn`, `mode_fn`, and `size_fn`.
pub fn ui_icon(
    id: IconId,
    palette_fn: impl Fn() -> ThemePalette + 'static,
    mode_fn: impl Fn() -> IconColorMode + 'static,
    monochrome_token: &'static str,
    size_fn: impl Fn() -> f32 + 'static,
) -> Svg {
    let size_rc = std::rc::Rc::new(size_fn);
    let size_w = std::rc::Rc::clone(&size_rc);
    let size_h = size_rc;
    svg(move || {
        let pal = palette_fn();
        let mode = mode_fn();
        let hex = resolve_icon_hex(id, mode, &pal, monochrome_token);
        ImageSrc::from(cached_svg_uri(id, hex))
    })
    .w(move || Length::from(px(size_w())))
    .h(move || Length::from(px(size_h())))
}

/// Convenience helper rendering a reactive icon tinted to a specific token (always monochrome).
pub fn icon_svg(
    id: IconId,
    palette_fn: impl Fn() -> ThemePalette + 'static,
    token_name: &'static str,
    size_px: f32,
) -> Svg {
    svg(move || {
        let pal = palette_fn();
        ImageSrc::from(cached_svg_uri(id, pal.hex(token_name)))
    })
    .size(px(size_px))
}

/// Renders a reactive pure-vector SVG icon that switches to crisp monochrome `primary-foreground`
/// whenever `active_fn()` is true (for primary-filled active toolbar toggles) and otherwise
/// follows `mode_fn()` (Monochrome or Luminous Colors).
pub fn ui_icon_active(
    id: IconId,
    active_fn: impl Fn() -> bool + 'static,
    palette_fn: impl Fn() -> ThemePalette + 'static,
    mode_fn: impl Fn() -> IconColorMode + 'static,
    size_px: f32,
) -> Svg {
    svg(move || {
        let pal = palette_fn();
        let hex = if active_fn() {
            pal.hex("primary-foreground")
        } else {
            resolve_icon_hex(id, mode_fn(), &pal, "foreground")
        };
        ImageSrc::from(cached_svg_uri(id, hex))
    })
    .size(px(size_px))
}

/// Renders a reactive monochrome pure-vector SVG icon that switches between `active_token`
/// and `inactive_token` (used by borderless Cinema Modern toolbar controls).
pub fn ui_icon_monochrome_state(
    id: IconId,
    active_fn: impl Fn() -> bool + 'static,
    palette_fn: impl Fn() -> ThemePalette + 'static,
    active_token: &'static str,
    inactive_token: &'static str,
    size_px: f32,
) -> Svg {
    ui_icon_monochrome_state_scaled(
        id,
        active_fn,
        palette_fn,
        active_token,
        inactive_token,
        move || size_px,
    )
}

/// Renders a reactive monochrome pure-vector SVG icon that switches between `active_token`
/// and `inactive_token` and scales dynamically with `size_fn`.
pub fn ui_icon_monochrome_state_scaled(
    id: IconId,
    active_fn: impl Fn() -> bool + 'static,
    palette_fn: impl Fn() -> ThemePalette + 'static,
    active_token: &'static str,
    inactive_token: &'static str,
    size_fn: impl Fn() -> f32 + 'static,
) -> Svg {
    let size_rc = std::rc::Rc::new(size_fn);
    let size_w = std::rc::Rc::clone(&size_rc);
    let size_h = size_rc;
    svg(move || {
        let pal = palette_fn();
        let hex = if active_fn() {
            pal.hex(active_token)
        } else {
            pal.hex(inactive_token)
        };
        ImageSrc::from(cached_svg_uri(id, hex))
    })
    .w(move || Length::from(px(size_w())))
    .h(move || Length::from(px(size_h())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::palette_for_family;
    use ecclesia_tube_core::ThemeFamily;

    #[test]
    fn icon_scale_clamps_to_supported_bounds() {
        assert!((clamp_icon_size(8) - 14.0).abs() < f32::EPSILON);
        assert!((clamp_icon_size(24) - 24.0).abs() < f32::EPSILON);
        assert!((clamp_icon_size(64) - 36.0).abs() < f32::EPSILON);
    }

    #[test]
    fn cached_svg_uri_is_valid_base64_and_respects_luminous_palette() {
        let dark = palette_for_family(ThemeFamily::CinemaDark);
        let mono_hex = resolve_icon_hex(
            IconId::Subscriptions,
            IconColorMode::Monochrome,
            &dark,
            "foreground",
        );
        let lum_hex = resolve_icon_hex(
            IconId::Subscriptions,
            IconColorMode::LuminousColors,
            &dark,
            "foreground",
        );
        assert_ne!(mono_hex, lum_hex);
        let uri_a = cached_svg_uri(IconId::Subscriptions, lum_hex);
        let uri_b = cached_svg_uri(IconId::Subscriptions, lum_hex);
        assert!(uri_a.starts_with("data:image/svg+xml;base64,"));
        assert_eq!(uri_a, uri_b);

        // Verify left and right panel icons shade their respective smaller strips cleanly.
        let (_, left_body) = IconId::Sidebar.svg_body();
        let (_, right_body) = IconId::PanelRight.svg_body();
        assert!(left_body.contains(r#"fill-opacity="0.22""#));
        assert!(left_body.contains("M9.5 3.5H6"));
        assert!(right_body.contains(r#"fill-opacity="0.22""#));
        assert!(right_body.contains("M14.5 3.5H18"));
    }
}
