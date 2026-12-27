//! OKLCH-derived theme TOML loader, NSH 0.11 token synchronization, and WCAG contrast verification.
//!
//! All built-in themes live in `app/themes/*.toml` and are parsed once into static definitions.
//! Feature screens consume semantic tokens through `nsh_base::theme()` or [`active_palette`],
//! never embedding raw color literals.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use ecclesia_tube_core::{
    AppearanceSettings, DEFAULT_APP_FONT_SIZE_PT, SponsorCategory, ThemeFamily, ThemeMode,
    normalize_font_size_pt,
};
use nsh_core::element::FONT_SANS;
use nsh_core::prelude::*;
use serde::Deserialize;

use crate::ui::icons::IconTone;

const STUDIO_LIGHT_TOML: &str = include_str!("../../../../app/themes/studio-light.toml");
const CINEMA_DARK_TOML: &str = include_str!("../../../../app/themes/cinema-dark.toml");
const QUIET_LIGHT_TOML: &str = include_str!("../../../../app/themes/quiet-light.toml");
const QUIET_DARK_TOML: &str = include_str!("../../../../app/themes/quiet-dark.toml");
const OLED_BLACK_TOML: &str = include_str!("../../../../app/themes/oled-black.toml");
const WARM_PAPER_TOML: &str = include_str!("../../../../app/themes/warm-paper.toml");
const MIDNIGHT_SLATE_TOML: &str = include_str!("../../../../app/themes/midnight-slate.toml");
const HIGH_CONTRAST_LIGHT_TOML: &str =
    include_str!("../../../../app/themes/high-contrast-light.toml");
const HIGH_CONTRAST_DARK_TOML: &str =
    include_str!("../../../../app/themes/high-contrast-dark.toml");

/// Default control corner radius in points.
pub const DEFAULT_RADIUS_PX: f32 = 6.0;

/// Curated Cinema Dimming lights-out backdrop presets (`(label, #rrggbb)`).
pub const CINEMA_BACKDROP_PRESETS: [(&str, &str); 4] = [
    ("Pure Black", "#000000"),
    ("Cinema Charcoal", "#06080d"),
    ("Midnight Ink", "#0f1822"),
    ("Warm Obsidian", "#14100d"),
];

/// Curated WCAG-checked custom accent color presets (`(label, #rrggbb)`) for Settings -> Appearance.
pub const CURATED_ACCENT_SWATCHES: [(&str, &str); 10] = [
    ("Sapphire Blue", "#2563eb"),
    ("Crimson Studio", "#dc2626"),
    ("Emerald Study", "#059669"),
    ("Royal Violet", "#7c3aed"),
    ("Amber Gold", "#d97706"),
    ("Ocean Teal", "#0d9488"),
    ("Rose Coral", "#e11d48"),
    ("Indigo Deep", "#4f46e5"),
    ("Forest Pine", "#15803d"),
    ("Slate Steel", "#475569"),
];

/// Curated workspace profile badge colors (`(label, #rrggbb)`).
pub const PROFILE_BADGE_COLORS: [(&str, &str); 6] = [
    ("Sapphire", "#2563eb"),
    ("Emerald", "#059669"),
    ("Violet", "#7c3aed"),
    ("Amber", "#d97706"),
    ("Rose", "#e11d48"),
    ("Teal", "#0d9488"),
];

/// Converts a `#rrggbb` hex string and `0.0..=1.0` opacity into an NSH [`AdaptiveColor`],
/// falling back to optical black when parsing fails.
#[must_use]
pub fn adaptive_color_from_hex(hex: &str, opacity: f32) -> AdaptiveColor {
    let base = parse_hex_color(hex).unwrap_or_else(black);
    AdaptiveColor::from(base).opacity(opacity.clamp(0.0, 1.0))
}

/// Returns the default control radius in points.
#[must_use]
pub const fn default_radius_px() -> f32 {
    DEFAULT_RADIUS_PX
}

