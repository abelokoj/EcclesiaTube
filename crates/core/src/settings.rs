//! Application settings schemas covering 130+ preferences across general, appearance, player,
//! enrichment, distraction-free focus, subscriptions, parental lock, proxy, privacy, downloads,
//! library sorting, keyboard shortcuts, and window geometry, with omit-defaults TOML persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::appearance::{
    AppIconStyle, CaptionBoxStyle, CaptionColorPolicy, CaptionGeometry, IconColorMode,
    LayoutDensity, SidebarChannelsLayout, TabBarStyle, ThemeFamily, ThemeMode, UiLayoutStyle,
};
use crate::enrichment::{SponsorAction, SponsorCategory, SponsorCategoryRule};
use crate::error::ValidationError;
use crate::library::{DownloadKind, SyncTransportKind, WatchedProgressMode};
use crate::media::{
    ExternalPlayerPreset, MediaQuality, PlayerEngineKind, StreamFormatMode, ViewingMode,
};
use crate::shortcuts::{KeyChord, ShortcutAction, ShortcutPreset};

/// Error returned when loading, saving, or validating [`AppSettings`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// Filesystem I/O failure.
    #[error("settings I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// TOML serialization failure.
    #[error("failed to serialize settings to TOML: {0}")]
    Serialize(String),
    /// TOML deserialization failure.
    #[error("failed to parse settings TOML: {0}")]
    Deserialize(String),
    /// One or more setting values failed range validation.
    #[error(transparent)]
    Validation(#[from] ValidationError),
}

/// Self-hosted privacy proxy API protocol used when routing through an external instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyInstanceProtocol {
    /// Invidious REST API (`/api/v1/...`, default).
    #[default]
    Invidious,
    /// Piped REST API (`/streams/...`, `/channel/...`, `/search`).
    Piped,
}

/// Custom primary and secondary accent `#RRGGBB` overrides layered onto the active theme family.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomThemePaletteOverride {
    /// Optional primary accent `#RRGGBB` hex color override.
    pub accent_hex: Option<String>,
    /// Optional secondary accent `#RRGGBB` hex color override.
    pub secondary_hex: Option<String>,
}

impl CustomThemePaletteOverride {
    /// Returns `true` when neither primary nor secondary accent override is configured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.accent_hex.is_none() && self.secondary_hex.is_none()
    }
}

/// Persisted multi-device encrypted CRDT sync settings (`settings.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSettings {
    /// Selected sync transport (`Disabled` by default).
    pub transport: SyncTransportKind,
    /// Machine-local or cloud-mounted sync directory (redacted on portable export).
    pub folder_path: Option<String>,
    /// Optional WebDAV endpoint URL when `transport == SyncTransportKind::WebDav`.
    pub webdav_url: Option<String>,
    /// Optional WebDAV username when `transport == SyncTransportKind::WebDav`.
    pub webdav_username: Option<String>,
    /// Optional LAN peer socket address (`host:port`) when `transport == SyncTransportKind::LanPeer`.
    pub lan_peer: Option<String>,
    /// Human-readable device label included inside encrypted peer envelopes.
    pub device_name: String,
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            transport: SyncTransportKind::Disabled,
            folder_path: None,
            webdav_url: None,
            webdav_username: None,
            lan_peer: None,
            device_name: "desktop".to_owned(),
        }
    }
}

/// Preferred backend routing order for video metadata and feed fetching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendPreference {
    /// Direct pure-Rust local extraction first with fallback.
    #[default]
    LocalFirst,
    /// Self-hosted privacy proxy instance first with local fallback.
    ProxyFirst,
    /// Conditional RSS feeds only when browsing subscriptions.
    RssOnly,
}

/// Default landing view opened on application launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LandingPage {
    /// Subscriptions feed.
    #[default]
    Subscriptions,
    /// Subscribed channels directory.
    SubscribedChannels,
    /// Local playlists index.
    Playlists,
    /// Watch history.
    History,
    /// Regional discovery feed.
    Discovery,
    /// Offline downloads library.
    Downloads,
    /// Ephemeral Watch Queue.
    WatchQueue,
}

/// Card layout presentation in feeds, search, and playlists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ListLayout {
    /// Responsive multi-column card grid (default).
    #[default]
    Grid,
    /// Horizontal full-detail list rows.
    List,
    /// High-density single-line compact rows.
    CompactList,
}

/// Strategy for selecting or obscuring video card thumbnails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThumbnailPreference {
    /// Creator-supplied default thumbnail.
    #[default]
    Default,
    /// Video frame captured near the beginning.
    StartFrame,
    /// Video frame captured near the middle.
    MiddleFrame,
    /// Video frame captured near the end.
    EndFrame,
    /// Hide thumbnails entirely.
    Hidden,
}

/// Behavior when clicking an external link inside video descriptions or channel About pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalLinkHandling {
    /// Open using the operating system default browser.
    #[default]
    OpenInDefaultBrowser,
    /// Copy the link URL to the system clipboard instead of launching a browser.
    CopyToClipboard,
    /// Ask the user for confirmation before opening externally.
    PromptBeforeOpening,
}

/// Navigation sidebar visual width mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidebarMode {
    /// Full 200 px sidebar with labels and active channel quick-list.
    #[default]
    Expanded,
    /// Compact 80 px rail with icon + short caption.
    Compact,
    /// Minimal 60 px icon-only rail.
    IconOnly,
    /// Completely collapsed until toggled.
    Hidden,
}

/// Target destination for captured player frame screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenshotDestination {
    /// Prompt the user for a destination folder each time.
    #[default]
    PromptFolder,
    /// Write directly into `screenshot_folder_path`.
    DefaultFolder,
    /// Copy the rendered image to the system clipboard.
    Clipboard,
}

/// Image encoding format for captured player screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenshotFormat {
    /// Lossless PNG (default).
    #[default]
    Png,
    /// Lossy JPEG.
    Jpeg,
    /// Modern WebP.
    Webp,
}

/// Curated real-time color and tonal presets applied to the video stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoFilterPreset {
    /// Neutral untouched video output (default).
    #[default]
    Normal,
    /// Warm low-blue-light evening viewing curve.
    WarmNight,
    /// Subtle clarity and contrast boost for lectures and screencasts.
    CrispClarity,
    /// Deep cinema contrast with slightly richer color saturation.
    CinemaContrast,
    /// Boosted brightness and contrast for dark or under-exposed recordings.
    HighVisibility,
    /// Monochrome grayscale cinema presentation.
    NoirMonochrome,
    /// User-customized slider values.
    Custom,
}

impl VideoFilterPreset {
    /// All selectable video filter presets in UI display order.
    pub const ALL: [Self; 7] = [
        Self::Normal,
        Self::WarmNight,
        Self::CrispClarity,
        Self::CinemaContrast,
        Self::HighVisibility,
        Self::NoirMonochrome,
        Self::Custom,
    ];

    /// Builds a [`VideoFilterSettings`] initialized with the curated slider values for `self`.
    #[must_use]
    pub fn to_settings(self) -> VideoFilterSettings {
        match self {
            Self::Normal | Self::Custom => VideoFilterSettings {
                enabled: !matches!(self, Self::Normal),
                preset: self,
                ..VideoFilterSettings::default()
            },
            Self::WarmNight => VideoFilterSettings {
                enabled: true,
                preset: self,
                brightness: 0.92,
                contrast: 1.02,
                saturation: 0.90,
                hue_deg: -6.0,
                blur_px: 0.0,
                grayscale: 0.0,
                sepia: 0.22,
                invert: 0.0,
            },
            Self::CrispClarity => VideoFilterSettings {
                enabled: true,
                preset: self,
                brightness: 1.04,
                contrast: 1.15,
                saturation: 1.08,
                hue_deg: 0.0,
                blur_px: 0.0,
                grayscale: 0.0,
                sepia: 0.0,
                invert: 0.0,
            },
            Self::CinemaContrast => VideoFilterSettings {
                enabled: true,
                preset: self,
                brightness: 0.96,
                contrast: 1.22,
                saturation: 1.14,
                hue_deg: 0.0,
                blur_px: 0.0,
                grayscale: 0.0,
                sepia: 0.0,
                invert: 0.0,
            },
            Self::HighVisibility => VideoFilterSettings {
                enabled: true,
                preset: self,
                brightness: 1.25,
                contrast: 1.18,
                saturation: 1.05,
                hue_deg: 0.0,
                blur_px: 0.0,
                grayscale: 0.0,
                sepia: 0.0,
                invert: 0.0,
            },
            Self::NoirMonochrome => VideoFilterSettings {
                enabled: true,
                preset: self,
                brightness: 1.0,
                contrast: 1.18,
                saturation: 0.0,
                hue_deg: 0.0,
                blur_px: 0.0,
                grayscale: 1.0,
                sepia: 0.0,
                invert: 0.0,
            },
        }
    }
}

/// Real-time video color, tone, and shader filter parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoFilterSettings {
    /// Enable applying real-time filters to the video stage.
    pub enabled: bool,
    /// Active curated preset or `Custom`.
    pub preset: VideoFilterPreset,
    /// Brightness multiplier (`0.0..=2.0`, default `1.0`).
    pub brightness: f32,
    /// Contrast multiplier (`0.0..=2.0`, default `1.0`).
    pub contrast: f32,
    /// Color saturation multiplier (`0.0..=2.0`, default `1.0`).
    pub saturation: f32,
    /// Hue rotation in degrees (`-180.0..=180.0`, default `0.0`).
    pub hue_deg: f32,
    /// Gaussian blur radius in pixels (`0.0..=10.0`, default `0.0`).
    pub blur_px: f32,
    /// Grayscale blend factor (`0.0..=1.0`, default `0.0`).
    pub grayscale: f32,
    /// Sepia tone blend factor (`0.0..=1.0`, default `0.0`).
    pub sepia: f32,
    /// Color inversion blend factor (`0.0..=1.0`, default `0.0`).
    pub invert: f32,
}

impl Default for VideoFilterSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: VideoFilterPreset::Normal,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            hue_deg: 0.0,
            blur_px: 0.0,
            grayscale: 0.0,
            sepia: 0.0,
            invert: 0.0,
        }
    }
}

/// Clockwise 90-degree video orientation steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoRotation {
    /// Upright unrotated video (default).
    #[default]
    Deg0,
    /// Rotated 90 degrees clockwise.
    Deg90,
    /// Rotated 180 degrees upside down.
    Deg180,
    /// Rotated 270 degrees clockwise (90 degrees counter-clockwise).
    Deg270,
}

impl VideoRotation {
    /// All supported rotation steps in clockwise order.
    pub const ALL: [Self; 4] = [Self::Deg0, Self::Deg90, Self::Deg180, Self::Deg270];

    /// Angle in whole degrees (`0`, `90`, `180`, or `270`).
    #[must_use]
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    /// Advances rotation by 90 degrees clockwise.
    #[must_use]
    pub const fn next_clockwise(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg90,
            Self::Deg90 => Self::Deg180,
            Self::Deg180 => Self::Deg270,
            Self::Deg270 => Self::Deg0,
        }
    }
}

/// Geometric video stage transformations (horizontal/vertical mirror and 90-degree rotation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoTransformSettings {
    /// Horizontally mirror the video frame (`scaleX(-1)` / `hflip`).
    pub flip_horizontal: bool,
    /// Vertically mirror the video frame (`scaleY(-1)` / `vflip`).
    pub flip_vertical: bool,
    /// Clockwise 90-degree rotation angle.
    pub rotation: VideoRotation,
}

/// ISO center frequencies in Hertz for the 10-band parametric audio equalizer.
pub const AUDIO_EQ_BAND_FREQS_HZ: [u16; 10] =
    [32, 64, 125, 250, 500, 1_000, 2_000, 4_000, 8_000, 16_000];

/// Curated 10-band audio equalizer presets covering voice, sermons, music, and cinema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudioEqPreset {
    /// Neutral `0 dB` flat response (default).
    #[default]
    Flat,
    /// Speech intelligibility boost (`2-4 kHz`) with gentle sub-bass rumble cut.
    VoiceClarity,
    /// Warm, clear spoken teaching profile suited to sermons and lectures.
    SermonWarmth,
    /// Balanced studio music contour with subtle low and high sparkle.
    Music,
    /// Wide cinematic low end and clear dialogue presence.
    Cinema,
    /// Tight vocal presence with reduced plosive boom and hiss.
    Podcast,
    /// Late-night gentle bass reduction and clear midrange at low volume.
    NightMode,
    /// Deep sub-bass emphasis for headphones and speakers.
    BassPunch,
    /// User-adjusted custom 10-band curve.
    Custom,
}

impl AudioEqPreset {
    /// All selectable EQ presets in UI order.
    pub const ALL: [Self; 9] = [
        Self::Flat,
        Self::VoiceClarity,
        Self::SermonWarmth,
        Self::Music,
        Self::Cinema,
        Self::Podcast,
        Self::NightMode,
        Self::BassPunch,
        Self::Custom,
    ];

    /// Human-readable UI label for `self`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::VoiceClarity => "Voice Clarity",
            Self::SermonWarmth => "Sermon Warmth",
            Self::Music => "Music",
            Self::Cinema => "Cinema",
            Self::Podcast => "Podcast",
            Self::NightMode => "Night Mode",
            Self::BassPunch => "Bass Punch",
            Self::Custom => "Custom",
        }
    }

    /// Curated 10-band gain curve in decibels (`-12.0..=12.0`).
    #[must_use]
    pub const fn bands_db(self) -> [f32; 10] {
        match self {
            Self::Flat | Self::Custom => [0.0; 10],
            Self::VoiceClarity => [-4.0, -3.0, -1.0, 1.0, 2.5, 3.5, 4.5, 3.5, 1.0, -1.0],
            Self::SermonWarmth => [-2.0, 0.5, 2.0, 2.5, 2.0, 3.0, 3.5, 2.0, 0.5, -0.5],
            Self::Music => [3.0, 2.5, 1.0, 0.0, -0.5, 0.5, 1.5, 2.5, 3.0, 2.5],
            Self::Cinema => [4.5, 3.5, 1.5, 0.0, 1.0, 2.5, 2.5, 1.5, 2.0, 1.5],
            Self::Podcast => [-5.0, -3.5, -1.0, 1.5, 3.0, 3.5, 3.0, 2.0, -0.5, -2.0],
            Self::NightMode => [-6.0, -4.5, -2.0, 0.5, 2.5, 3.0, 2.5, 1.0, -1.5, -3.0],
            Self::BassPunch => [6.0, 5.0, 3.5, 1.5, 0.0, 0.0, 0.5, 1.0, 1.5, 1.0],
        }
    }
}

