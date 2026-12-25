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
    /// Pin tab.
    Pin,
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
                r#"<circle cx="12" cy="12" r="3"/><path d="M12 2c.93 0 1.4 0 1.77.15a2.4 2.4 0 0 1 1.08 1.08c.09.23.13.49.14.87.02.56.31 1.07.79 1.35.48.28 1.07.27 1.57.01.33-.18.58-.28.82-.31a2.4 2.4 0 0 1 1.48.4c.31.24.55.64 1.01 1.45.47.81.7 1.21.75 1.6a2.4 2.4 0 0 1-.4 1.48c-.14.19-.35.36-.67.56-.47.3-.78.8-.78 1.36s.31 1.06.78 1.36c.32.2.53.37.67.56.32.42.47.95.4 1.48-.05.39-.28.79-.75 1.6-.46.81-.7 1.21-1.01 1.45a2.4 2.4 0 0 1-1.48.4c-.24-.03-.49-.13-.82-.31-.5-.26-1.09-.27-1.57.01-.48.28-.77.79-.79 1.35-.01.38-.05.64-.14.87a2.4 2.4 0 0 1-1.08 1.08C13.4 22 12.93 22 12 22s-1.4 0-1.77-.15a2.4 2.4 0 0 1-1.08-1.08c-.09-.23-.13-.49-.14-.87-.02-.56-.31-1.07-.79-1.35-.48-.28-1.07-.27-1.57-.01-.33.18-.58.28-.82.31a2.4 2.4 0 0 1-1.48-.4c-.31-.24-.55-.64-1.01-1.45-.47-.81-.7-1.21-.75-1.6a2.4 2.4 0 0 1 .4-1.48c.14-.19.35-.36.67-.56.47-.3.78-.8.78-1.36s-.31-1.06-.78-1.36c-.32-.2-.53-.37-.67-.56a2.4 2.4 0 0 1-.4-1.48c.05-.39.28-.79.75-1.6.46-.81.7-1.21 1.01-1.45a2.4 2.4 0 0 1 1.48-.4c.24.03.49.13.82.31.5.26 1.09.27 1.57-.01.48-.28.77-.79.79-1.35.01-.38.05-.64.14-.87a2.4 2.4 0 0 1 1.08-1.08C10.6 2 11.07 2 12 2Z"/>"#,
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
                r#"<path d="M12 17v5M8 4h8l-1 5 3 3v2H6v-2l3-3-1-5z"/>"#,
            ),
            Self::More => (
                "round",
                r#"<circle cx="12" cy="5.5" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none"/><circle cx="12" cy="18.5" r="1.4" fill="currentColor" stroke="none"/>"#,
            ),

            Self::Play => (
                "round",
                r#"<polygon points="7,4.5 19.5,12 7,19.5" fill="currentColor"/>"#,
            ),
            Self::Pause => (
                "round",
                r#"<rect x="6" y="4.5" width="4" height="15" rx="1" fill="currentColor"/><rect x="14" y="4.5" width="4" height="15" rx="1" fill="currentColor"/>"#,
            ),
            Self::SkipBack => (
                "round",
                r#"<polygon points="18,5 9,12 18,19" fill="currentColor"/><path d="M6 5v14"/>"#,
            ),
            Self::SkipForward => (
                "round",
                r#"<polygon points="6,5 15,12 6,19" fill="currentColor"/><path d="M18 5v14"/>"#,
            ),
            Self::VolumeHigh => (
                "round",
                r#"<polygon points="4,9 8.5,9 13,5 13,19 8.5,15 4,15"/><path d="M16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12"/>"#,
            ),
            Self::VolumeMute => (
                "round",
                r#"<polygon points="4,9 8.5,9 13,5 13,19 8.5,15 4,15"/><path d="M16.5 9.5l5 5M21.5 9.5l-5 5"/>"#,
            ),
            Self::Captions => (
                "round",
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M7 13h4M13 13h4M7 16h6"/>"#,
            ),
            Self::Speed => (
                "round",
                r#"<path d="M4.2 17.5a8.5 8.5 0 1 1 15.6 0H4.2Z"/><path d="M12 15.5l4.2-4.6"/><circle cx="12" cy="15.5" r="1.3" fill="currentColor" stroke="none"/>"#,
            ),
            Self::SpeedDown => (
                "round",
                r#"<path d="M4.5 17.5A7.5 7.5 0 0 1 11 8.6"/><path d="M18.6 15.2a7.5 7.5 0 0 1-.8 2.3H4.5"/><path d="M11.5 15.5l-2.8-3.2"/><circle cx="11.5" cy="15.5" r="1.2" fill="currentColor" stroke="none"/><circle cx="17.5" cy="8.5" r="3.8"/><path d="M15.8 8.5h3.4"/>"#,
            ),
            Self::SpeedUp => (
                "round",
                r#"<path d="M13 8.6a7.5 7.5 0 0 1 6.5 8.9H6.2a7.5 7.5 0 0 1-.8-2.3"/><path d="M12.5 15.5l3.2-3.2"/><circle cx="12.5" cy="15.5" r="1.2" fill="currentColor" stroke="none"/><circle cx="6.5" cy="8.5" r="3.8"/><path d="M4.8 8.5h3.4M6.5 6.8v3.4"/>"#,
            ),
            Self::StopSquare => (
                "round",
                r#"<rect x="6" y="6" width="12" height="12" rx="1.2" fill="currentColor" stroke="none"/>"#,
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
                r#"<rect x="2.5" y="5.5" width="19" height="13" rx="2"/><path d="M6.5 9.5v5M17.5 9.5v5"/>"#,
            ),
            Self::Fullscreen => (
                "round",
                r#"<path d="M3.5 9V5a1.5 1.5 0 0 1 1.5-1.5h4M20.5 9V5a1.5 1.5 0 0 0-1.5-1.5h-4M3.5 15v4A1.5 1.5 0 0 0 5 20.5h4M20.5 15v4a1.5 1.5 0 0 1-1.5 1.5h-4"/>"#,
            ),
            Self::MiniPlayer => (
                "round",
                r#"<rect x="3" y="4" width="18" height="16" rx="2"/><rect x="11.5" y="11.5" width="7.5" height="5.5" rx="1" fill="currentColor"/>"#,
            ),
            Self::PictureInPicture => (
                "round",
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M7 11V8.5h2.5M7 8.5l4.2 4.2"/><path d="M17 13v2.5h-2.5"/>"#,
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
                r#"<path d="M4 8a2 2 0 0 1 2-2h2.5l1.5-2h4l1.5 2H18a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8z"/><circle cx="12" cy="13" r="3.5"/>"#,
            ),
            Self::ExternalLink => (
                "round",
                r#"<path d="M14 4h6v6M10 14L20 4"/><path d="M18 13v6a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 19V7.5A1.5 1.5 0 0 1 5.5 6H11"/>"#,
            ),
            Self::Stats => ("round", r#"<path d="M4 19h16M7 16v-5M12 16V7M17 16v-8"/>"#),
            Self::VolumeBoost => (
                "round",
                r#"<polygon points="12.8,6.2 9.4,12.6 12.1,12.6 11.2,17.8 14.8,11.3 12.1,11.3" fill="currentColor" stroke="none"/><path d="M7.5 8.5a5.5 5.5 0 0 0 0 7M16.5 8.5a5.5 5.5 0 0 1 0 7M4.8 6a9 9 0 0 0 0 12M19.2 6a9 9 0 0 1 0 12"/>"#,
            ),
            Self::Sliders => (
                "round",
                r#"<path d="M4 7h16M4 12h16M4 17h16"/><circle cx="9" cy="7" r="2" fill="currentColor"/><circle cx="15" cy="12" r="2" fill="currentColor"/><circle cx="10" cy="17" r="2" fill="currentColor"/>"#,
            ),
            Self::VideoFilters => (
                "round",
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M10.5 8l.9 2.6 2.6.9-2.6.9-.9 2.6-.9-2.6-2.6-.9 2.6-.9.9-2.6Z" fill="currentColor" stroke="none"/><path d="M16.2 11.2l.55 1.45 1.45.55-1.45.55-.55 1.45-.55-1.45-1.45-.55 1.45-.55.55-1.45Z" fill="currentColor" stroke="none"/>"#,
            ),
            Self::FlipHorizontal => (
                "round",
                r#"<path d="M12 3.5v17"/><path d="M9.5 6.5H6a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h3.5Z"/><path d="M14.5 6.5h2M18.5 6.5h.5v1.5M19 11v2M19 16v1.5h-.5M14.5 17.5h2"/>"#,
            ),
            Self::FlipVertical => (
                "round",
                r#"<path d="M3.5 12h17"/><path d="M6.5 9.5V6a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1v3.5Z"/><path d="M6.5 14.5v2M6.5 18.5v.5h1.5M11 19h2M16 19h1.5v-.5M17.5 14.5v2"/>"#,
            ),
            Self::RotateCw => (
                "round",
                r#"<path d="M20 11a8 8 0 1 1-2.34-5.66L20 7.7"/><path d="M20 3v4.7h-4.7"/><rect x="9" y="10" width="6" height="5" rx="1"/>"#,
            ),
            Self::CinemaDim => (
                "round",
                r#"<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="M3.5 10h17"/><path d="M7.5 5l2.5 5M12.5 5l2.5 5M17 5l2 4"/>"#,
            ),
            Self::RepeatOne => (
                "round",
                r#"<path d="M5 11.5v-1a2 2 0 0 1 2-2h11.5"/><path d="M15.5 5.5L18.5 8.5L15.5 11.5"/><path d="M19 12.5v1a2 2 0 0 1-2 2H5.5"/><path d="M8.5 18.5L5.5 15.5L8.5 12.5"/>"#,
            ),
            Self::FocusScreen => (
                "round",
                r#"<path d="M9.5 17.5H5a2 2 0 0 1-2-2V6.5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2v4"/><path d="M6.5 8.5h4.5M6.5 11.5h3M13.5 8.5h3"/><path d="M11.2 16.5s2.1-3.2 5.3-3.2 5.3 3.2 5.3 3.2-2.1 3.2-5.3 3.2-5.3-3.2-5.3-3.2Z"/><circle cx="16.5" cy="16.5" r="1.4" fill="currentColor" stroke="none"/>"#,
            ),
            Self::CodeBrackets => (
                "round",
                r#"<path d="M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5M13.5 6.5l-3 11"/>"#,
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
                r#"<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6 9.5h1M9.5 9.5h1M13 9.5h1M16.5 9.5h1M6 12.5h1M9.5 12.5h1M13 12.5h1M16.5 12.5h1M7.5 15.5h9"/>"#,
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
    svg(move || {
        let pal = palette_fn();
        let hex = if active_fn() {
            pal.hex(active_token)
        } else {
            pal.hex(inactive_token)
        };
        ImageSrc::from(cached_svg_uri(id, hex))
    })
    .size(px(size_px))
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