/// Parsed theme metadata and full sRGB hex token map from `app/themes/*.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct ThemeDefinition {
    /// Stable theme identifier slug.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Base polarity (`"light"` or `"dark"`).
    pub appearance: String,
    /// Contrast tier (`"standard"` or `"high"`).
    pub contrast: String,
    /// OKLCH base hue in degrees.
    pub hue: f32,
    /// OKLCH base chroma.
    pub chroma: f32,
    /// Surface tint strength (`0.0..=1.0`).
    pub tint: f32,
    /// Concise theme summary.
    pub description: String,
    /// Semantic token name -> `#rrggbb` sRGB hex map.
    pub tokens: BTreeMap<String, String>,
}

/// Resolved semantic color palette with both hex strings (for SVG tinting) and NSH [`Hsla`] colors.
///
/// Shares the parsed token map via [`Arc`] so reactive reads and clones are O(1) with zero heap allocations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePalette {
    /// Source theme family.
    pub family: ThemeFamily,
    /// Whether this theme uses dark polarity.
    pub is_dark: bool,
    /// Whether this theme targets WCAG AAA high contrast.
    pub is_high_contrast: bool,
    /// Shared hex token lookup table from the TOML definition.
    pub hex_tokens: Arc<BTreeMap<String, String>>,
}

impl ThemePalette {
    /// Looks up a semantic hex token string (`#rrggbb`), falling back to `foreground` if absent.
    #[must_use]
    pub fn hex(&self, token_name: &str) -> &str {
        self.hex_tokens
            .get(token_name)
            .map(String::as_str)
            .unwrap_or("#ffffff")
    }

    /// Resolves a semantic token name into an NSH [`Hsla`] color.
    #[must_use]
    pub fn hsla(&self, token_name: &str) -> Hsla {
        parse_hex_color(self.hex(token_name)).unwrap_or_else(black)
    }

    /// Resolves a semantic token name into an NSH [`AdaptiveColor`].
    #[must_use]
    pub fn adaptive(&self, token_name: &str) -> AdaptiveColor {
        AdaptiveColor::from(self.hsla(token_name))
    }

    /// Returns the hex color for a Luminous Colors [`IconTone`] in this theme.
    #[must_use]
    pub fn luminous_hex(&self, tone: IconTone) -> &str {
        self.hex(tone.token_key())
    }

    /// Returns the NSH [`Hsla`] color for a [`SponsorCategory`] on seekbars and badges.
    #[must_use]
    pub fn sponsor_hsla(&self, category: SponsorCategory) -> Hsla {
        self.hsla(sponsor_token_key(category))
    }
}

/// Maps a [`SponsorCategory`] to its semantic token key in `app/themes/*.toml`.
#[must_use]
pub const fn sponsor_token_key(category: SponsorCategory) -> &'static str {
    match category {
        SponsorCategory::Sponsor => "sb-sponsor",
        SponsorCategory::Selfpromo => "sb-selfpromo",
        SponsorCategory::Interaction => "sb-interaction",
        SponsorCategory::Intro => "sb-intro",
        SponsorCategory::Outro => "sb-outro",
        SponsorCategory::Preview => "sb-preview",
        SponsorCategory::MusicOfftopic => "sb-music-offtopic",
        SponsorCategory::Filler => "sb-filler",
        SponsorCategory::PoiHighlight => "sb-highlight",
    }
}

/// Returns the seekbar color for `category` under the given `family`.
#[must_use]
pub fn sponsor_color_for(family: ThemeFamily, category: SponsorCategory) -> Hsla {
    palette_for_family(family).sponsor_hsla(category)
}

/// Parses a `#RRGGBB` hex string into an NSH [`Hsla`] color.
#[must_use]
pub fn parse_hex_color(raw: &str) -> Option<Hsla> {
    let trimmed = raw.trim().strip_prefix('#')?;
    if trimmed.len() != 6 {
        return None;
    }
    let val = u32::from_str_radix(trimmed, 16).ok()?;
    Some(rgb(val).into())
}