/// Real-time 10-band parametric audio equalizer and mono downmix settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioEqualizerSettings {
    /// Enable applying the 10-band equalizer in `libmpv`.
    pub enabled: bool,
    /// Selected preset or `Custom`.
    pub preset: AudioEqPreset,
    /// Per-band gain in decibels (`-12.0..=12.0`) matching [`AUDIO_EQ_BAND_FREQS_HZ`].
    pub bands_db: [f32; 10],
    /// Downmix stereo audio to mono (useful for one-ear listening or imbalanced recordings).
    pub mono_downmix: bool,
}

impl Default for AudioEqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: AudioEqPreset::Flat,
            bands_db: [0.0; 10],
            mono_downmix: false,
        }
    }
}

impl AudioEqualizerSettings {
    /// Builds an [`AudioEqualizerSettings`] configured for `preset`.
    #[must_use]
    pub const fn from_preset(preset: AudioEqPreset) -> Self {
        Self {
            enabled: !matches!(preset, AudioEqPreset::Flat),
            preset,
            bands_db: preset.bands_db(),
            mono_downmix: false,
        }
    }
}

/// HDR-to-SDR tone-mapping operator passed to `libmpv` (`tone-mapping`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HdrToneMappingMode {
    /// Let `libmpv` select its recommended curve automatically.
    #[default]
    Auto,
    /// ITU-R BT.2390 EETF highlight roll-off (broadcast cinema reference).
    Bt2390,
    /// Smooth piecewise spline curve preserving saturated highlights.
    Spline,
    /// Classic photographic Reinhard tone curve.
    Reinhard,
    /// Filmic Hable (Uncharted 2) curve with punchy midtones.
    Hable,
    /// Hard highlight clip (zero tone-mapping roll-off).
    Clip,
}

impl HdrToneMappingMode {
    /// All selectable HDR tone-mapping modes in UI order.
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Bt2390,
        Self::Spline,
        Self::Reinhard,
        Self::Hable,
        Self::Clip,
    ];

    /// Exact `libmpv` `tone-mapping` property value.
    #[must_use]
    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bt2390 => "bt.2390",
            Self::Spline => "spline",
            Self::Reinhard => "reinhard",
            Self::Hable => "hable",
            Self::Clip => "clip",
        }
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Bt2390 => "BT.2390 (Reference)",
            Self::Spline => "Spline",
            Self::Reinhard => "Reinhard",
            Self::Hable => "Hable Filmic",
            Self::Clip => "Clip",
        }
    }
}

/// Video upscaling and sharpening shader/filter preset applied in `libmpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoUpscalePreset {
    /// Standard fast scaling with zero extra sharpening pass (default).
    #[default]
    Off,
    /// Subtle contrast-adaptive sharpening (`cas`) ideal for lectures and 720p/1080p streams.
    CrispSharpen,
    /// Cinema contrast-adaptive sharpening + gentle debanding for 4K displays.
    CinemaCas,
    /// Smooth temporal/spatial debanding for heavily compressed videos.
    DebandSmooth,
    /// Edge-enhancing detail preset tailored for animation and crisp line art.
    AnimeDetail,
}

impl VideoUpscalePreset {
    /// All selectable upscaling/sharpening presets in UI order.
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::CrispSharpen,
        Self::CinemaCas,
        Self::DebandSmooth,
        Self::AnimeDetail,
    ];

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Off => "Off (Fast)",
            Self::CrispSharpen => "Crisp Sharpen (CAS)",
            Self::CinemaCas => "Cinema 4K CAS",
            Self::DebandSmooth => "Deband Smooth",
            Self::AnimeDetail => "Anime Detail",
        }
    }
}

/// HDR tone-mapping, debanding, sharpening/upscaling, ICC profile, and GLSL shader preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoQualityShaderSettings {
    /// Active HDR-to-SDR tone-mapping operator.
    pub hdr_tone_mapping: HdrToneMappingMode,
    /// Enable real-time debanding to eliminate compression color banding in dark scenes.
    pub deband_enabled: bool,
    /// Active upscaling / contrast-adaptive sharpening preset.
    pub upscale_preset: VideoUpscalePreset,
    /// Additional manual sharpening strength (`0.0..=1.0`, default `0.0`).
    pub sharpen_amount: f32,
    /// Automatically honor the display's ICC color profile when supported.
    pub icc_profile_auto: bool,
    /// Optional user-selected `.glsl` shader file paths passed to `libmpv` `glsl-shaders`.
    pub custom_glsl_shaders: Vec<String>,
}

impl Default for VideoQualityShaderSettings {
    fn default() -> Self {
        Self {
            hdr_tone_mapping: HdrToneMappingMode::Auto,
            deband_enabled: false,
            upscale_preset: VideoUpscalePreset::Off,
            sharpen_amount: 0.0,
            icc_profile_auto: false,
            custom_glsl_shaders: Vec::new(),
        }
    }
}

/// Subtitle border rendering mode matching `libmpv` `sub-border-style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleBorderStyle {
    /// Crisp character outline with optional drop shadow (`outline-and-shadow`, default).
    #[default]
    OutlineAndShadow,
    /// Per-line opaque or translucent rounded pill backdrop (`opaque-box`).
    OpaqueBox,
    /// Single rectangular backdrop behind the entire multi-line subtitle block (`background-box`).
    BackgroundBox,
}

impl SubtitleBorderStyle {
    /// All supported border styles in UI display order.
    pub const ALL: [Self; 3] = [Self::OutlineAndShadow, Self::OpaqueBox, Self::BackgroundBox];

    /// Exact `libmpv` `sub-border-style` property value.
    #[must_use]
    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::OutlineAndShadow => "outline-and-shadow",
            Self::OpaqueBox => "opaque-box",
            Self::BackgroundBox => "background-box",
        }
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::OutlineAndShadow => "Outline + Shadow",
            Self::OpaqueBox => "Line Box",
            Self::BackgroundBox => "Block Backdrop",
        }
    }
}

/// Horizontal subtitle alignment (`libmpv` `sub-align-x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleAlignX {
    /// Left-aligned captions.
    Left,
    /// Centered captions (default).
    #[default]
    Center,
    /// Right-aligned captions.
    Right,
}

impl SubtitleAlignX {
    /// All horizontal alignment options in UI order.
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    /// Exact `libmpv` `sub-align-x` value.
    #[must_use]
    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }
}

/// Vertical subtitle anchor (`libmpv` `sub-align-y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleAlignY {
    /// Anchor near top of frame.
    Top,
    /// Anchor at vertical center.
    Center,
    /// Anchor near bottom of frame (default).
    #[default]
    Bottom,
}

impl SubtitleAlignY {
    /// All vertical anchor options in UI order.
    pub const ALL: [Self; 3] = [Self::Top, Self::Center, Self::Bottom];

    /// Exact `libmpv` `sub-align-y` value.
    #[must_use]
    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Center => "center",
            Self::Bottom => "bottom",
        }
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Center => "Center",
            Self::Bottom => "Bottom",
        }
    }
}

/// How user Subtitle Studio styling interacts with embedded ASS/SSA subtitle scripts (`libmpv` `sub-ass-override`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleAssOverride {
    /// Respect author-embedded ASS/SSA styling (`no`).
    No,
    /// Apply user font/color tweaks while preserving ASS positioning (`yes`).
    Yes,
    /// Force global Subtitle Studio typography, outline, shadow, and colors over ASS/WebVTT scripts (`force`, default).
    #[default]
    Force,
    /// Scale embedded ASS styles with window size (`scale`).
    Scale,
    /// Strip inline ASS formatting tags completely (`strip`).
    Strip,
}

impl SubtitleAssOverride {
    /// All ASS override modes in UI order.
    pub const ALL: [Self; 5] = [Self::No, Self::Yes, Self::Force, Self::Scale, Self::Strip];

    /// Exact `libmpv` `sub-ass-override` value.
    #[must_use]
    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::Yes => "yes",
            Self::Force => "force",
            Self::Scale => "scale",
            Self::Strip => "strip",
        }
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::No => "Respect ASS",
            Self::Yes => "Blend",
            Self::Force => "Force Mine",
            Self::Scale => "Scale ASS",
            Self::Strip => "Strip ASS",
        }
    }
}

/// One-click curated Subtitle Studio presets combining font weight, colors, outline, shadow, and box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleStylePreset {
    /// Crisp white bold text with clean black outline and subtle drop shadow (default).
    #[default]
    CinemaCrisp,
    /// Classic cinema warm yellow subtitles with strong dark outline and shadow.
    StreamingYellow,
    /// High-legibility translucent black pill box behind white text.
    BroadcastBox,
    /// High-contrast accessible study preset with larger bold type and solid dark backdrop.
    StudyHighContrast,
    /// Soft feathered cinema shadow glow with lightweight outline.
    SoftGlow,
    /// Minimal clean text with thin outline and zero box.
    MinimalClean,
    /// User-customized Subtitle Studio values.
    Custom,
}

impl SubtitleStylePreset {
    /// All selectable Subtitle Studio presets in UI order.
    pub const ALL: [Self; 6] = [
        Self::CinemaCrisp,
        Self::StreamingYellow,
        Self::BroadcastBox,
        Self::StudyHighContrast,
        Self::SoftGlow,
        Self::MinimalClean,
    ];

    /// Human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::CinemaCrisp => "Cinema Crisp",
            Self::StreamingYellow => "Cinema Yellow",
            Self::BroadcastBox => "Broadcast Box",
            Self::StudyHighContrast => "Study High-Contrast",
            Self::SoftGlow => "Soft Glow",
            Self::MinimalClean => "Minimal Clean",
            Self::Custom => "Custom",
        }
    }

    /// Builds a [`SubtitleStyleSettings`] pre-populated with curated values for `self`.
    #[must_use]
    pub fn to_settings(self) -> SubtitleStyleSettings {
        match self {
            Self::CinemaCrisp | Self::Custom => SubtitleStyleSettings {
                preset: self,
                ..SubtitleStyleSettings::default()
            },
            Self::StreamingYellow => SubtitleStyleSettings {
                preset: self,
                text_color_hex: "#FFD84D".to_owned(),
                text_opacity: 100,
                bold: true,
                italic: false,
                border_style: SubtitleBorderStyle::OutlineAndShadow,
                border_size: 2.8,
                border_color_hex: "#000000".to_owned(),
                border_opacity: 95,
                shadow_offset: 2.2,
                shadow_color_hex: "#000000".to_owned(),
                shadow_opacity: 75,
                blur: 0.4,
                background_opacity: 0,
                ..SubtitleStyleSettings::default()
            },
            Self::BroadcastBox => SubtitleStyleSettings {
                preset: self,
                text_color_hex: "#FFFFFF".to_owned(),
                text_opacity: 100,
                bold: false,
                italic: false,
                border_style: SubtitleBorderStyle::OpaqueBox,
                border_size: 1.0,
                border_opacity: 60,
                shadow_offset: 0.0,
                shadow_opacity: 0,
                blur: 0.0,
                background_color_hex: "#000000".to_owned(),
                background_opacity: 78,
                ..SubtitleStyleSettings::default()
            },
            Self::StudyHighContrast => SubtitleStyleSettings {
                preset: self,
                font_size: 54,
                text_color_hex: "#FFFDF5".to_owned(),
                text_opacity: 100,
                bold: true,
                italic: false,
                border_style: SubtitleBorderStyle::BackgroundBox,
                border_size: 2.0,
                border_opacity: 100,
                shadow_offset: 1.5,
                shadow_opacity: 85,
                blur: 0.0,
                background_color_hex: "#0A0A0A".to_owned(),
                background_opacity: 88,
                letter_spacing: 0.6,
                ..SubtitleStyleSettings::default()
            },
            Self::SoftGlow => SubtitleStyleSettings {
                preset: self,
                text_color_hex: "#F8FAFC".to_owned(),
                text_opacity: 98,
                bold: true,
                italic: false,
                border_style: SubtitleBorderStyle::OutlineAndShadow,
                border_size: 1.6,
                border_color_hex: "#090D16".to_owned(),
                border_opacity: 85,
                shadow_offset: 3.0,
                shadow_color_hex: "#000000".to_owned(),
                shadow_opacity: 80,
                blur: 2.2,
                background_opacity: 0,
                ..SubtitleStyleSettings::default()
            },
            Self::MinimalClean => SubtitleStyleSettings {
                preset: self,
                font_size: 42,
                text_color_hex: "#FFFFFF".to_owned(),
                text_opacity: 95,
                bold: false,
                italic: false,
                border_style: SubtitleBorderStyle::OutlineAndShadow,
                border_size: 1.4,
                border_color_hex: "#000000".to_owned(),
                border_opacity: 80,
                shadow_offset: 1.0,
                shadow_opacity: 45,
                blur: 0.2,
                background_opacity: 0,
                ..SubtitleStyleSettings::default()
            },
        }
    }
}

