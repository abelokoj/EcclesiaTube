//! Appearance, theme, window-frame, tab-bar, and brand application icon domain types.

use serde::{Deserialize, Serialize};

/// Total number of approved v4 selectable application icons.
pub const ICON_VARIANT_COUNT: usize = 6;

/// Selectable v4 application icon variants embedded as Windows `RT_GROUP_ICON 1..=6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppIconStyle {
    /// Default icon (`RT_GROUP_ICON 1`): Aluminum Sapphire.
    #[default]
    AluminumSapphire,
    /// `RT_GROUP_ICON 2`: Satin Gold Onyx.
    SatinGoldOnyx,
    /// `RT_GROUP_ICON 3`: Silver Ruby Pearl.
    SilverRubyPearl,
    /// `RT_GROUP_ICON 4`: Titanium Jade.
    TitaniumJade,
    /// `RT_GROUP_ICON 5`: Aluminum Amethyst.
    AluminumAmethyst,
    /// `RT_GROUP_ICON 6`: Studio Cinema (frameless display, no stand).
    StudioCinema,
}

impl AppIconStyle {
    /// All 6 selectable v4 application icons in Settings display order.
    pub const ALL: [Self; ICON_VARIANT_COUNT] = [
        Self::AluminumSapphire,
        Self::SatinGoldOnyx,
        Self::SilverRubyPearl,
        Self::TitaniumJade,
        Self::AluminumAmethyst,
        Self::StudioCinema,
    ];

    /// Zero-based index into [`Self::ALL`] (`0..6`).
    #[must_use]
    pub const fn slot_index(self) -> usize {
        match self {
            Self::AluminumSapphire => 0,
            Self::SatinGoldOnyx => 1,
            Self::SilverRubyPearl => 2,
            Self::TitaniumJade => 3,
            Self::AluminumAmethyst => 4,
            Self::StudioCinema => 5,
        }
    }

    /// Stable two-digit slot identifier (`"01"` through `"06"`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::AluminumSapphire => "01",
            Self::SatinGoldOnyx => "02",
            Self::SilverRubyPearl => "03",
            Self::TitaniumJade => "04",
            Self::AluminumAmethyst => "05",
            Self::StudioCinema => "06",
        }
    }

    /// Stable asset file stem matching `platforms/windows/app_icons/<stem>.ico` and preview PNGs.
    #[must_use]
    pub const fn file_stem(self) -> &'static str {
        match self {
            Self::AluminumSapphire => "app-icon-01-aluminum-sapphire",
            Self::SatinGoldOnyx => "app-icon-02-satin-gold-onyx",
            Self::SilverRubyPearl => "app-icon-03-silver-ruby-pearl",
            Self::TitaniumJade => "app-icon-04-titanium-jade",
            Self::AluminumAmethyst => "app-icon-05-aluminum-amethyst",
            Self::StudioCinema => "app-icon-06-studio-cinema",
        }
    }

    /// Full human-readable display name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AluminumSapphire => "Aluminum Sapphire (Default)",
            Self::SatinGoldOnyx => "Satin Gold Onyx",
            Self::SilverRubyPearl => "Silver Ruby Pearl",
            Self::TitaniumJade => "Titanium Jade",
            Self::AluminumAmethyst => "Aluminum Amethyst",
            Self::StudioCinema => "Studio Cinema",
        }
    }

    /// Concise picker tile label.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::AluminumSapphire => "Sapphire",
            Self::SatinGoldOnyx => "Gold Onyx",
            Self::SilverRubyPearl => "Ruby Pearl",
            Self::TitaniumJade => "Jade",
            Self::AluminumAmethyst => "Amethyst",
            Self::StudioCinema => "Cinema",
        }
    }

    /// Embedded Windows PE `RT_GROUP_ICON` ordinal (`1..=6`), synchronized with `crates/app/build.rs`.
    #[must_use]
    pub const fn resource_id(self) -> u16 {
        (self.slot_index() as u16) + 1
    }

    /// Decodes a Windows PE `RT_GROUP_ICON` ordinal (`1..=6`) back to an [`AppIconStyle`].
    #[must_use]
    pub const fn from_resource_id(res_id: u16) -> Option<Self> {
        match res_id {
            1 => Some(Self::AluminumSapphire),
            2 => Some(Self::SatinGoldOnyx),
            3 => Some(Self::SilverRubyPearl),
            4 => Some(Self::TitaniumJade),
            5 => Some(Self::AluminumAmethyst),
            6 => Some(Self::StudioCinema),
            _ => None,
        }
    }

    /// Windows shell shortcut icon index (`0` for default resource 1, negative ordinal otherwise).
    #[must_use]
    pub const fn shortcut_icon_index(self) -> i32 {
        let id = self.resource_id();
        if id == 1 { 0 } else { -(id as i32) }
    }
}

/// System or explicit light/dark color-scheme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    /// Follow the operating system appearance preference.
    #[default]
    System,
    /// Force light polarity.
    Light,
    /// Force dark polarity.
    Dark,
}