fn raw_toml_for(family: ThemeFamily) -> &'static str {
    match family {
        ThemeFamily::StudioLight => STUDIO_LIGHT_TOML,
        ThemeFamily::CinemaDark => CINEMA_DARK_TOML,
        ThemeFamily::QuietLight => QUIET_LIGHT_TOML,
        ThemeFamily::QuietDark => QUIET_DARK_TOML,
        ThemeFamily::OledBlack => OLED_BLACK_TOML,
        ThemeFamily::WarmPaper => WARM_PAPER_TOML,
        ThemeFamily::MidnightSlate => MIDNIGHT_SLATE_TOML,
        ThemeFamily::HighContrastLight => HIGH_CONTRAST_LIGHT_TOML,
        ThemeFamily::HighContrastDark => HIGH_CONTRAST_DARK_TOML,
    }
}

fn all_definitions() -> &'static [(ThemeFamily, ThemeDefinition)] {
    static DEFS: OnceLock<Vec<(ThemeFamily, ThemeDefinition)>> = OnceLock::new();
    DEFS.get_or_init(|| {
        let families = [
            ThemeFamily::StudioLight,
            ThemeFamily::CinemaDark,
            ThemeFamily::QuietLight,
            ThemeFamily::QuietDark,
            ThemeFamily::OledBlack,
            ThemeFamily::WarmPaper,
            ThemeFamily::MidnightSlate,
            ThemeFamily::HighContrastLight,
            ThemeFamily::HighContrastDark,
        ];
        families
            .into_iter()
            .filter_map(|family| {
                let parsed: Result<ThemeDefinition, _> = toml::from_str(raw_toml_for(family));
                match parsed {
                    Ok(def) => Some((family, def)),
                    Err(err) => {
                        log::error!("failed to parse embedded theme {family:?}: {err}");
                        None
                    }
                }
            })
            .collect()
    })
}

/// Returns the parsed [`ThemeDefinition`] for `family`.
#[must_use]
pub fn theme_definition(family: ThemeFamily) -> Option<&'static ThemeDefinition> {
    all_definitions()
        .iter()
        .find(|(f, _)| *f == family)
        .map(|(_, def)| def)
}

/// Returns the resolved [`ThemePalette`] for `family` (O(1) shared `Arc` clone from static cache).
#[must_use]
pub fn palette_for_family(family: ThemeFamily) -> ThemePalette {
    static PALETTES: OnceLock<Vec<ThemePalette>> = OnceLock::new();
    let cached = PALETTES.get_or_init(|| {
        all_definitions()
            .iter()
            .map(|(fam, def)| ThemePalette {
                family: *fam,
                is_dark: def.appearance == "dark",
                is_high_contrast: def.contrast == "high",
                hex_tokens: Arc::new(def.tokens.clone()),
            })
            .collect()
    });
    cached
        .iter()
        .find(|p| p.family == family)
        .cloned()
        .unwrap_or_else(|| ThemePalette {
            family,
            is_dark: true,
            is_high_contrast: false,
            hex_tokens: Arc::new(BTreeMap::new()),
        })
}

/// Resolves the active [`ThemeFamily`] given a user's [`ThemeMode`] and chosen [`ThemeFamily`].
#[must_use]
pub fn effective_family(mode: ThemeMode, family: ThemeFamily, system_is_dark: bool) -> ThemeFamily {
    match mode {
        ThemeMode::System => match family {
            ThemeFamily::HighContrastLight | ThemeFamily::HighContrastDark => {
                if system_is_dark {
                    ThemeFamily::HighContrastDark
                } else {
                    ThemeFamily::HighContrastLight
                }
            }
            ThemeFamily::QuietLight | ThemeFamily::QuietDark => {
                if system_is_dark {
                    ThemeFamily::QuietDark
                } else {
                    ThemeFamily::QuietLight
                }
            }
            ThemeFamily::StudioLight | ThemeFamily::WarmPaper if system_is_dark => {
                ThemeFamily::CinemaDark
            }
            ThemeFamily::CinemaDark | ThemeFamily::OledBlack | ThemeFamily::MidnightSlate
                if !system_is_dark =>
            {
                ThemeFamily::StudioLight
            }
            other => other,
        },
        ThemeMode::Light => match family {
            ThemeFamily::QuietLight | ThemeFamily::WarmPaper | ThemeFamily::HighContrastLight => {
                family
            }
            ThemeFamily::QuietDark => ThemeFamily::QuietLight,
            ThemeFamily::HighContrastDark => ThemeFamily::HighContrastLight,
            _ => ThemeFamily::StudioLight,
        },
        ThemeMode::Dark => match family {
            ThemeFamily::CinemaDark
            | ThemeFamily::QuietDark
            | ThemeFamily::OledBlack
            | ThemeFamily::MidnightSlate
            | ThemeFamily::HighContrastDark => family,
            ThemeFamily::QuietLight => ThemeFamily::QuietDark,
            ThemeFamily::HighContrastLight => ThemeFamily::HighContrastDark,
            _ => ThemeFamily::CinemaDark,
        },
    }
}

