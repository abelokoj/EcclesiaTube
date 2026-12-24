//! App-owned styled UI foundation built over `nsh_base` and OKLCH theme tokens.
//!
//! Feature views import exclusively from this module and layout primitives from `nsh_core`,
//! keeping colors, spacing, radii, icons, localization, and motion consistent across all screens.

pub mod components;
pub mod i18n;
pub mod icons;
pub mod motion;
pub mod theme;

pub use components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, UiVideoCardCallbacks, UiVideoCardExtras,
    ui_badge, ui_button, ui_empty_state, ui_icon_button, ui_input, ui_keycap, ui_pill_toggle,
    ui_progress_bar, ui_section_header, ui_separator, ui_surface, ui_switch, ui_video_card,
    ui_video_card_rich,
};
pub use i18n::{UiLocale, install_translations, is_rtl, layout_direction, tr, tr_with};
pub use icons::{IconId, IconTone, icon_svg, icon_svg_tinted, ui_icon};
pub use motion::{
    CARD_HOVER_SCALE, ICON_PRESS_SCALE, MOTION_BASE_MS, MOTION_FAST_MS, MOTION_INSTANT_MS,
    MOTION_SLOW_MS, MOTION_SLOWER_MS, PRESS_SCALE, effective_reduce_motion,
};
pub use theme::{
    CURATED_ACCENT_SWATCHES, PROFILE_BADGE_COLORS, ThemeDefinition, ThemePalette, active_palette,
    active_palette_with_overrides, apply_theme, apply_theme_with_overrides,
    contrasting_foreground_hex, default_radius_px, palette_for_family, parse_hex_color,
    sponsor_color_for, theme_definition,
};