/// Complete Subtitle Studio styling, positioning, dual-subtitle, and ASS-override settings
/// applied live to `libmpv` without restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStyleSettings {
    /// Active curated preset or `Custom`.
    pub preset: SubtitleStylePreset,
    /// Installed system font family name (`None` = player default UI sans).
    pub font_family: Option<String>,
    /// Base subtitle font size in `libmpv` scaled points (`16..=96`, default `46`).
    pub font_size: u16,
    /// Render subtitles in bold weight (`sub-bold`).
    pub bold: bool,
    /// Render subtitles in italic style (`sub-italic`).
    pub italic: bool,
    /// Subtitle foreground text color in `#RRGGBB` hex format.
    pub text_color_hex: String,
    /// Subtitle text opacity percentage (`20..=100`, default `100`).
    pub text_opacity: u8,
    /// Border rendering style (`OutlineAndShadow`, `OpaqueBox`, or `BackgroundBox`).
    pub border_style: SubtitleBorderStyle,
    /// Character outline width in pixels (`0.0..=8.0`, default `2.4`).
    pub border_size: f32,
    /// Character outline color in `#RRGGBB` hex format.
    pub border_color_hex: String,
    /// Character outline opacity percentage (`0..=100`, default `95`).
    pub border_opacity: u8,
    /// Drop-shadow offset distance in pixels (`0.0..=8.0`, default `1.8`).
    pub shadow_offset: f32,
    /// Drop-shadow color in `#RRGGBB` hex format.
    pub shadow_color_hex: String,
    /// Drop-shadow opacity percentage (`0..=100`, default `65`).
    pub shadow_opacity: u8,
    /// Gaussian edge softness / blur (`0.0..=10.0`, default `0.3`).
    pub blur: f32,
    /// Background box color in `#RRGGBB` hex format (used in box modes or subtle backdrop).
    pub background_color_hex: String,
    /// Background box opacity percentage (`0..=100`, default `0` for clean outline mode).
    pub background_opacity: u8,
    /// Additional horizontal character tracking / spacing (`-2.0..=10.0`, default `0.0`).
    pub letter_spacing: f32,
    /// Horizontal text alignment (`Left`, `Center`, `Right`).
    pub align_x: SubtitleAlignX,
    /// Vertical anchor (`Top`, `Center`, `Bottom`).
    pub align_y: SubtitleAlignY,
    /// Primary subtitle vertical position (`0..=100`, `100` = bottom edge, default `95`).
    pub vertical_pos_percent: u8,
    /// Secondary (Dual Subtitle) vertical position (`0..=100`, default `8` near top edge).
    pub secondary_pos_percent: u8,
    /// Secondary (Dual Subtitle) timing offset in milliseconds (`-10000..=10000`).
    pub secondary_delay_ms: i32,
    /// Left/right safe margin in scaled pixels (`0..=150`, default `25`).
    pub margin_x: u16,
    /// Top/bottom safe margin in scaled pixels (`0..=150`, default `22`).
    pub margin_y: u16,
    /// Place subtitles in black letterbox margins when video aspect differs from viewport (`sub-use-margins`).
    pub use_margins: bool,
    /// How global Subtitle Studio styles override embedded ASS/SSA subtitle scripts (`sub-ass-override`).
    pub ass_override: SubtitleAssOverride,
    /// Automatically repair overlapping/flickering subtitle timestamps (`sub-fix-timing`).
    pub fix_timing: bool,
}

impl Default for SubtitleStyleSettings {
    fn default() -> Self {
        Self {
            preset: SubtitleStylePreset::CinemaCrisp,
            font_family: None,
            font_size: 46,
            bold: true,
            italic: false,
            text_color_hex: "#FFFFFF".to_owned(),
            text_opacity: 100,
            border_style: SubtitleBorderStyle::OutlineAndShadow,
            border_size: 2.4,
            border_color_hex: "#000000".to_owned(),
            border_opacity: 95,
            shadow_offset: 1.8,
            shadow_color_hex: "#000000".to_owned(),
            shadow_opacity: 65,
            blur: 0.3,
            background_color_hex: "#000000".to_owned(),
            background_opacity: 0,
            letter_spacing: 0.0,
            align_x: SubtitleAlignX::Center,
            align_y: SubtitleAlignY::Bottom,
            vertical_pos_percent: 95,
            secondary_pos_percent: 8,
            secondary_delay_ms: 0,
            margin_x: 25,
            margin_y: 22,
            use_margins: true,
            ass_override: SubtitleAssOverride::Force,
            fix_timing: true,
        }
    }
}

/// Real-time audio gain boost, low-shelf bass boost, and dynamic limiter controls.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioEnhancementSettings {
    /// Enable the volume booster and audio enhancement pipeline.
    pub boost_enabled: bool,
    /// Linear output gain multiplier (`1.0..=10.0`, corresponding to `100%..=1000%`).
    pub volume_boost: f32,
    /// Low-shelf bass boost in decibels (`0.0..=12.0`).
    pub bass_boost_db: f32,
    /// Apply a dynamic compressor/limiter stage to prevent clipping during high gain boost.
    pub compressor_limiter: bool,
}

impl Default for AudioEnhancementSettings {
    fn default() -> Self {
        Self {
            boost_enabled: false,
            volume_boost: 1.0,
            bass_boost_db: 0.0,
            compressor_limiter: true,
        }
    }
}

/// Action triggered when scrolling the mouse wheel over the active video stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WheelAction {
    /// Adjust volume level (default primary wheel action).
    #[default]
    Volume,
    /// Adjust playback speed.
    PlaybackSpeed,
    /// Seek forward or backward along the timeline.
    Seek,
    /// Ignore mouse wheel events on the video stage.
    Disabled,
}

/// Mouse wheel interaction settings over the video player surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WheelControlSettings {
    /// Enable mouse wheel control directly on the video surface.
    pub enabled: bool,
    /// Action performed on unmodified mouse wheel scroll.
    pub primary_action: WheelAction,
    /// Secondary action performed while holding Shift during wheel scroll.
    pub shift_action: WheelAction,
    /// Volume step per wheel notch in percent (`1..=50`, default `5`).
    pub volume_step_percent: u8,
    /// Playback speed increment per wheel notch (`0.01..=1.0`, default `0.10`).
    pub speed_step: f32,
}

impl Default for WheelControlSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            primary_action: WheelAction::Volume,
            shift_action: WheelAction::PlaybackSpeed,
            volume_step_percent: 5,
            speed_step: 0.10,
        }
    }
}

/// Lights-out cinema backdrop dimming and ambient glow controls around the Watch video stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CinemaDimmingSettings {
    /// Dim all UI shell elements outside the video stage.
    pub enabled: bool,
    /// Backdrop tint color in `#RRGGBB` hex format.
    pub backdrop_hex: String,
    /// Backdrop dimming opacity (`0.0..=0.95`, default `0.82`).
    pub backdrop_opacity: f32,
    /// Automatically activate cinema dimming when playback starts.
    pub auto_enable_on_play: bool,
    /// Render a subtle ambient illumination glow behind the video stage.
    pub ambient_glow: bool,
}

impl Default for CinemaDimmingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            backdrop_hex: "#000000".to_owned(),
            backdrop_opacity: 0.82,
            auto_enable_on_play: false,
            ambient_glow: false,
        }
    }
}

/// Anchor corner for the scroll-activated sticky mini-player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MiniPlayerCorner {
    /// Lower-right corner (default).
    #[default]
    BottomRight,
    /// Lower-left corner.
    BottomLeft,
    /// Upper-right corner.
    TopRight,
    /// Upper-left corner.
    TopLeft,
}

/// Preset 16:9 footprint for the scroll-activated sticky mini-player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MiniPlayerSize {
    /// Compact `320x180` mini-player.
    Small,
    /// Balanced `420x236` mini-player (default).
    #[default]
    Medium,
    /// Large `520x292` mini-player.
    Large,
}

impl MiniPlayerSize {
    /// Logical `16:9` `(width, height)` dimensions in DIPs.
    #[must_use]
    pub const fn dimensions_px(self) -> (u32, u32) {
        match self {
            Self::Small => (320, 180),
            Self::Medium => (420, 236),
            Self::Large => (520, 292),
        }
    }
}

/// Settings for the scroll-activated sticky mini-player on the Watch page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollMiniPlayerSettings {
    /// Pin a floating mini-player automatically when scrolling down into comments/description.
    pub enabled: bool,
    /// Target viewport corner.
    pub corner: MiniPlayerCorner,
    /// Target 16:9 size tier.
    pub size: MiniPlayerSize,
}

impl Default for ScrollMiniPlayerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            corner: MiniPlayerCorner::BottomRight,
            size: MiniPlayerSize::Medium,
        }
    }
}

/// Autoplay policy when opening Watch tabs in the foreground or background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoplayPolicy {
    /// Start playback automatically upon opening a Watch tab (default).
    #[default]
    PlayAlways,
    /// Allow autoplay in the active tab, but hold background tabs paused until focused.
    PauseInBackgroundTabs,
    /// Always open Watch tabs paused until the user presses Play.
    PreventAutoplay,
}

/// Preferred adaptive video codec selection bias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoCodecPreference {
    /// Automatically choose the best supported stream for the machine (default).
    #[default]
    Auto,
    /// Prefer AV1 (`av01`) streams when available.
    Av1,
    /// Prefer VP9 (`vp9` / `vp09`) streams when available.
    Vp9,
    /// Prefer H.264 / AVC (`avc1`) streams for maximum hardware compatibility.
    AvcH264,
}

/// Behavior when encountering or opening short vertical videos (Shorts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortsBehavior {
    /// Display Shorts in standard feeds and cards normally.
    ShowNormal,
    /// Open Shorts in the full Watch stage with timeline scrubbing, filters, and chapters (default).
    #[default]
    RedirectToWatchPlayer,
    /// Hide Shorts completely from feeds, channel tabs, and recommendations.
    HideCompletely,
}

/// Placement of the customizable quick-action enhancement controls bar on the Watch stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ControlBarPlacement {
    /// Render a slim icon-only control bar directly beneath the video player.
    BelowPlayer,
    /// Embed quick-action enhancement icons directly inside the center of the bottom video player HUD (default).
    #[default]
    InsidePlayer,
}

/// Per-icon visibility flags for the customizable Watch enhancement controls bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnhancementBarControls {
    /// Show the whole-video loop toggle button.
    pub loop_video: bool,
    /// Show the stop playback button.
    pub stop_playback: bool,
    /// Show the audio volume booster popover button.
    pub volume_booster: bool,
    /// Show the distraction-free focus mode toggle button.
    pub focus_mode: bool,
    /// Show the lights-out cinema dimming toggle button.
    pub cinema_mode: bool,
    /// Show the expanded theater viewing mode toggle button.
    pub theater_mode: bool,
    /// Show the detached floating Picture-in-Picture button.
    pub popout_pip: bool,
    /// Show the decrease playback speed step button.
    pub speed_decrease: bool,
    /// Show the interactive playback speed indicator / popover button.
    pub speed_indicator: bool,
    /// Show the increase playback speed step button.
    pub speed_increase: bool,
    /// Show the real-time video color filter popover button.
    pub video_filters: bool,
    /// Show the horizontal mirror flip toggle button.
    pub flip_horizontal: bool,
    /// Show the vertical mirror flip toggle button.
    pub flip_vertical: bool,
    /// Show the 90-degree clockwise video rotation button.
    pub rotate_video: bool,
    /// Show the frame-accurate screenshot capture button.
    pub screenshot: bool,
    /// Show the keyboard shortcuts cheatsheet button.
    pub shortcuts: bool,
    /// Show the Stats for Nerds diagnostic overlay toggle button.
    pub stats_overlay: bool,
    /// Show the precision A-B repeat loop popover button.
    pub ab_loop: bool,
    /// Show the SponsorBlock submit/vote popover button.
    pub sponsorblock: bool,
    /// Show the external desktop player launch button.
    pub external_player: bool,
    /// Show the enhancement controls settings shortcut button.
    pub settings: bool,
}

impl EnhancementBarControls {
    /// Returns a preset with every individual enhancement control icon enabled.
    #[must_use]
    pub const fn all_enabled() -> Self {
        Self {
            loop_video: true,
            stop_playback: true,
            volume_booster: true,
            focus_mode: true,
            cinema_mode: true,
            theater_mode: true,
            popout_pip: true,
            speed_decrease: true,
            speed_indicator: true,
            speed_increase: true,
            video_filters: true,
            flip_horizontal: true,
            flip_vertical: true,
            rotate_video: true,
            screenshot: true,
            shortcuts: true,
            stats_overlay: true,
            ab_loop: true,
            sponsorblock: true,
            external_player: true,
            settings: true,
        }
    }
}

impl Default for EnhancementBarControls {
    fn default() -> Self {
        Self {
            loop_video: true,
            stop_playback: false,
            volume_booster: true,
            focus_mode: true,
            cinema_mode: true,
            theater_mode: true,
            popout_pip: false,
            speed_decrease: false,
            speed_indicator: true,
            speed_increase: true,
            video_filters: true,
            flip_horizontal: false,
            flip_vertical: false,
            rotate_video: false,
            screenshot: true,
            shortcuts: false,
            stats_overlay: false,
            ab_loop: false,
            sponsorblock: false,
            external_player: false,
            settings: false,
        }
    }
}

/// Integrated native Player Enhancement Suite preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerEnhancementSettings {
    /// Autoplay behavior for active and background Watch tabs.
    pub autoplay_policy: AutoplayPolicy,
    /// Automatically pause playback in other open tabs when starting playback here.
    pub pause_other_tabs_on_play: bool,
    /// Preferred adaptive video codec family.
    pub preferred_codec: VideoCodecPreference,
    /// Prefer `<= 30 fps` streams over 50/60 fps streams to reduce GPU/battery usage.
    pub disable_high_framerate: bool,
    /// Preferred quality tier when switching into fullscreen playback.
    pub default_fullscreen_quality: MediaQuality,
    /// Preferred quality tier when watching playlist queues.
    pub default_playlist_quality: MediaQuality,
    /// Fine playback speed increment step (`0.01..=1.0`, default `0.05`).
    pub speed_step: f32,
    /// Policy for handling Shorts items.
    pub shorts_behavior: ShortsBehavior,
    /// Automatically expand the full video description panel on the Watch page.
    pub auto_expand_description: bool,
    /// Enable whole-video repeat looping by default on newly opened videos.
    pub loop_video_default: bool,
    /// Preferred image format for frame-accurate screenshot capture.
    pub screenshot_format: ScreenshotFormat,
    /// Automatically copy captured screenshots to the system clipboard.
    pub screenshot_copy_to_clipboard: bool,
    /// Show the quick-action enhancement bar beneath the video stage.
    pub show_enhancement_bar: bool,
    /// Where quick-action enhancement controls appear relative to the video player.
    pub control_bar_placement: ControlBarPlacement,
    /// Center the control bar below the player when expanded in theater or fullscreen mode.
    pub center_control_bar_expanded: bool,
    /// Auto-hide the Watch player HUD bar until hovered, like the Windows taskbar.
    pub hud_auto_hide: bool,
    /// Per-icon visibility toggles for the enhancement controls bar.
    pub visible_controls: EnhancementBarControls,
    /// Real-time video color and shader filter settings.
    pub filters: VideoFilterSettings,
    /// Video horizontal flip and rotation settings.
    pub transform: VideoTransformSettings,
    /// Volume booster (`1x..=10x`), bass boost, and limiter settings.
    pub audio: AudioEnhancementSettings,
    /// 10-band parametric audio equalizer and stereo-to-mono downmix settings.
    pub equalizer: AudioEqualizerSettings,
    /// HDR tone-mapping, debanding, sharpening/upscaling, and optional GLSL shader settings.
    pub shaders: VideoQualityShaderSettings,
    /// Video-surface mouse wheel control settings.
    pub wheel: WheelControlSettings,
    /// Lights-out cinema dimming and ambient glow settings.
    pub cinema: CinemaDimmingSettings,
    /// Scroll-activated sticky mini-player settings.
    pub scroll_mini_player: ScrollMiniPlayerSettings,
}