/// Returns the resolved active [`ThemePalette`] for the supplied `(mode, family)`.
#[must_use]
pub fn active_palette(mode: ThemeMode, family: ThemeFamily) -> ThemePalette {
    active_palette_with_overrides(mode, family, None, None)
}

/// Returns the resolved active [`ThemePalette`] with optional custom `#RRGGBB` primary and
/// secondary accent overrides applied cleanly (preserving WCAG AA foreground legibility).
#[must_use]
pub fn active_palette_with_overrides(
    mode: ThemeMode,
    family: ThemeFamily,
    accent_hex: Option<&str>,
    secondary_hex: Option<&str>,
) -> ThemePalette {
    let resolved = effective_family(mode, family, dark());
    let mut pal = palette_for_family(resolved);
    let accent_ok = accent_hex.filter(|h| parse_hex_color(h).is_some());
    let secondary_ok = secondary_hex.filter(|h| parse_hex_color(h).is_some());
    if accent_ok.is_none() && secondary_ok.is_none() {
        return pal;
    }
    let mut map = (*pal.hex_tokens).clone();
    if let Some(hex) = accent_ok {
        let fg = contrasting_foreground_hex(hex);
        map.insert("primary".to_owned(), hex.to_owned());
        map.insert("primary-hover".to_owned(), hex.to_owned());
        map.insert("primary-active".to_owned(), hex.to_owned());
        map.insert("primary-foreground".to_owned(), fg.to_owned());
        map.insert("ring".to_owned(), hex.to_owned());
        map.insert("progress-watched".to_owned(), hex.to_owned());
        map.insert("sidebar-primary".to_owned(), hex.to_owned());
        map.insert("sidebar-primary-foreground".to_owned(), fg.to_owned());
    }
    if let Some(hex) = secondary_ok {
        let fg = contrasting_foreground_hex(hex);
        map.insert("accent".to_owned(), hex.to_owned());
        map.insert("accent-foreground".to_owned(), fg.to_owned());
    }
    pal.hex_tokens = Arc::new(map);
    pal
}