/// Curated OKLCH theme families shipped in `app/themes/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeFamily {
    /// Clean neutral daylight workspace (`studio-light.toml`).
    StudioLight,
    /// Deep calibrated cinema dark workspace (`cinema-dark.toml`).
    #[default]
    CinemaDark,
    /// Whisper-quiet pure-white paper workspace with sunken sidebar and hairline borders (`quiet-light.toml`).
    QuietLight,
    /// Whisper-quiet charcoal dark workspace with stepped surfaces and hairline borders (`quiet-dark.toml`).
    QuietDark,
    /// True zero-emission `#000000` OLED dark workspace (`oled-black.toml`).
    OledBlack,
    /// Warm low-glare reading paper workspace (`warm-paper.toml`).
    WarmPaper,
    /// Cool slate nocturnal workspace (`midnight-slate.toml`).
    MidnightSlate,
    /// High-contrast light accessibility theme (`high-contrast-light.toml`).
    HighContrastLight,
    /// High-contrast dark accessibility theme (`high-contrast-dark.toml`).
    HighContrastDark,
}

/// All 7 selectable title-bar tab strip presentation styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabBarStyle {
    /// Rounded pill capsules (default).
    #[default]
    Capsules,
    /// Elevated connected active tab card.
    Elevated,
    /// Smoothly curved fluid active tab silhouette.
    Fluid,
    /// Crisp top/left/right hairline outline with compact `3.2 px` top clearance.
    Outlined,
    /// Indigo-accented track bar with luminous active tab.
    IndigoTrack,
    /// Detached floating light tab pills.
    FloatingLight,
    /// Detached floating dark tab pills.
    FloatingDark,
}

/// Window caption glyph geometry for the top-right `[v][-][[]][x]` controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionGeometry {
    /// Default `24x21 DIP` mitered precision geometry.
    #[default]
    PrecisionMiter,
    /// Heavier stroke precision geometry.
    BoldPrecision,
    /// Tactile keycap geometry.
    AtelierKeycap,
}

/// Optional bounding-box frame around top-right window caption buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionBoxStyle {
    /// Borderless native caption look (default).
    #[default]
    NoBoxes,
    /// Compact `24x21 DIP` rounded keycap outlines.
    CompactBoxed,
    /// Wider boxed caption segments.
    WideBoxed,
}

/// Color policy for the Minimize (Yellow), Maximize/Restore (Light Green), and Close (Crimson) buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionColorPolicy {
    /// Native neutral buttons with only Close turning crimson on hover (default).
    #[default]
    CloseHoverOnly,
    /// Yellow/Light-Green/Crimson solid fill revealed on hover.
    ColorOnHover,
    /// Yellow/Light-Green/Crimson solid fill always visible.
    AlwaysOn,
    /// Colored keycap outline strokes with dark/light adaptive contrast.
    LuminousOutlined,
    /// Pure colored glyph linework with no background fill.
    PureLinework,
    /// Soft translucent frosted tint per button role.
    FrostedTinted,
}

/// Reactive tint mode for monochrome SVG interface icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IconColorMode {
    /// Neutral monochrome inheriting theme foreground and muted tokens (default).
    #[default]
    Monochrome,
    /// Curated 8-tone Day/Night calibrated jewel tinting across UI icon groups.
    LuminousColors,
}

/// Interface spacing density preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutDensity {
    /// Tighter desktop grid and list spacing for power users.
    Compact,
    /// Balanced default spacing.
    #[default]
    Comfortable,
    /// Extra breathing room for large monitors.
    Spacious,
}

/// Top-level interface layout style selectable across Watch, Browse, Channel, Library, and Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiLayoutStyle {
    /// Refined borderless cinema-first layout with soft pills and floating card studio settings (default).
    #[default]
    CinemaModern,
    /// Classic structured desktop shell layout with bordered cards and traditional Watch framing.
    ClassicDesktop,
}

impl UiLayoutStyle {
    /// All selectable interface layout styles in Settings display order.
    pub const ALL: [Self; 2] = [Self::CinemaModern, Self::ClassicDesktop];

    /// Human-readable display label for settings pickers and quick-switch toggles.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::CinemaModern => "Cinema Modern",
            Self::ClassicDesktop => "Classic Desktop",
        }
    }

    /// Concise description summarizing each interface layout style.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::CinemaModern => {
                "Airy borderless cinema layout with pill actions and floating card studio settings."
            }
            Self::ClassicDesktop => {
                "Structured desktop shell layout with bordered cards and classic Watch framing."
            }
        }
    }
}

/// Presentation layout for subscribed channels inside the left navigation sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidebarChannelsLayout {
    /// Vertical rows showing each channel's circular avatar beside its name, with hover tooltip.
    #[default]
    List,
    /// Multi-column grid of larger circular channel avatars with hover name tooltips.
    Grid,
}