impl Default for PlayerEnhancementSettings {
    fn default() -> Self {
        Self {
            autoplay_policy: AutoplayPolicy::PlayAlways,
            pause_other_tabs_on_play: true,
            preferred_codec: VideoCodecPreference::Auto,
            disable_high_framerate: false,
            default_fullscreen_quality: MediaQuality::P1080,
            default_playlist_quality: MediaQuality::Auto,
            speed_step: 0.05,
            shorts_behavior: ShortsBehavior::RedirectToWatchPlayer,
            auto_expand_description: false,
            loop_video_default: false,
            screenshot_format: ScreenshotFormat::Png,
            screenshot_copy_to_clipboard: true,
            show_enhancement_bar: true,
            control_bar_placement: ControlBarPlacement::InsidePlayer,
            center_control_bar_expanded: true,
            hud_auto_hide: false,
            visible_controls: EnhancementBarControls::default(),
            filters: VideoFilterSettings::default(),
            transform: VideoTransformSettings::default(),
            audio: AudioEnhancementSettings::default(),
            equalizer: AudioEqualizerSettings::default(),
            shaders: VideoQualityShaderSettings::default(),
            wheel: WheelControlSettings::default(),
            cinema: CinemaDimmingSettings::default(),
            scroll_mini_player: ScrollMiniPlayerSettings::default(),
        }
    }
}

/// Sort order for the Subscriptions feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedSortOrder {
    /// Most recently published first (default).
    #[default]
    NewestFirst,
    /// Oldest published first.
    OldestFirst,
    /// Shortest duration first.
    ShortestFirst,
    /// Longest duration first.
    LongestFirst,
    /// Randomized shuffle order.
    Shuffled,
}

/// Sort order for the local Playlists overview page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaylistIndexSort {
    /// Most recently modified playlists first.
    #[default]
    RecentlyUpdated,
    /// Alphabetical A-Z.
    AlphabeticalAsc,
    /// Alphabetical Z-A.
    AlphabeticalDesc,
    /// Highest video count first.
    MostItems,
    /// Lowest video count first.
    LeastItems,
    /// Most recently created first.
    RecentlyCreated,
}

/// Sort order for videos inside an individual playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaylistItemSort {
    /// User-defined drag-and-drop manual position.
    #[default]
    Custom,
    /// Most recently added to the playlist first.
    DateAddedNewest,
    /// Earliest added to the playlist first.
    DateAddedOldest,
    /// Most recently published video first.
    PublishedNewest,
    /// Oldest published video first.
    PublishedOldest,
    /// Video title A-Z.
    TitleAsc,
    /// Video title Z-A.
    TitleDesc,
    /// Shortest duration first.
    DurationAsc,
    /// Longest duration first.
    DurationDesc,
    /// Channel name A-Z.
    ChannelAsc,
    /// Channel name Z-A.
    ChannelDesc,
}

/// Sort order for the Watch History page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HistorySort {
    /// Most recently watched first.
    #[default]
    MostRecent,
    /// Oldest watched first.
    OldestFirst,
}

/// General application startup, backend routing, localization, and window behavior settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// Check for new Ecclesia Tube releases on startup (disabled by default for privacy).
    pub check_for_updates: bool,
    /// Automatically fall back across configured extraction backends on failure.
    pub backend_fallback: bool,
    /// Preferred extraction backend priority.
    pub backend_preference: BackendPreference,
    /// Initial route opened on launch.
    pub landing_page: LandingPage,
    /// Default feed and search card layout.
    pub list_layout: ListLayout,
    /// Automatically load the next page when scrolling near the end of lists.
    pub auto_load_more_paginated: bool,
    /// Fetch remote autocomplete search suggestions while typing (opt-in).
    pub enable_search_suggestions: bool,
    /// Open incoming `ecclesiatube://` deep links in a new tab instead of reusing active tab.
    pub open_deep_links_in_new_tab: bool,
    /// Open incoming deep links in a separate OS window.
    pub open_deep_links_in_new_window: bool,
    /// Hide the main window to the system tray when minimized.
    pub hide_to_tray_on_minimize: bool,
    /// Launch minimized in the system tray.
    pub start_minimized: bool,
    /// Pause playback in other windows when a new video starts playing.
    pub single_active_playback_window: bool,
    /// Preferred video card thumbnail frame strategy.
    pub thumbnail_preference: ThumbnailPreference,
    /// Two-letter ISO 3166-1 country code for regional discovery feeds.
    pub region: String,
    /// Preferred language code for remote video metadata (independent of UI locale).
    pub content_language: String,
    /// Request original untranslated creator titles instead of forced platform auto-translations.
    pub disable_auto_translated_titles: bool,
    /// Policy for opening external URLs inside descriptions and channel profiles.
    pub external_link_handling: ExternalLinkHandling,
    /// Default workspace profile identifier selected on startup.
    pub default_profile_id: String,
    /// Prompt to choose a workspace profile at startup.
    pub choose_profile_at_startup: bool,
    /// Store database and settings beside the executable in portable mode.
    pub portable_data_mode: bool,
    /// Sort Settings sections alphabetically (keeping General first).
    pub settings_section_sort_alphabetical: bool,
    /// Reveal advanced/expert settings sections in the Settings UI.
    pub advanced_settings_visible: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            check_for_updates: false,
            backend_fallback: true,
            backend_preference: BackendPreference::LocalFirst,
            landing_page: LandingPage::Subscriptions,
            list_layout: ListLayout::Grid,
            auto_load_more_paginated: true,
            enable_search_suggestions: false,
            open_deep_links_in_new_tab: true,
            open_deep_links_in_new_window: false,
            hide_to_tray_on_minimize: false,
            start_minimized: false,
            single_active_playback_window: true,
            thumbnail_preference: ThumbnailPreference::Default,
            region: "US".to_owned(),
            content_language: "en".to_owned(),
            disable_auto_translated_titles: true,
            external_link_handling: ExternalLinkHandling::OpenInDefaultBrowser,
            default_profile_id: "all-channels".to_owned(),
            choose_profile_at_startup: false,
            portable_data_mode: false,
            settings_section_sort_alphabetical: false,
            advanced_settings_visible: false,
        }
    }
}

/// Granular distraction-free visibility toggles across shell, feeds, channels, and Watch stage.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DistractionSettings {
    /// Hide view counts across cards and Watch headers.
    pub hide_view_counts: bool,
    /// Hide channel subscriber counts.
    pub hide_subscriber_counts: bool,
    /// Hide video like and dislike counts.
    pub hide_like_counts: bool,
    /// Hide sharing actions on Watch pages and cards.
    pub hide_sharing_actions: bool,
    /// Hide already-watched videos from subscription feeds.
    pub hide_watched_in_feeds: bool,
    /// Hide live streams from subscription feeds.
    pub hide_live_streams: bool,
    /// Hide scheduled upcoming premieres from subscription feeds.
    pub hide_upcoming_premieres: bool,
    /// Normalize shouted all-caps titles and repeated exclamation marks.
    pub calm_titles: bool,
    /// Hide the comments panel on Watch pages.
    pub hide_comments: bool,
    /// Hide the live chat panel on live broadcasts.
    pub hide_live_chat: bool,
    /// Hide related recommendation cards on Watch pages.
    pub hide_recommendations: bool,
    /// Hide chapter lists on Watch pages.
    pub hide_chapters: bool,
    /// Hide video descriptions on Watch pages.
    pub hide_description: bool,
    /// Hide Shorts tab and Shorts shelves across feeds and channels.
    pub hide_shorts: bool,
    /// Hide Trending / Discovery entry from the sidebar.
    pub hide_discovery: bool,
    /// Blur video thumbnails until hovered.
    pub blur_thumbnails: bool,
    /// Channel identifiers hidden from feeds and recommendations.
    pub hidden_channels: Vec<String>,
    /// Case-insensitive title keywords filtered out of feeds and recommendations.
    pub forbidden_title_terms: Vec<String>,
    /// Hide Popular discovery entry from the sidebar.
    pub hide_popular_in_sidebar: bool,
    /// Hide local Playlists section from the sidebar.
    pub hide_playlists_in_sidebar: bool,
    /// Hide active subscriptions quick-list from the sidebar.
    pub hide_active_subscriptions_in_sidebar: bool,
    /// Hide Videos tab on the Subscriptions page.
    pub hide_subscriptions_videos_tab: bool,
    /// Hide Shorts tab on the Subscriptions page.
    pub hide_subscriptions_shorts_tab: bool,
    /// Hide Live tab on the Subscriptions page.
    pub hide_subscriptions_live_tab: bool,
    /// Hide Posts tab on the Subscriptions page.
    pub hide_subscriptions_posts_tab: bool,
    /// Hide Home tab on channel pages.
    pub hide_channel_home_tab: bool,
    /// Hide Shorts tab on channel pages.
    pub hide_channel_shorts_tab: bool,
    /// Hide Playlists tab on channel pages.
    pub hide_channel_playlists_tab: bool,
    /// Hide Podcasts tab on channel pages.
    pub hide_channel_podcasts_tab: bool,
    /// Hide Shows tab on channel pages.
    pub hide_channel_shows_tab: bool,
    /// Hide Community Posts tab on channel pages.
    pub hide_channel_posts_tab: bool,
    /// Hide Releases tab on channel pages.
    pub hide_channel_releases_tab: bool,
    /// Hide Courses tab on channel pages.
    pub hide_channel_courses_tab: bool,
    /// Hide Featured Channels shelf on channel pages.
    pub hide_featured_channels: bool,
    /// Hide like counts on comments.
    pub hide_comment_likes: bool,
    /// Hide author profile photos on comments.
    pub hide_comment_avatars: bool,
    /// Hide recommendations from channels the active profile is not subscribed to.
    pub hide_unsubscribed_recommendations: bool,
    /// Hide direct external platform links inside card menus.
    pub hide_external_platform_links: bool,
    /// Hide members-only paywalled videos from feeds and search.
    pub hide_members_only: bool,
    /// Hide videos carrying AI-generated content disclosures.
    pub hide_ai_generated_content: bool,
    /// Case-insensitive regular expressions filtering matching titles.
    pub forbidden_title_regexes: Vec<String>,
    /// Optional minimum video duration filter in seconds.
    pub min_duration_secs: Option<u64>,
    /// Optional maximum video duration filter in seconds.
    pub max_duration_secs: Option<u64>,
    /// Explicitly dismissed video identifiers ("Not Interested").
    pub dismissed_video_ids: Vec<String>,
}

/// Parental control policy settings. Passphrase hashes are never exported in settings backups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParentalSettings {
    /// Enforce family-safe filtering on search and playback.
    pub family_friendly_only: bool,
    /// Hide the global search bar.
    pub hide_search_bar: bool,
    /// Hide unsubscribe buttons.
    pub hide_unsubscribe_button: bool,
    /// Disable navigating to uploader channel pages.
    pub disable_channel_links: bool,
    /// Argon2id PHC hash protecting locked Settings and policies (never plaintext, never exported).
    #[serde(skip_serializing)]
    pub passphrase_hash: Option<String>,
    /// Hide uploader channel names across cards and Watch headers.
    pub hide_uploader_names: bool,
    /// Require parental unlock passphrase before modifying Settings.
    pub lock_settings_view: bool,
    /// Require parental unlock passphrase before modifying Profiles and folders.
    pub lock_profile_management: bool,
    /// Explicitly whitelisted video IDs permitted even under restricted policies.
    pub allowed_video_ids: Vec<String>,
    /// Failed passphrase attempts allowed before lockout cooldown activates.
    pub max_failed_attempts_before_cooldown: u32,
    /// Base lockout cooldown duration in seconds (scales exponentially on repeated failures).
    pub cooldown_base_secs: u64,
}

impl Default for ParentalSettings {
    fn default() -> Self {
        Self {
            family_friendly_only: false,
            hide_search_bar: false,
            hide_unsubscribe_button: false,
            disable_channel_links: false,
            passphrase_hash: None,
            hide_uploader_names: false,
            lock_settings_view: false,
            lock_profile_management: false,
            allowed_video_ids: Vec::new(),
            max_failed_attempts_before_cooldown: 5,
            cooldown_base_secs: 30,
        }
    }
}

/// Outbound network proxy protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyProtocol {
    /// SOCKS5 with remote DNS resolution (`socks5h`, recommended for Tor).
    #[default]
    Socks5h,
    /// HTTP proxy.
    Http,
    /// HTTPS proxy.
    Https,
}

/// Native Rust outbound proxy / Tor configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxySettings {
    /// Enable routing outbound media and API traffic through the configured proxy.
    pub enabled: bool,
    /// Proxy protocol.
    pub protocol: ProxyProtocol,
    /// Proxy hostname or IP address.
    pub host: String,
    /// Proxy TCP port.
    pub port: u16,
    /// Optional proxy username.
    pub username: Option<String>,
    /// Optional proxy password (never serialized in exported settings files).
    #[serde(skip_serializing)]
    pub password: Option<String>,
    /// Hostnames bypassing the configured proxy.
    pub bypass_hosts: Vec<String>,
    /// Optional custom PEM CA certificate path for inspecting or self-hosted HTTPS proxies.
    pub custom_ca_cert_path: Option<String>,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: ProxyProtocol::Socks5h,
            host: "127.0.0.1".to_owned(),
            port: 9050,
            username: None,
            password: None,
            bypass_hosts: vec!["localhost".to_owned(), "127.0.0.1".to_owned()],
            custom_ca_cert_path: None,
        }
    }
}