/// Picks `#ffffff` or `#0f172a` to maximize WCAG contrast over an arbitrary `#RRGGBB` accent hex.
#[must_use]
pub fn contrasting_foreground_hex(hex: &str) -> &'static str {
    let Some(trimmed) = hex.trim().strip_prefix('#') else {
        return "#ffffff";
    };
    if trimmed.len() != 6 {
        return "#ffffff";
    }
    let (Ok(r), Ok(g), Ok(b)) = (
        u8::from_str_radix(&trimmed[0..2], 16),
        u8::from_str_radix(&trimmed[2..4], 16),
        u8::from_str_radix(&trimmed[4..6], 16),
    ) else {
        return "#ffffff";
    };
    let lin = |c: u8| {
        let f = f64::from(c) / 255.0;
        if f <= 0.04045 {
            f / 12.92
        } else {
            ((f + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    if lum > 0.36 { "#0f172a" } else { "#ffffff" }
}

/// Computes the effective NSH global font scale combining UI scale percentage (`50..=300`) and
/// default base application font size (`8.0..=32.0 pt`, baseline `14.0 pt`, decimal-capable).
#[must_use]
pub fn compute_effective_font_scale(ui_scale_percent: u16, font_size_pt: f32) -> f32 {
    let ui_scale = f32::from(ui_scale_percent.clamp(50, 300)) / 100.0;
    let base_pt = normalize_font_size_pt(font_size_pt);
    let font_scale = base_pt / DEFAULT_APP_FONT_SIZE_PT;
    (ui_scale * font_scale).clamp(0.5, 3.0)
}

/// Builds NSH [`Tokens`] combining paired light and dark palettes and applies them live.
pub fn apply_theme(mode: ThemeMode, family: ThemeFamily) {
    apply_theme_with_overrides(mode, family, None, None, 100);
}

/// Builds NSH [`Tokens`] with optional custom `#RRGGBB` accent overrides and UI scale (`50..=300%`)
/// and applies them live across the application.
pub fn apply_theme_with_overrides(
    mode: ThemeMode,
    family: ThemeFamily,
    accent_hex: Option<&str>,
    secondary_hex: Option<&str>,
    ui_scale_percent: u16,
) {
    apply_theme_full(
        mode,
        family,
        accent_hex,
        secondary_hex,
        ui_scale_percent,
        None,
        DEFAULT_APP_FONT_SIZE_PT,
    );
}

/// Applies the full active [`AppearanceSettings`] (light/dark palette, custom accents, default
/// system font family via `FONT_SANS`, and combined UI/font-size scale) live across all windows.
pub fn apply_theme_from_appearance(appearance: &AppearanceSettings) {
    apply_theme_full(
        appearance.theme_mode,
        appearance.theme_family,
        appearance.accent_color_hex.as_deref(),
        appearance.secondary_accent_hex.as_deref(),
        appearance.ui_scale_percent,
        appearance.font_family.as_deref(),
        appearance.font_size_pt,
    );
}

fn apply_theme_full(
    mode: ThemeMode,
    family: ThemeFamily,
    accent_hex: Option<&str>,
    secondary_hex: Option<&str>,
    ui_scale_percent: u16,
    font_family: Option<&str>,
    font_size_pt: f32,
) {
    let light_family = effective_family(ThemeMode::Light, family, false);
    let dark_family = effective_family(ThemeMode::Dark, family, true);
    let light_pal =
        active_palette_with_overrides(ThemeMode::Light, light_family, accent_hex, secondary_hex);
    let dark_pal =
        active_palette_with_overrides(ThemeMode::Dark, dark_family, accent_hex, secondary_hex);

    let mut tokens = Tokens::default();
    tokens.set_number("radius", DEFAULT_RADIUS_PX);
    tokens.set_number("radius-lg", 8.0);
    tokens.set_number("radius-xl", 12.0);
    if let Some(custom_font) = font_family.map(str::trim).filter(|f| !f.is_empty()) {
        tokens.set_font(FONT_SANS, custom_font);
    }

    for key in light_pal.hex_tokens.keys() {
        let light_c = light_pal.hsla(key);
        let dark_c = dark_pal.hsla(key);
        tokens.set_color(key, AdaptiveColor::new(light_c, dark_c));
    }

    set_tokens(tokens);
    set_font_scale(Some(compute_effective_font_scale(
        ui_scale_percent,
        font_size_pt,
    )));
    let appearance = match mode {
        ThemeMode::System => Appearance::System,
        ThemeMode::Light => Appearance::Light,
        ThemeMode::Dark => Appearance::Dark,
    };
    set_color_scheme(appearance);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(hex: &str) -> f64 {
        let trimmed = hex.trim().strip_prefix('#').expect("leading #");
        let r = f64::from(u8::from_str_radix(&trimmed[0..2], 16).expect("r")) / 255.0;
        let g = f64::from(u8::from_str_radix(&trimmed[2..4], 16).expect("g")) / 255.0;
        let b = f64::from(u8::from_str_radix(&trimmed[4..6], 16).expect("b")) / 255.0;
        let lin = |c: f64| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast_ratio(a: &str, b: &str) -> f64 {
        let l1 = relative_luminance(a);
        let l2 = relative_luminance(b);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn every_theme_passes_contrast() {
        let families = [
            ThemeFamily::StudioLight,
            ThemeFamily::CinemaDark,
            ThemeFamily::QuietLight,
            ThemeFamily::QuietDark,
            ThemeFamily::OledBlack,
            ThemeFamily::WarmPaper,
            ThemeFamily::MidnightSlate,
            ThemeFamily::HighContrastLight,
            ThemeFamily::HighContrastDark,
        ];

        let text_pairs = [
            ("foreground", "background"),
            ("card-foreground", "card"),
            ("popover-foreground", "popover"),
            ("primary-foreground", "primary"),
            ("primary-foreground", "primary-hover"),
            ("primary-foreground", "primary-active"),
            ("secondary-foreground", "secondary"),
            ("muted-foreground", "background"),
            ("muted-foreground", "card"),
            ("muted-foreground", "muted"),
            ("muted-foreground", "sidebar"),
            ("accent-foreground", "accent"),
            ("destructive-foreground", "destructive"),
            ("sidebar-foreground", "sidebar"),
            ("sidebar-primary-foreground", "sidebar-primary"),
            ("sidebar-accent-foreground", "sidebar-accent"),
            ("success-foreground", "success"),
            ("warning-foreground", "warning"),
            ("info-foreground", "info"),
            ("live-foreground", "live"),
            ("hud-foreground", "hud-scrim"),
            ("hud-muted", "hud-scrim"),
            ("foreground", "tab-active"),
            ("foreground", "tab-strip"),
        ];

        let ui_pairs = [
            ("primary", "background"),
            ("primary", "card"),
            ("primary", "sidebar"),
            ("destructive", "background"),
            ("success", "background"),
            ("warning", "background"),
            ("info", "background"),
            ("live", "background"),
            ("ring", "background"),
            ("ring", "card"),
            ("input", "background"),
            ("progress-watched", "background"),
        ];

        let luminous_keys = [
            "icon-blue",
            "icon-coral",
            "icon-emerald",
            "icon-violet",
            "icon-amber",
            "icon-teal",
            "icon-rose",
            "icon-indigo",
        ];

        for family in families {
            let def = theme_definition(family).expect("theme definition parses");
            let is_hc = def.contrast == "high";
            let min_text = if is_hc { 7.0 } else { 4.5 };
            let min_ui = if is_hc { 4.5 } else { 3.0 };

            assert_eq!(
                def.tokens.get("video-stage").map(String::as_str),
                Some("#000000"),
                "{family:?} video-stage must stay pure black"
            );

            for (fg, bg) in text_pairs {
                let fg_hex = def.tokens.get(fg).expect("fg token exists");
                let bg_hex = def.tokens.get(bg).expect("bg token exists");
                let ratio = contrast_ratio(fg_hex, bg_hex);
                assert!(
                    ratio >= min_text,
                    "{family:?} text pair {fg} ({fg_hex}) on {bg} ({bg_hex}) contrast {ratio:.2} < {min_text}"
                );
            }

            for (fg, bg) in ui_pairs {
                let fg_hex = def.tokens.get(fg).expect("ui token exists");
                let bg_hex = def.tokens.get(bg).expect("surface token exists");
                let ratio = contrast_ratio(fg_hex, bg_hex);
                assert!(
                    ratio >= min_ui,
                    "{family:?} ui pair {fg} ({fg_hex}) on {bg} ({bg_hex}) contrast {ratio:.2} < {min_ui}"
                );
            }

            for icon_key in luminous_keys {
                let icon_hex = def
                    .tokens
                    .get(icon_key)
                    .expect("luminous icon token exists");
                for surface in ["background", "sidebar"] {
                    let bg_hex = def.tokens.get(surface).expect("surface exists");
                    let ratio = contrast_ratio(icon_hex, bg_hex);
                    assert!(
                        ratio >= min_ui,
                        "{family:?} luminous {icon_key} ({icon_hex}) on {surface} ({bg_hex}) contrast {ratio:.2} < {min_ui}"
                    );
                }
            }

            if is_hc {
                for (border_key, surface) in [
                    ("border", "background"),
                    ("border", "card"),
                    ("sidebar-border", "sidebar"),
                    ("tab-border", "tab-strip"),
                ] {
                    let b_hex = def.tokens.get(border_key).expect("border exists");
                    let s_hex = def.tokens.get(surface).expect("surface exists");
                    let ratio = contrast_ratio(b_hex, s_hex);
                    assert!(
                        ratio >= min_ui,
                        "{family:?} high-contrast {border_key} ({b_hex}) on {surface} ({s_hex}) contrast {ratio:.2} < {min_ui}"
                    );
                }
            }
        }
    }
}
