//! Embedded 6-variant v4 application icons (`RT_GROUP_ICON 1..=6`), cached PNG data URIs,
//! and live OS-wide icon hot-swapping delegated to `ecclesia_tube_platform::app_icon_sync`.

use std::sync::OnceLock;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ecclesia_tube_core::{AppIconStyle, ICON_VARIANT_COUNT};
use ecclesia_tube_platform::{
    active_icon as platform_active_icon, apply_current_window_icons, apply_icon_os_wide,
    apply_process_window_icons,
};

const ICON_01_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-01-aluminum-sapphire.png");
const ICON_02_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-02-satin-gold-onyx.png");
const ICON_03_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-03-silver-ruby-pearl.png");
const ICON_04_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-04-titanium-jade.png");
const ICON_05_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-05-aluminum-amethyst.png");
const ICON_06_PNG: &[u8] = include_bytes!("../assets/app_icons/app-icon-06-studio-cinema.png");

const ICON_01_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-01-aluminum-sapphire.ico");
const ICON_02_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-02-satin-gold-onyx.ico");
const ICON_03_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-03-silver-ruby-pearl.ico");
const ICON_04_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-04-titanium-jade.ico");
const ICON_05_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-05-aluminum-amethyst.ico");
const ICON_06_ICO: &[u8] =
    include_bytes!("../../../platforms/windows/app_icons/app-icon-06-studio-cinema.ico");

/// Explicit shortcut synchronization policy when swapping the live application icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellIconSyncPolicy {
    /// Update open process windows, taskbar buttons, and Alt+Tab immediately without rewriting shortcuts.
    ProcessWindowsOnly,
    /// Update process windows AND refresh Start Menu, Desktop, Pinned Taskbar shortcuts, and Uninstall icon.
    SyncOsShellShortcuts,
}

/// Returns the embedded `128x128` transparent RGBA preview PNG bytes for `style`.
#[must_use]
pub const fn preview_png_bytes(style: AppIconStyle) -> &'static [u8] {
    match style {
        AppIconStyle::AluminumSapphire => ICON_01_PNG,
        AppIconStyle::SatinGoldOnyx => ICON_02_PNG,
        AppIconStyle::SilverRubyPearl => ICON_03_PNG,
        AppIconStyle::TitaniumJade => ICON_04_PNG,
        AppIconStyle::AluminumAmethyst => ICON_05_PNG,
        AppIconStyle::StudioCinema => ICON_06_PNG,
    }
}

/// Returns the embedded 11-size Windows DPI `.ico` bytes for `style`.
#[must_use]
pub const fn ico_bytes(style: AppIconStyle) -> &'static [u8] {
    match style {
        AppIconStyle::AluminumSapphire => ICON_01_ICO,
        AppIconStyle::SatinGoldOnyx => ICON_02_ICO,
        AppIconStyle::SilverRubyPearl => ICON_03_ICO,
        AppIconStyle::TitaniumJade => ICON_04_ICO,
        AppIconStyle::AluminumAmethyst => ICON_05_ICO,
        AppIconStyle::StudioCinema => ICON_06_ICO,
    }
}

/// Returns a `OnceLock`-cached `data:image/png;base64,...` URI for rendering `style` in NSH UI.
#[must_use]
pub fn preview_data_uri(style: AppIconStyle) -> &'static str {
    static CACHE: [OnceLock<String>; ICON_VARIANT_COUNT] =
        [const { OnceLock::new() }; ICON_VARIANT_COUNT];
    let slot = style.slot_index();
    CACHE[slot]
        .get_or_init(|| {
            let encoded = STANDARD.encode(preview_png_bytes(style));
            format!("data:image/png;base64,{encoded}")
        })
        .as_str()
}

/// Returns the active [`AppIconStyle`] for the running process.
#[must_use]
pub fn active_icon() -> AppIconStyle {
    platform_active_icon()
}

/// Applies `style` across live process windows without rewriting shell shortcuts.
pub fn apply_process_icon(style: AppIconStyle) {
    apply_process_window_icons(style, ico_bytes(style));
}

/// Applies `style` immediately across all open OS windows and optionally synchronizes shell shortcuts.
pub fn apply_icon_live(style: AppIconStyle, policy: ShellIconSyncPolicy) {
    let sync_shortcuts = matches!(policy, ShellIconSyncPolicy::SyncOsShellShortcuts);
    apply_icon_os_wide(style, ico_bytes(style), sync_shortcuts);
}

/// Re-applies the active [`AppIconStyle`] to every open process window (including newly opened
/// Settings or Picture-in-Picture windows).
pub fn refresh_open_window_icons() {
    let style = active_icon();
    apply_current_window_icons(ico_bytes(style));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_v4_icons_are_valid_png_and_ico_assets() {
        for style in AppIconStyle::ALL {
            let png = preview_png_bytes(style);
            assert!(
                png.starts_with(b"\x89PNG\r\n\x1a\n"),
                "preview PNG header invalid for {style:?}"
            );
            let ico = ico_bytes(style);
            assert!(
                ico.len() > 6 && ico[0] == 0 && ico[1] == 0 && ico[2] == 1 && ico[3] == 0,
                "ICO header invalid for {style:?}"
            );
            let frame_count = u16::from_le_bytes([ico[4], ico[5]]);
            assert_eq!(frame_count, 11, "expected 11 DPI frames for {style:?}");
            assert!(preview_data_uri(style).starts_with("data:image/png;base64,"));
        }
    }
}