/// Player engine, default quality, audio, captions, screenshots, and external player settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerSettings {
    /// Preferred playback engine (`libmpv` native or external desktop player).
    pub engine: PlayerEngineKind,
    /// Preferred stream format mode.
    pub format_mode: StreamFormatMode,
    /// Preferred maximum resolution tier.
    pub default_quality: MediaQuality,
    /// Preferred initial Watch viewing mode.
    pub default_viewing_mode: ViewingMode,
    /// Default volume (`0.0..=2.0`).
    pub default_volume: f32,
    /// Default playback speed (`0.25..=10.0`).
    pub default_playback_rate: f32,
    /// Keyboard arrow seek step in seconds.
    pub skip_interval_secs: u32,
    /// Enable captions by default when available.
    pub captions_by_default: bool,
    /// Autoplay videos upon opening a Watch tab.
    pub autoplay_videos: bool,
    /// Autoplay next item in playlists and queue.
    pub autoplay_queue: bool,
    /// Enable real-time loudness normalization where supported.
    pub loudness_normalization: bool,
    /// Selected external player preset.
    pub external_player: ExternalPlayerPreset,
    /// Optional custom executable path overriding the preset default.
    pub external_player_path: Option<String>,
    /// Extra CLI arguments passed to the external player.
    pub external_player_args: Vec<String>,
    /// Persist last-adjusted playback volume across sessions.
    pub remember_volume_across_sessions: bool,
    /// Persist last-selected quality resolution across sessions.
    pub remember_quality_across_sessions: bool,
    /// Increment applied when adjusting speed up or down.
    pub playback_rate_step: f32,
    /// Maximum allowed playback speed slider upper bound (`1.0..=10.0`).
    pub max_playback_rate: f32,
    /// Preserve vocal pitch when playing at speeds other than `1.0x`.
    pub preserve_audio_pitch: bool,
    /// Skip silent pauses dynamically (when supported by `libmpv`).
    pub skip_silence: bool,
    /// Audio synchronization offset in milliseconds for Bluetooth headphones (`-5000..=5000`).
    pub audio_delay_ms: i32,
    /// Preferred audio output device identifier (`None` = system default).
    pub audio_output_device: Option<String>,
    /// Preferred BCP-47 audio language tag (`None` = creator original).
    pub default_audio_language: Option<String>,
    /// Always prefer creator's original audio track over auto-dubbed tracks.
    pub prefer_original_audio_track: bool,
    /// Preferred BCP-47 caption language tag (`None` = match UI locale).
    pub default_caption_language: Option<String>,
    /// Optional secondary BCP-47 caption language for simultaneous Dual Subtitles (`secondary-sid`).
    pub secondary_caption_language: Option<String>,
    /// Optional installed system font family for rendered subtitles (`None` = player default).
    pub caption_font_family: Option<String>,
    /// Subtitle foreground color in `#RRGGBB` hex format (default `#FFFFFF`).
    pub caption_color_hex: String,
    /// Subtitle outline border width in pixels (`0.0..=6.0`, default `2.5`).
    pub caption_border_size: f32,
    /// Subtitle vertical screen position percentage (`0..=100`, `100` = bottom edge, default `95`).
    pub caption_pos_percent: u8,
    /// Live subtitle timing synchronization offset in milliseconds (`-10000..=10000`).
    pub subtitle_delay_ms: i32,
    /// Full Subtitle Studio styling, bold/italic, outline, shadow, blur, box, alignment, margins,
    /// dual-subtitle positioning, and ASS override configuration.
    pub subtitle_style: SubtitleStyleSettings,
    /// Caption text size scale percentage (`50..=300`).
    pub caption_font_scale_percent: u16,
    /// Caption backdrop opacity percentage (`0..=100`).
    pub caption_background_opacity: u8,
    /// Allow adjusting volume by scrolling over the player.
    pub volume_mouse_scroll: bool,
    /// Allow adjusting playback speed via `Ctrl+Scroll` over the player.
    pub playback_rate_mouse_scroll: bool,
    /// Allow seeking via mouse scroll over the seekbar.
    pub seek_mouse_scroll: bool,
    /// Hold Spacebar for temporary `2.0x` playback speed.
    pub hold_space_double_speed: bool,
    /// Countdown seconds before auto-advancing to the next video (`0..=60`).
    pub autoplay_countdown_secs: u32,
    /// Pause unattended autoplay after this many idle hours (`1..=24`).
    pub autoplay_idle_interruption_hours: u32,
    /// Autoplay recommended Up Next video when queue and playlist end.
    pub play_next_video_automatically: bool,
    /// Automatically skip unavailable/private entries during playlist playback.
    pub auto_skip_unplayable_in_playlist: bool,
    /// Switch to audio-only stream automatically while window is minimized/backgrounded.
    pub audio_only_when_backgrounded: bool,
    /// Conserve bandwidth by preferring lower resolutions and disabling storyboards.
    pub low_data_mode: bool,
    /// Enable GPU hardware video decoding (`D3D11`/`VideoToolbox`/`VA-API`).
    pub hardware_decode_enabled: bool,
    /// Prefer SDR streams on SDR-only displays to avoid washed-out HDR tone mapping.
    pub disable_hdr_on_sdr_displays: bool,
    /// Proxy adaptive media stream chunks through configured privacy proxy instance.
    pub proxy_media_streams: bool,
    /// Show large centered play button overlay when paused.
    pub display_center_play_button: bool,
    /// Prevent OS display sleep and screensaver during active video playback.
    pub prevent_display_sleep_during_playback: bool,
    /// Publish Now Playing metadata to Windows SMTC / macOS Now Playing / Linux MPRIS.
    pub enable_os_media_controls: bool,
    /// Respond to global hardware media play/pause/next/prev keys.
    pub enable_hardware_media_keys: bool,
    /// Enable native video frame screenshot capture.
    pub screenshot_enabled: bool,
    /// Where screenshots are saved or copied.
    pub screenshot_destination: ScreenshotDestination,
    /// Output image format for screenshots.
    pub screenshot_format: ScreenshotFormat,
    /// Lossy encoder quality (`0..=100`) for JPEG/WebP screenshots.
    pub screenshot_quality: u8,
    /// Default target directory when `screenshot_destination == DefaultFolder`.
    pub screenshot_folder_path: Option<String>,
    /// Tokenized screenshot filename template (`%Y%M%D-%H%N%S-%i`).
    pub screenshot_filename_pattern: String,
    /// Suppress warning dialogs when launching external players.
    pub external_player_ignore_warnings: bool,
    /// Omit preset default arguments when launching external players.
    pub external_player_ignore_default_args: bool,
    /// Native player enhancement suite (filters, transforms, volume boost, wheel, cinema dimming).
    pub enhancements: PlayerEnhancementSettings,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            engine: PlayerEngineKind::Libmpv,
            format_mode: StreamFormatMode::AdaptiveDash,
            default_quality: MediaQuality::P1080,
            default_viewing_mode: ViewingMode::Standard,
            default_volume: 1.0,
            default_playback_rate: 1.0,
            skip_interval_secs: 5,
            captions_by_default: false,
            autoplay_videos: true,
            autoplay_queue: true,
            loudness_normalization: false,
            external_player: ExternalPlayerPreset::Mpv,
            external_player_path: None,
            external_player_args: Vec::new(),
            remember_volume_across_sessions: true,
            remember_quality_across_sessions: false,
            playback_rate_step: 0.25,
            max_playback_rate: 16.0,
            preserve_audio_pitch: true,
            skip_silence: false,
            audio_delay_ms: 0,
            audio_output_device: None,
            default_audio_language: None,
            prefer_original_audio_track: true,
            default_caption_language: None,
            secondary_caption_language: None,
            caption_font_family: None,
            caption_color_hex: "#FFFFFF".to_owned(),
            caption_border_size: 2.5,
            caption_pos_percent: 95,
            subtitle_delay_ms: 0,
            subtitle_style: SubtitleStyleSettings::default(),
            caption_font_scale_percent: 100,
            caption_background_opacity: 75,
            volume_mouse_scroll: true,
            playback_rate_mouse_scroll: true,
            seek_mouse_scroll: false,
            hold_space_double_speed: true,
            autoplay_countdown_secs: 5,
            autoplay_idle_interruption_hours: 3,
            play_next_video_automatically: false,
            auto_skip_unplayable_in_playlist: true,
            audio_only_when_backgrounded: false,
            low_data_mode: false,
            hardware_decode_enabled: true,
            disable_hdr_on_sdr_displays: true,
            proxy_media_streams: false,
            display_center_play_button: true,
            prevent_display_sleep_during_playback: true,
            enable_os_media_controls: true,
            enable_hardware_media_keys: true,
            screenshot_enabled: true,
            screenshot_destination: ScreenshotDestination::PromptFolder,
            screenshot_format: ScreenshotFormat::Png,
            screenshot_quality: 92,
            screenshot_folder_path: None,
            screenshot_filename_pattern: "%Y%M%D-%H%N%S-%i".to_owned(),
            external_player_ignore_warnings: false,
            external_player_ignore_default_args: false,
            enhancements: PlayerEnhancementSettings::default(),
        }
    }
}

/// SponsorBlock, DeArrow, and Return Dislike enrichment settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnrichmentSettings {
    /// Enable k-anonymity SponsorBlock lookups.
    pub sponsorblock_enabled: bool,
    /// SponsorBlock API base URL.
    pub sponsorblock_base_url: String,
    /// Show non-intrusive toast notification when a segment is skipped.
    pub show_skip_toast: bool,
    /// Per-category skip/display actions.
    pub sponsor_rules: Vec<SponsorCategoryRule>,
    /// Channel identifiers excluded from SponsorBlock skipping.
    pub excluded_channels: Vec<String>,
    /// Enable DeArrow title replacements on cards and Watch page.
    pub dearrow_titles_enabled: bool,
    /// Enable DeArrow thumbnail replacements on cards and Watch page.
    pub dearrow_thumbnails_enabled: bool,
    /// Enable opt-in community dislike count lookups.
    pub return_dislikes_enabled: bool,
    /// Ignore SponsorBlock segments shorter than this duration in milliseconds (`0..=60000`).
    pub sponsorblock_min_segment_ms: u32,
    /// Show one-click Unskip / Reskip control after automatic skips.
    pub sponsorblock_allow_unskip: bool,
    /// Show full-video SponsorBlock category badges when a video is labeled as wholly sponsored.
    pub sponsorblock_show_full_video_labels: bool,
    /// DeArrow thumbnail generator base URL.
    pub dearrow_thumbnail_base_url: String,
    /// Apply DeArrow branding consistently on the Watch page in addition to feed cards.
    pub dearrow_apply_on_watch_page: bool,
    /// Prefer DeArrow casual title formatting mode.
    pub dearrow_casual_mode: bool,
    /// Opt-in dislike statistics API base URL.
    pub return_dislikes_base_url: String,
}

impl Default for EnrichmentSettings {
    fn default() -> Self {
        let sponsor_rules = SponsorCategory::ALL
            .iter()
            .map(|&category| SponsorCategoryRule {
                category,
                action: match category {
                    SponsorCategory::Sponsor => SponsorAction::AutoSkip,
                    _ => SponsorAction::ShowInSeekBar,
                },
                color_hex: None,
            })
            .collect();
        Self {
            sponsorblock_enabled: false,
            sponsorblock_base_url: "https://sponsor.ajay.app".to_owned(),
            show_skip_toast: true,
            sponsor_rules,
            excluded_channels: Vec::new(),
            dearrow_titles_enabled: false,
            dearrow_thumbnails_enabled: false,
            return_dislikes_enabled: false,
            sponsorblock_min_segment_ms: 1_000,
            sponsorblock_allow_unskip: true,
            sponsorblock_show_full_video_labels: true,
            dearrow_thumbnail_base_url: "https://dearrow-thumb.ajay.app".to_owned(),
            dearrow_apply_on_watch_page: true,
            dearrow_casual_mode: false,
            return_dislikes_base_url: "https://returnyoutubedislikeapi.com".to_owned(),
        }
    }
}

/// Default base application font size in logical points (`14 pt` = `1.0x` scale).
pub const DEFAULT_APP_FONT_SIZE_PT: f32 = 14.0;
/// Minimum configurable base application font size in logical points.
pub const MIN_APP_FONT_SIZE_PT: f32 = 8.0;
/// Maximum configurable base application font size in logical points.
pub const MAX_APP_FONT_SIZE_PT: f32 = 32.0;

/// Default expanded width of the left navigation sidebar in logical pixels.
pub const DEFAULT_SIDEBAR_WIDTH_PX: u16 = 192;
/// Minimum resizable width of the expanded left navigation sidebar in logical pixels.
pub const MIN_SIDEBAR_WIDTH_PX: u16 = 148;
/// Maximum resizable width of the expanded left navigation sidebar in logical pixels.
pub const MAX_SIDEBAR_WIDTH_PX: u16 = 360;
/// Default number of channel icons per row in the sidebar Channels grid.
pub const DEFAULT_SIDEBAR_CHANNELS_GRID_COLUMNS: u8 = 3;
/// Minimum number of channel icons per row in the sidebar Channels grid.
pub const MIN_SIDEBAR_CHANNELS_GRID_COLUMNS: u8 = 2;
/// Maximum number of channel icons per row in the sidebar Channels grid.
pub const MAX_SIDEBAR_CHANNELS_GRID_COLUMNS: u8 = 5;

/// Normalizes a raw floating-point font size into the valid `[8.0, 32.0]` pt range rounded to 2
/// decimal places (falling back to `14.0` if non-finite or non-positive).
#[must_use]
pub fn normalize_font_size_pt(size_pt: f32) -> f32 {
    if !size_pt.is_finite() || size_pt <= 0.0 {
        return DEFAULT_APP_FONT_SIZE_PT;
    }
    let rounded = (size_pt * 100.0).round() / 100.0;
    rounded.clamp(MIN_APP_FONT_SIZE_PT, MAX_APP_FONT_SIZE_PT)
}

/// Parses a user-entered font size string (such as `"12.34"`, `"12,34"`, `"14 pt"`, or `"16.5px"`)
/// into a normalized `[8.0, 32.0]` pt value rounded to 2 decimal places.
#[must_use]
pub fn parse_font_size_pt(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_suffix("pt")
        .or_else(|| trimmed.strip_suffix("PT"))
        .or_else(|| trimmed.strip_suffix("px"))
        .or_else(|| trimmed.strip_suffix("PX"))
        .unwrap_or(trimmed)
        .trim()
        .replace(',', ".");
    let parsed: f32 = stripped.parse().ok()?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return None;
    }
    Some(normalize_font_size_pt(parsed))
}

/// Formats a font size cleanly without unnecessary trailing zeros (for example `14.0` -> `"14"`,
/// `12.5` -> `"12.5"`, `12.34` -> `"12.34"`).
#[must_use]
pub fn format_font_size_pt(size_pt: f32) -> String {
    let v = normalize_font_size_pt(size_pt);
    let formatted = format!("{v:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

/// Appearance, window frame, tab strip, icon scale, layout, and localization settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// Active top-level UI layout style (`CinemaModern` default or `ClassicDesktop`).
    pub ui_layout_style: UiLayoutStyle,
    /// Active light/dark/system mode.
    pub theme_mode: ThemeMode,
    /// Active curated OKLCH theme family.
    pub theme_family: ThemeFamily,
    /// Active application icon (`RT_GROUP_ICON 1..=6`).
    pub app_icon: AppIconStyle,
    /// Optional installed system font family name (`None` = OS system UI font).
    pub font_family: Option<String>,
    /// Default application base font size in logical points (`8.0..=32.0`, default `14.0`, supports decimals such as `12.34`).
    pub font_size_pt: f32,
    /// Active title-bar tab strip presentation style.
    pub tab_bar_style: TabBarStyle,
    /// Show crisp borders around tabs.
    pub tab_borders: bool,
    /// Optional custom `#RRGGBB` tab outline color (`None` = automatic theme token).
    pub tab_outline_color_hex: Option<String>,
    /// Window caption button geometry (`PrecisionMiter` default).
    pub caption_geometry: CaptionGeometry,
    /// Optional caption button bounding boxes (`NoBoxes` default).
    pub caption_box_style: CaptionBoxStyle,
    /// Caption color policy (`CloseHoverOnly` default).
    pub caption_color_policy: CaptionColorPolicy,
    /// Reactive UI icon color mode (`Monochrome` default, `LuminousColors` opt-in).
    pub icon_color_mode: IconColorMode,
    /// Toolbar and rail SVG icon size in logical pixels (`14..=36`, default `25`).
    pub icon_size_px: u16,
    /// Overall UI scale percentage (`50..=300`, default `100`).
    pub ui_scale_percent: u16,
    /// Interface density preference.
    pub density: LayoutDensity,
    /// Active UI locale tag (`"en"` or `"ar"`).
    pub locale: String,
    /// Respect or force reduced motion.
    pub reduce_motion: bool,
    /// Theme family used when `theme_mode == System` and OS is in Light mode.
    pub light_theme_family: ThemeFamily,
    /// Theme family used when `theme_mode == System` and OS is in Dark mode.
    pub dark_theme_family: ThemeFamily,
    /// Optional custom primary accent `#RRGGBB` override.
    pub accent_color_hex: Option<String>,
    /// Optional custom secondary accent `#RRGGBB` override.
    pub secondary_accent_hex: Option<String>,
    /// Navigation sidebar display width mode.
    pub sidebar_mode: SidebarMode,
    /// User-resizable expanded width of the left navigation sidebar in logical pixels (`148..=360`, default `192`).
    pub sidebar_width_px: u16,
    /// Subscribed channels presentation in the left sidebar (`List` or `Grid`).
    pub sidebar_channels_layout: SidebarChannelsLayout,
    /// Number of channel avatar icons per row when `sidebar_channels_layout == Grid` (`2..=5`, default `3`).
    pub sidebar_channels_grid_columns: u8,
    /// Legacy/shortcut toggle indicating whether the sidebar is expanded.
    pub expand_sidebar: bool,
    /// Hide text captions beneath compact sidebar icons.
    pub hide_sidebar_labels: bool,
    /// Hide top header brand mark.
    pub hide_header_logo: bool,
    /// Disable smooth inertial list scrolling.
    pub disable_smooth_scrolling: bool,
    /// Mouse wheel scroll speed percentage (`25..=400`, default `100`).
    pub scroll_speed_percent: u16,
    /// Independent thumbnail scale percentage relative to UI text (`50..=200`).
    pub thumbnail_scale_percent: u16,
    /// Expand Watch page content container to full window width.
    pub full_width_watch_layout: bool,
    /// Dock comments in a side pane beside the video player on wide screens.
    pub comments_beside_video: bool,
    /// Dock interactive chapters in a side pane beside the video player.
    pub chapters_beside_video: bool,
    /// Display small playlist membership badges on saved video cards.
    pub show_playlist_membership_badge: bool,
    /// Show exact calendar date and wall-clock time on Watch History entries.
    pub show_exact_watch_timestamps: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            ui_layout_style: UiLayoutStyle::CinemaModern,
            theme_mode: ThemeMode::System,
            theme_family: ThemeFamily::CinemaDark,
            app_icon: AppIconStyle::AluminumSapphire,
            font_family: None,
            font_size_pt: DEFAULT_APP_FONT_SIZE_PT,
            tab_bar_style: TabBarStyle::Capsules,
            tab_borders: false,
            tab_outline_color_hex: None,
            caption_geometry: CaptionGeometry::PrecisionMiter,
            caption_box_style: CaptionBoxStyle::NoBoxes,
            caption_color_policy: CaptionColorPolicy::CloseHoverOnly,
            icon_color_mode: IconColorMode::Monochrome,
            icon_size_px: 25,
            ui_scale_percent: 100,
            density: LayoutDensity::Comfortable,
            locale: "en".to_owned(),
            reduce_motion: false,
            light_theme_family: ThemeFamily::StudioLight,
            dark_theme_family: ThemeFamily::CinemaDark,
            accent_color_hex: None,
            secondary_accent_hex: None,
            sidebar_mode: SidebarMode::Expanded,
            sidebar_width_px: DEFAULT_SIDEBAR_WIDTH_PX,
            sidebar_channels_layout: SidebarChannelsLayout::List,
            sidebar_channels_grid_columns: DEFAULT_SIDEBAR_CHANNELS_GRID_COLUMNS,
            expand_sidebar: true,
            hide_sidebar_labels: false,
            hide_header_logo: false,
            disable_smooth_scrolling: false,
            scroll_speed_percent: 100,
            thumbnail_scale_percent: 100,
            full_width_watch_layout: false,
            comments_beside_video: false,
            chapters_beside_video: true,
            show_playlist_membership_badge: true,
            show_exact_watch_timestamps: false,
        }
    }
}

impl AppearanceSettings {
    /// Extracts the configured custom primary and secondary accent palette overrides.
    #[must_use]
    pub fn custom_palette_override(&self) -> CustomThemePaletteOverride {
        CustomThemePaletteOverride {
            accent_hex: self.accent_color_hex.clone(),
            secondary_hex: self.secondary_accent_hex.clone(),
        }
    }

    /// Applies `palette` onto `accent_color_hex` and `secondary_accent_hex`.
    pub fn set_custom_palette_override(&mut self, palette: CustomThemePaletteOverride) {
        self.accent_color_hex = palette.accent_hex;
        self.secondary_accent_hex = palette.secondary_hex;
    }
}

/// Subscription feed refresh, channel limits, and polling preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubscriptionsSettings {
    /// Automatically refresh subscriptions on application startup.
    pub fetch_automatically_on_startup: bool,
    /// Maximum concurrent conditional RSS HTTP requests (`1..=32`).
    pub rss_poll_concurrency: u16,
    /// Fall back from RSS to local extraction if RSS rate limits occur.
    pub rss_fallback_to_api_on_rate_limit: bool,
    /// Ask for confirmation before unsubscribing from a channel.
    pub confirm_before_unsubscribe: bool,
    /// Limit subscription feed to only the latest N videos per channel.
    pub only_show_latest_from_channel: bool,
    /// Number of latest videos per channel when `only_show_latest_from_channel` is enabled.
    pub latest_per_channel_limit: u32,
    /// Display a "New since last visit" divider inside the Subscriptions feed.
    pub show_new_since_last_visit_divider: bool,
    /// Default sorting order for the Subscriptions feed.
    pub default_feed_sort: FeedSortOrder,
    /// Load channel tabs lazily on demand instead of fetching all tabs eagerly.
    pub lazy_load_channel_tabs: bool,
}

impl Default for SubscriptionsSettings {
    fn default() -> Self {
        Self {
            fetch_automatically_on_startup: true,
            rss_poll_concurrency: 8,
            rss_fallback_to_api_on_rate_limit: true,
            confirm_before_unsubscribe: true,
            only_show_latest_from_channel: false,
            latest_per_channel_limit: 1,
            show_new_since_last_visit_divider: true,
            default_feed_sort: FeedSortOrder::NewestFirst,
            lazy_load_channel_tabs: true,
        }
    }
}

/// Privacy, history retention, resume threshold, and tracking-hygiene settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    /// Persist the last viewed playlist context alongside Watch History entries.
    pub save_last_viewed_playlist_in_history: bool,
    /// Minimum watched seconds before saving or resuming playback position.
    pub resume_threshold_secs: u64,
    /// Percentage of duration watched before a video counts as fully watched (`1..=100`).
    pub watched_completion_percent: u8,
    /// Optional automatic pruning cutoff for Watch History in days (`None` = keep forever).
    pub auto_prune_history_after_days: Option<u32>,
    /// Strip tracking parameters (`utm_*`, `si`, `pp`, `feature`) when copying or opening links.
    pub strip_tracking_query_params: bool,
    /// Purge temporary HTTP/image cache directories on clean application shutdown.
    pub clear_temp_cache_on_exit: bool,
    /// Target local playlist identifier used by the one-click Quick Bookmark action.
    pub quick_bookmark_playlist_id: String,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            save_last_viewed_playlist_in_history: true,
            resume_threshold_secs: 5,
            watched_completion_percent: 90,
            auto_prune_history_after_days: None,
            strip_tracking_query_params: true,
            clear_temp_cache_on_exit: false,
            quick_bookmark_playlist_id: "watch-later".to_owned(),
        }
    }
}

/// Offline download queue defaults and container metadata embedding preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadsSettings {
    /// Optional default destination directory for offline downloads (redacted on export).
    pub default_output_dir: Option<String>,
    /// Default media container kind.
    pub default_kind: DownloadKind,
    /// Default maximum video resolution tier.
    pub default_quality: MediaQuality,
    /// Maximum concurrent background download workers (`1..=16`).
    pub max_concurrent_downloads: u8,
    /// Embed available subtitles inside downloaded containers.
    pub embed_subtitles: bool,
    /// Embed video chapters inside downloaded containers.
    pub embed_chapters: bool,
    /// Embed video thumbnail cover artwork inside downloaded containers.
    pub embed_thumbnail: bool,
    /// Safe tokenized output filename template.
    pub filename_template: String,
}

impl Default for DownloadsSettings {
    fn default() -> Self {
        Self {
            default_output_dir: None,
            default_kind: DownloadKind::VideoAndAudio,
            default_quality: MediaQuality::P1080,
            max_concurrent_downloads: 2,
            embed_subtitles: true,
            embed_chapters: true,
            embed_thumbnail: true,
            filename_template: "{channel} - {title} [{id}]".to_owned(),
        }
    }
}

/// Persistent UI sorting and behavior preferences for playlists and history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryUiSettings {
    /// Sort order for the local Playlists index.
    pub playlist_index_sort: PlaylistIndexSort,
    /// Default sort order inside newly opened playlists.
    pub default_playlist_item_sort: PlaylistItemSort,
    /// Sort order for the Watch History list.
    pub history_sort: HistorySort,
    /// Match case when searching Watch History.
    pub history_case_sensitive_search: bool,
    /// When removing watched videos from a playlist, remove only fully watched items.
    pub remove_only_fully_watched: bool,
    /// Allow adding duplicate videos to playlists without confirmation.
    pub allow_playlist_duplicates_by_default: bool,
}

impl Default for LibraryUiSettings {
    fn default() -> Self {
        Self {
            playlist_index_sort: PlaylistIndexSort::RecentlyUpdated,
            default_playlist_item_sort: PlaylistItemSort::Custom,
            history_sort: HistorySort::MostRecent,
            history_case_sensitive_search: false,
            remove_only_fully_watched: true,
            allow_playlist_duplicates_by_default: false,
        }
    }
}

/// Persisted keyboard shortcut preset and minimal user remapping diff.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutSettings {
    /// Active base shortcut layout preset.
    pub preset: ShortcutPreset,
    /// Remapped action chords overriding the active preset.
    pub custom_bindings: BTreeMap<ShortcutAction, KeyChord>,
    /// Actions explicitly unbound by the user.
    pub unbound_actions: BTreeSet<ShortcutAction>,
}

/// Machine-local OS window geometry restored across launches (redacted on portable export).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// Restore last window dimensions and position on launch.
    pub restore_window_geometry: bool,
    /// Last saved window outer width in logical pixels.
    pub last_width: Option<u32>,
    /// Last saved window outer height in logical pixels.
    pub last_height: Option<u32>,
    /// Last saved window X coordinate.
    pub last_x: Option<i32>,
    /// Last saved window Y coordinate.
    pub last_y: Option<i32>,
    /// Whether the window was maximized when closed.
    pub last_maximized: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            restore_window_geometry: true,
            last_width: None,
            last_height: None,
            last_x: None,
            last_y: None,
            last_maximized: false,
        }
    }
}

/// Top-level persisted application configuration (`settings.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// General startup, routing, and region preferences.
    pub general: GeneralSettings,
    /// Appearance, theme, tab bar, and icon preferences.
    pub appearance: AppearanceSettings,
    /// Playback engine and Watch preferences.
    pub player: PlayerSettings,
    /// Community enrichment preferences.
    pub enrichment: EnrichmentSettings,
    /// Distraction-free visibility preferences.
    pub distraction: DistractionSettings,
    /// Subscription feed refresh and channel display preferences.
    pub subscriptions: SubscriptionsSettings,
    /// Local parental control policy.
    pub parental: ParentalSettings,
    /// Outbound proxy / Tor configuration.
    pub proxy: ProxySettings,
    /// Privacy, resume thresholds, and retention preferences.
    pub privacy: PrivacySettings,
    /// Offline downloads defaults.
    pub downloads: DownloadsSettings,
    /// Library sorting and playlist UI preferences.
    pub library_ui: LibraryUiSettings,
    /// Keyboard shortcut preset and overrides.
    pub shortcuts: ShortcutSettings,
    /// Machine-local window geometry.
    pub window: WindowSettings,
    /// Whether watch history recording is enabled.
    pub remember_history: bool,
    /// Whether local search query history is recorded.
    pub remember_search_history: bool,
    /// Watch progress persistence mode.
    pub watched_progress_mode: WatchedProgressMode,
    /// Prefer conditional ETag RSS polling over API scraping for subscription feeds.
    pub use_rss_feeds: bool,
    /// Optional self-hosted privacy proxy instance URL (Invidious API).
    pub custom_proxy_instance_url: Option<String>,
    /// Protocol used when communicating with a self-hosted privacy proxy instance.
    #[serde(default)]
    pub proxy_instance_protocol: ProxyInstanceProtocol,
    /// Optional self-hosted Piped API base URL.
    #[serde(default)]
    pub piped_instance_url: Option<String>,
    /// Ordered fallback pool of self-hosted privacy proxy base URLs tried on failure.
    #[serde(default)]
    pub proxy_fallback_instances: Vec<String>,
    /// Optional encrypted CRDT multi-device sync configuration.
    #[serde(default)]
    pub sync: SyncSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            general: GeneralSettings::default(),
            appearance: AppearanceSettings::default(),
            player: PlayerSettings::default(),
            enrichment: EnrichmentSettings::default(),
            distraction: DistractionSettings::default(),
            subscriptions: SubscriptionsSettings::default(),
            parental: ParentalSettings::default(),
            proxy: ProxySettings::default(),
            privacy: PrivacySettings::default(),
            downloads: DownloadsSettings::default(),
            library_ui: LibraryUiSettings::default(),
            shortcuts: ShortcutSettings::default(),
            window: WindowSettings::default(),
            remember_history: true,
            remember_search_history: true,
            watched_progress_mode: WatchedProgressMode::Automatic,
            use_rss_feeds: true,
            custom_proxy_instance_url: None,
            proxy_instance_protocol: ProxyInstanceProtocol::Invidious,
            piped_instance_url: None,
            proxy_fallback_instances: Vec::new(),
            sync: SyncSettings::default(),
        }
    }
}

impl AppSettings {
    /// Returns a cloned copy strictly scrubbed of secrets and machine-local paths/geometry for
    /// safe portable export or multi-device sync.
    ///
    /// Guarantees that `parental.passphrase_hash` and `proxy.password` are ALWAYS cleared.
    #[must_use]
    pub fn redacted_for_export(&self) -> Self {
        let mut copy = self.clone();
        copy.parental.passphrase_hash = None;
        copy.proxy.password = None;
        copy.proxy.custom_ca_cert_path = None;
        copy.player.external_player_path = None;
        copy.player.screenshot_folder_path = None;
        copy.downloads.default_output_dir = None;
        copy.sync.folder_path = None;
        copy.window = WindowSettings::default();
        copy
    }

    /// Validates all bounded numeric fields inside `self`.
    ///
    /// # Errors
    /// Returns [`ValidationError::OutOfRange`] when any bounded value falls outside its legal range.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_range(
            "icon_size_px",
            i64::from(self.appearance.icon_size_px),
            14,
            36,
        )?;
        check_range(
            "ui_scale_percent",
            i64::from(self.appearance.ui_scale_percent),
            50,
            300,
        )?;
        check_range(
            "scroll_speed_percent",
            i64::from(self.appearance.scroll_speed_percent),
            25,
            400,
        )?;
        check_range(
            "thumbnail_scale_percent",
            i64::from(self.appearance.thumbnail_scale_percent),
            50,
            200,
        )?;
        check_range(
            "sponsorblock_min_segment_ms",
            i64::from(self.enrichment.sponsorblock_min_segment_ms),
            0,
            60_000,
        )?;
        if !(0.0..=2.0).contains(&self.player.default_volume) {
            return Err(ValidationError::OutOfRange {
                field: "default_volume",
                value: (self.player.default_volume * 100.0) as i64,
                min: 0,
                max: 200,
            });
        }
        if !(0.07..=16.0).contains(&self.player.default_playback_rate) {
            return Err(ValidationError::OutOfRange {
                field: "default_playback_rate",
                value: (self.player.default_playback_rate * 100.0) as i64,
                min: 7,
                max: 1600,
            });
        }
        if !(1.0..=16.0).contains(&self.player.max_playback_rate) {
            return Err(ValidationError::OutOfRange {
                field: "max_playback_rate",
                value: (self.player.max_playback_rate * 100.0) as i64,
                min: 100,
                max: 1600,
            });
        }
        let enh = &self.player.enhancements;
        check_f32_range("enhancements.speed_step", enh.speed_step, 0.01, 1.0)?;
        check_f32_range("filters.brightness", enh.filters.brightness, 0.0, 2.0)?;
        check_f32_range("filters.contrast", enh.filters.contrast, 0.0, 2.0)?;
        check_f32_range("filters.saturation", enh.filters.saturation, 0.0, 2.0)?;
        check_f32_range("filters.hue_deg", enh.filters.hue_deg, -180.0, 180.0)?;
        check_f32_range("filters.blur_px", enh.filters.blur_px, 0.0, 10.0)?;
        check_f32_range("filters.grayscale", enh.filters.grayscale, 0.0, 1.0)?;
        check_f32_range("filters.sepia", enh.filters.sepia, 0.0, 1.0)?;
        check_f32_range("filters.invert", enh.filters.invert, 0.0, 1.0)?;
        check_f32_range("audio.volume_boost", enh.audio.volume_boost, 1.0, 10.0)?;
        check_f32_range("audio.bass_boost_db", enh.audio.bass_boost_db, 0.0, 12.0)?;
        for band_db in enh.equalizer.bands_db {
            check_f32_range("equalizer.bands_db", band_db, -12.0, 12.0)?;
        }
        check_f32_range(
            "shaders.sharpen_amount",
            enh.shaders.sharpen_amount,
            0.0,
            1.0,
        )?;
        check_f32_range(
            "caption_border_size",
            self.player.caption_border_size,
            0.0,
            6.0,
        )?;
        check_range(
            "caption_pos_percent",
            i64::from(self.player.caption_pos_percent),
            0,
            100,
        )?;
        check_range(
            "subtitle_delay_ms",
            i64::from(self.player.subtitle_delay_ms),
            -10_000,
            10_000,
        )?;
        let sub = &self.player.subtitle_style;
        check_range("subtitle_style.font_size", i64::from(sub.font_size), 16, 96)?;
        check_range(
            "subtitle_style.text_opacity",
            i64::from(sub.text_opacity),
            20,
            100,
        )?;
        check_f32_range("subtitle_style.border_size", sub.border_size, 0.0, 8.0)?;
        check_range(
            "subtitle_style.border_opacity",
            i64::from(sub.border_opacity),
            0,
            100,
        )?;
        check_f32_range("subtitle_style.shadow_offset", sub.shadow_offset, 0.0, 8.0)?;
        check_range(
            "subtitle_style.shadow_opacity",
            i64::from(sub.shadow_opacity),
            0,
            100,
        )?;
        check_f32_range("subtitle_style.blur", sub.blur, 0.0, 10.0)?;
        check_range(
            "subtitle_style.background_opacity",
            i64::from(sub.background_opacity),
            0,
            100,
        )?;
        check_f32_range(
            "subtitle_style.letter_spacing",
            sub.letter_spacing,
            -2.0,
            10.0,
        )?;
        check_range(
            "subtitle_style.vertical_pos_percent",
            i64::from(sub.vertical_pos_percent),
            0,
            100,
        )?;
        check_range(
            "subtitle_style.secondary_pos_percent",
            i64::from(sub.secondary_pos_percent),
            0,
            100,
        )?;
        check_range(
            "subtitle_style.secondary_delay_ms",
            i64::from(sub.secondary_delay_ms),
            -10_000,
            10_000,
        )?;
        check_range("subtitle_style.margin_x", i64::from(sub.margin_x), 0, 150)?;
        check_range("subtitle_style.margin_y", i64::from(sub.margin_y), 0, 150)?;
        check_range(
            "wheel.volume_step_percent",
            i64::from(enh.wheel.volume_step_percent),
            1,
            50,
        )?;
        check_f32_range("wheel.speed_step", enh.wheel.speed_step, 0.01, 1.0)?;
        check_f32_range(
            "cinema.backdrop_opacity",
            enh.cinema.backdrop_opacity,
            0.0,
            0.95,
        )?;
        check_range(
            "screenshot_quality",
            i64::from(self.player.screenshot_quality),
            0,
            100,
        )?;
        check_range(
            "audio_delay_ms",
            i64::from(self.player.audio_delay_ms),
            -5000,
            5000,
        )?;
        check_range(
            "caption_font_scale_percent",
            i64::from(self.player.caption_font_scale_percent),
            50,
            300,
        )?;
        check_range(
            "caption_background_opacity",
            i64::from(self.player.caption_background_opacity),
            0,
            100,
        )?;
        check_range(
            "rss_poll_concurrency",
            i64::from(self.subscriptions.rss_poll_concurrency),
            1,
            32,
        )?;
        check_range(
            "watched_completion_percent",
            i64::from(self.privacy.watched_completion_percent),
            1,
            100,
        )?;
        check_range(
            "max_concurrent_downloads",
            i64::from(self.downloads.max_concurrent_downloads),
            1,
            16,
        )?;
        check_range("proxy_port", i64::from(self.proxy.port), 1, 65535)?;
        Ok(())
    }

    /// Serializes `self` to TOML while omitting every key whose value matches [`Self::default`].
    ///
    /// Parental passphrase hashes and proxy passwords are NEVER emitted.
    ///
    /// # Errors
    /// Returns [`SettingsError::Serialize`] if TOML conversion fails.
    pub fn to_toml_omit_defaults(&self) -> Result<String, SettingsError> {
        // Both `parental.passphrase_hash` and `proxy.password` carry `#[serde(skip_serializing)]`,
        // so serializing `self` directly emits zero secrets without cloning the whole struct.
        let current =
            toml::Value::try_from(self).map_err(|err| SettingsError::Serialize(err.to_string()))?;
        static DEFAULT_TOML: OnceLock<Option<toml::Value>> = OnceLock::new();
        let cached = DEFAULT_TOML.get_or_init(|| toml::Value::try_from(Self::default()).ok());
        let owned_fallback;
        let defaults = match cached {
            Some(val) => val,
            None => {
                owned_fallback = toml::Value::try_from(Self::default())
                    .map_err(|err| SettingsError::Serialize(err.to_string()))?;
                &owned_fallback
            }
        };

        let pruned = prune_default_values(&current, defaults);
        match pruned {
            Some(toml::Value::Table(table)) if table.is_empty() => Ok(String::new()),
            Some(value) => toml::to_string_pretty(&value)
                .map_err(|err| SettingsError::Serialize(err.to_string())),
            None => Ok(String::new()),
        }
    }

    /// Exports redacted portable settings as omit-defaults TOML, strictly removing parental
    /// passphrase hashes, proxy passwords, and machine-local paths/geometry.
    ///
    /// # Errors
    /// Returns [`SettingsError::Serialize`] if TOML conversion fails.
    pub fn export_redacted_toml(&self) -> Result<String, SettingsError> {
        self.redacted_for_export().to_toml_omit_defaults()
    }

    /// Parses [`AppSettings`] from TOML, filling any omitted fields from [`Self::default`] and
    /// stripping any accidentally imported secret keys.
    ///
    /// # Errors
    /// Returns [`SettingsError::Deserialize`] or [`SettingsError::Validation`].
    pub fn from_toml_str(raw: &str) -> Result<Self, SettingsError> {
        let mut parsed: Self = if raw.trim().is_empty() {
            Self::default()
        } else {
            toml::from_str(raw).map_err(|err| SettingsError::Deserialize(err.to_string()))?
        };
        // Never accept plaintext/foreign passphrase hashes via imported TOML text.
        parsed.parental.passphrase_hash = None;
        parsed.validate()?;
        Ok(parsed)
    }

    /// Loads `settings.toml` from `path`, returning [`Self::default`] if the file does not exist.
    ///
    /// # Errors
    /// Returns [`SettingsError`] on I/O, TOML parse, or validation failure.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, SettingsError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        Self::from_toml_str(&text)
    }

    /// Saves `self` atomically to `path` using omit-defaults TOML serialization.
    ///
    /// # Errors
    /// Returns [`SettingsError`] on validation, serialization, or filesystem write failure.
    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), SettingsError> {
        self.validate()?;
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let body = self.to_toml_omit_defaults()?;
        let tmp_path = path.with_extension("toml.tmp");
        fs::write(&tmp_path, body)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    /// Counts all leaf configuration keys across the full schema (including optional keys).
    #[must_use]
    pub fn total_leaf_setting_count() -> usize {
        let mut populated = Self::default();
        populated.appearance.tab_outline_color_hex = Some("#3B82F6".to_owned());
        populated.appearance.accent_color_hex = Some("#2563EB".to_owned());
        populated.appearance.secondary_accent_hex = Some("#10B981".to_owned());
        populated.player.external_player_path = Some("mpv".to_owned());
        populated.player.audio_output_device = Some("default".to_owned());
        populated.player.default_audio_language = Some("en".to_owned());
        populated.player.default_caption_language = Some("en".to_owned());
        populated.player.screenshot_folder_path = Some("shots".to_owned());
        populated.distraction.min_duration_secs = Some(30);
        populated.distraction.max_duration_secs = Some(3600);
        populated.proxy.username = Some("user".to_owned());
        populated.proxy.custom_ca_cert_path = Some("ca.pem".to_owned());
        populated.privacy.auto_prune_history_after_days = Some(90);
        populated.downloads.default_output_dir = Some("downloads".to_owned());
        populated.window.last_width = Some(1280);
        populated.window.last_height = Some(720);
        populated.window.last_x = Some(0);
        populated.window.last_y = Some(0);
        populated.custom_proxy_instance_url = Some("https://proxy.example".to_owned());
        populated.piped_instance_url = Some("https://piped.example".to_owned());
        populated.sync.folder_path = Some("sync".to_owned());
        populated.sync.webdav_url = Some("https://dav.example".to_owned());
        populated.sync.webdav_username = Some("user".to_owned());
        populated.sync.lan_peer = Some("192.168.1.5:48221".to_owned());
        match toml::Value::try_from(populated) {
            Ok(val) => count_toml_leaves(&val),
            Err(_) => 0,
        }
    }
}

fn check_range(field: &'static str, value: i64, min: i64, max: i64) -> Result<(), ValidationError> {
    if !(min..=max).contains(&value) {
        return Err(ValidationError::OutOfRange {
            field,
            value,
            min,
            max,
        });
    }
    Ok(())
}

fn check_f32_range(
    field: &'static str,
    value: f32,
    min: f32,
    max: f32,
) -> Result<(), ValidationError> {
    if !(min..=max).contains(&value) {
        return Err(ValidationError::OutOfRange {
            field,
            value: (value * 100.0) as i64,
            min: (min * 100.0) as i64,
            max: (max * 100.0) as i64,
        });
    }
    Ok(())
}

fn prune_default_values(current: &toml::Value, default: &toml::Value) -> Option<toml::Value> {
    if current == default {
        return None;
    }
    match (current, default) {
        (toml::Value::Table(cur_map), toml::Value::Table(def_map)) => {
            let mut out = toml::map::Map::new();
            for (k, v) in cur_map {
                match def_map.get(k) {
                    Some(dv) => {
                        if let Some(pruned) = prune_default_values(v, dv) {
                            out.insert(k.clone(), pruned);
                        }
                    }
                    None => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(toml::Value::Table(out))
            }
        }
        _ => Some(current.clone()),
    }
}

fn count_toml_leaves(value: &toml::Value) -> usize {
    match value {
        toml::Value::Table(map) if !map.is_empty() => map.values().map(count_toml_leaves).sum(),
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::{KeyCode, Modifiers};

    #[test]
    fn schema_covers_over_130_settings() {
        let count = AppSettings::total_leaf_setting_count();
        assert!(
            count >= 130,
            "expected at least 130 persisted settings, found {count}"
        );
    }

    #[test]
    fn omit_defaults_toml_is_empty_for_defaults_and_minimal_for_overrides() {
        let default_toml = AppSettings::default()
            .to_toml_omit_defaults()
            .expect("serialize default");
        assert!(default_toml.trim().is_empty(), "got: {default_toml}");

        let mut custom = AppSettings::default();
        custom.appearance.app_icon = AppIconStyle::TitaniumJade;
        custom.player.loudness_normalization = true;
        custom.distraction.hide_shorts = true;
        custom.shortcuts.custom_bindings.insert(
            ShortcutAction::OpenCommandPalette,
            KeyChord::new(KeyCode::P, Modifiers::CTRL),
        );

        let toml_text = custom.to_toml_omit_defaults().expect("serialize custom");
        assert!(toml_text.contains("titanium-jade"));
        assert!(toml_text.contains("loudness_normalization = true"));
        assert!(toml_text.contains("hide_shorts = true"));
        assert!(toml_text.contains("Ctrl+P"));
        assert!(
            !toml_text.contains("cinema-dark"),
            "unchanged defaults must be omitted: {toml_text}"
        );

        let restored = AppSettings::from_toml_str(&toml_text).expect("parse custom");
        assert_eq!(restored, custom);
    }

    #[test]
    fn parental_passphrase_and_proxy_password_are_never_exported() {
        let mut settings = AppSettings::default();
        settings.parental.family_friendly_only = true;
        settings.parental.passphrase_hash =
            Some("$argon2id$v=19$m=19456,t=2,p=1$secret_salt$secret_digest".to_owned());
        settings.proxy.enabled = true;
        settings.proxy.password = Some("super-secret-proxy-pass".to_owned());
        settings.downloads.default_output_dir = Some("/local/machine/downloads".to_owned());
        settings.window.last_width = Some(1920);

        let local_toml = settings.to_toml_omit_defaults().expect("local toml");
        assert!(!local_toml.contains("argon2id"));
        assert!(!local_toml.contains("secret_digest"));
        assert!(!local_toml.contains("super-secret-proxy-pass"));

        let exported = settings.export_redacted_toml().expect("export toml");
        assert!(!exported.contains("argon2id"));
        assert!(!exported.contains("super-secret-proxy-pass"));
        assert!(!exported.contains("default_output_dir"));
        assert!(!exported.contains("last_width"));
        assert!(exported.contains("family_friendly_only = true"));
    }

    #[test]
    fn settings_file_round_trip_and_validation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("settings.toml");

        // Missing file loads cleanly as defaults.
        assert_eq!(
            AppSettings::load_from_path(&path).expect("missing loads default"),
            AppSettings::default()
        );

        let mut custom = AppSettings::default();
        custom.appearance.ui_scale_percent = 125;
        custom.privacy.resume_threshold_secs = 12;
        custom.save_to_path(&path).expect("save settings");

        let loaded = AppSettings::load_from_path(&path).expect("reload settings");
        assert_eq!(loaded, custom);

        custom.appearance.icon_size_px = 4;
        assert!(custom.validate().is_err());
    }

    #[test]
    fn player_enhancement_settings_defaults_validation_and_omit_defaults_round_trip() {
        let mut settings = AppSettings::default();
        assert_eq!(settings.player.max_playback_rate, 16.0);
        assert_eq!(
            settings.player.enhancements.shorts_behavior,
            ShortsBehavior::RedirectToWatchPlayer
        );
        assert!(settings.player.enhancements.audio.compressor_limiter);
        assert!(settings.player.enhancements.scroll_mini_player.enabled);
        assert_eq!(VideoRotation::Deg0.next_clockwise().degrees(), 90);
        assert_eq!(MiniPlayerSize::Medium.dimensions_px(), (420, 236));

        // 16x speed and full enhancement suite customize cleanly and round-trip omit-defaults TOML.
        settings.player.default_playback_rate = 16.0;
        settings.player.enhancements.filters = VideoFilterPreset::CinemaContrast.to_settings();
        settings.player.enhancements.transform = VideoTransformSettings {
            flip_horizontal: true,
            flip_vertical: true,
            rotation: VideoRotation::Deg90,
        };
        settings.player.enhancements.audio.boost_enabled = true;
        settings.player.enhancements.audio.volume_boost = 4.5;
        settings.player.enhancements.audio.bass_boost_db = 6.0;
        settings.player.enhancements.cinema.enabled = true;
        settings.player.enhancements.cinema.backdrop_opacity = 0.88;
        settings.player.enhancements.preferred_codec = VideoCodecPreference::Av1;
        settings.player.enhancements.disable_high_framerate = true;
        settings.player.enhancements.autoplay_policy = AutoplayPolicy::PauseInBackgroundTabs;
        settings.player.enhancements.scroll_mini_player.corner = MiniPlayerCorner::TopLeft;
        settings.player.enhancements.scroll_mini_player.size = MiniPlayerSize::Large;

        assert!(settings.validate().is_ok());
        let toml_text = settings.to_toml_omit_defaults().expect("serialize");
        assert!(toml_text.contains("cinema-contrast"));
        assert!(toml_text.contains("volume_boost = 4.5"));
        assert!(toml_text.contains("pause-in-background-tabs"));
        let restored = AppSettings::from_toml_str(&toml_text).expect("parse");
        assert_eq!(restored, settings);

        // Out-of-range boost (> 10.0) and dimming opacity (> 0.95) are rejected.
        let mut bad_boost = settings.clone();
        bad_boost.player.enhancements.audio.volume_boost = 12.0;
        assert!(bad_boost.validate().is_err());

        let mut bad_opacity = settings.clone();
        bad_opacity.player.enhancements.cinema.backdrop_opacity = 0.99;
        assert!(bad_opacity.validate().is_err());

        let mut bad_speed = settings;
        bad_speed.player.default_playback_rate = 16.5;
        assert!(bad_speed.validate().is_err());
    }

    #[test]
    fn legacy_composited_shaka_engine_migrates_seamlessly_to_libmpv() {
        let legacy_toml = "[player]\nengine = \"composited-shaka\"\n";
        let loaded = AppSettings::from_toml_str(legacy_toml).expect("legacy engine migrates");
        assert_eq!(loaded.player.engine, PlayerEngineKind::Libmpv);
    }

    #[test]
    fn proxy_protocol_custom_palette_and_sync_settings_round_trip_and_redact_local_path() {
        let mut settings = AppSettings {
            proxy_instance_protocol: ProxyInstanceProtocol::Piped,
            piped_instance_url: Some("https://pipedapi.example".to_owned()),
            proxy_fallback_instances: vec!["https://fallback.example".to_owned()],
            sync: SyncSettings {
                transport: SyncTransportKind::LocalFolder,
                folder_path: Some("/machine/local/sync".to_owned()),
                webdav_url: Some("https://dav.example/ecclesia".to_owned()),
                webdav_username: Some("alice".to_owned()),
                lan_peer: Some("192.168.1.25:48221".to_owned()),
                device_name: "workstation".to_owned(),
            },
            ..AppSettings::default()
        };
        settings
            .appearance
            .set_custom_palette_override(CustomThemePaletteOverride {
                accent_hex: Some("#2563EB".to_owned()),
                secondary_hex: Some("#10B981".to_owned()),
            });
        assert!(!settings.appearance.custom_palette_override().is_empty());

        let local_toml = settings.to_toml_omit_defaults().expect("local toml");
        assert!(local_toml.contains("proxy_instance_protocol = \"piped\""));
        assert!(local_toml.contains("piped_instance_url = \"https://pipedapi.example\""));
        assert!(local_toml.contains("folder_path = \"/machine/local/sync\""));
        let restored = AppSettings::from_toml_str(&local_toml).expect("restore");
        assert_eq!(restored, settings);

        // Portable export MUST scrub machine-local `sync.folder_path` while keeping portable fields.
        let exported = settings.export_redacted_toml().expect("export");
        assert!(!exported.contains("/machine/local/sync"));
        assert!(!exported.contains("folder_path"));
        assert!(exported.contains("webdav_url = \"https://dav.example/ecclesia\""));
        assert!(exported.contains("accent_color_hex = \"#2563EB\""));
    }

    #[test]
    fn ui_layout_style_and_enhancement_bar_controls_round_trip_and_omit_defaults() {
        let defaults = AppSettings::default();
        assert_eq!(
            defaults.appearance.ui_layout_style,
            UiLayoutStyle::CinemaModern
        );
        assert_eq!(UiLayoutStyle::ALL.len(), 2);
        assert_eq!(UiLayoutStyle::CinemaModern.display_name(), "Cinema Modern");
        assert_eq!(
            UiLayoutStyle::ClassicDesktop.display_name(),
            "Classic Desktop"
        );
        assert!(!UiLayoutStyle::CinemaModern.description().is_empty());
        assert!(!UiLayoutStyle::ClassicDesktop.description().is_empty());
        assert_eq!(
            defaults.player.enhancements.control_bar_placement,
            ControlBarPlacement::InsidePlayer
        );
        assert!(defaults.player.enhancements.center_control_bar_expanded);
        assert!(!defaults.player.enhancements.hud_auto_hide);
        assert!(defaults.player.enhancements.visible_controls.loop_video);
        assert!(defaults.player.enhancements.visible_controls.screenshot);
        assert!(!defaults.player.enhancements.visible_controls.settings);

        let default_toml = defaults
            .to_toml_omit_defaults()
            .expect("serialize defaults");
        assert!(default_toml.trim().is_empty(), "got: {default_toml}");

        let custom = AppSettings {
            appearance: AppearanceSettings {
                ui_layout_style: UiLayoutStyle::ClassicDesktop,
                ..AppearanceSettings::default()
            },
            player: PlayerSettings {
                enhancements: PlayerEnhancementSettings {
                    control_bar_placement: ControlBarPlacement::BelowPlayer,
                    center_control_bar_expanded: false,
                    hud_auto_hide: true,
                    visible_controls: EnhancementBarControls {
                        stop_playback: true,
                        flip_horizontal: true,
                        shortcuts: true,
                        cinema_mode: false,
                        settings: true,
                        ..EnhancementBarControls::default()
                    },
                    ..PlayerEnhancementSettings::default()
                },
                ..PlayerSettings::default()
            },
            ..AppSettings::default()
        };

        let toml_text = custom.to_toml_omit_defaults().expect("serialize custom");
        assert!(toml_text.contains("ui_layout_style = \"classic-desktop\""));
        assert!(toml_text.contains("control_bar_placement = \"below-player\""));
        assert!(toml_text.contains("center_control_bar_expanded = false"));
        assert!(toml_text.contains("hud_auto_hide = true"));
        assert!(toml_text.contains("stop_playback = true"));
        assert!(toml_text.contains("flip_horizontal = true"));
        assert!(toml_text.contains("shortcuts = true"));
        assert!(toml_text.contains("cinema_mode = false"));
        assert!(toml_text.contains("settings = true"));
        assert!(
            !toml_text.contains("loop_video"),
            "unchanged visible_controls defaults must be omitted: {toml_text}"
        );
        assert!(
            !toml_text.contains("screenshot = true"),
            "unchanged visible_controls defaults must be omitted: {toml_text}"
        );

        let restored = AppSettings::from_toml_str(&toml_text).expect("restore custom");
        assert_eq!(restored, custom);
    }
}
