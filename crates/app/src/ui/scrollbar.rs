//! Fluent auto-expanding overlay scrollbar theme for native NSH scroll views.
//!
//! Keeps a calm `4 px` slim thumb always visible whenever content overflows, smoothly expanding on
//! hover or drag inside a `16 px` interactive strip to a `10 px` rounded thumb pill.

use nsh_base::{ScrollbarEntrance, ScrollbarLook, ScrollbarMode, ScrollbarMotion, ScrollbarTheme};
use nsh_core::prelude::*;

/// Width of the right-edge overlay scrollbar strip in logical pixels.
pub const SCROLLBAR_STRIP_WIDTH_PX: f32 = 16.0;
/// Expanded width of the rounded thumb pill on hover or drag.
pub const SCROLLBAR_EXPANDED_THUMB_PX: f32 = 10.0;
/// Slim resting width of the thumb pill when idle.
pub const SCROLLBAR_RESTING_THUMB_PX: f32 = 4.0;
/// Minimum thumb height so long feeds and transcripts stay easy to grab.
pub const SCROLLBAR_MIN_THUMB_PX: f32 = 32.0;
/// Milliseconds before an active scroll highlight settles back to resting opacity.
pub const SCROLLBAR_HOLD_MS: f64 = 900.0;

/// Returns the global NSH [`ScrollbarTheme`] applied to all `scroll()`, `virtual_list()`, and
/// text view regions in Ecclesia Tube.
#[must_use]
pub fn desktop_scrollbar_theme() -> ScrollbarTheme {
    let mut motion = ScrollbarMotion::default();
    motion.idle = SCROLLBAR_HOLD_MS;
    motion.enter = 120.0;
    motion.exit = 180.0;
    motion.entrance = ScrollbarEntrance::Fade;
    motion.thumb_hover_entrance = ScrollbarEntrance::Fade;

    let mut vertical = ScrollbarLook::default();
    vertical.class = Some(SharedString::from(
        "group absolute inset-y-0 right-0 w-4 px-[3px] py-[3px] bg-transparent hover:bg-muted-foreground/10 active:bg-muted-foreground/10 rounded-full transition-colors duration-150",
    ));
    vertical.thumb_class = Some(SharedString::from(
        "self-end w-1 group-hover:w-full active:w-full rounded-full bg-muted-foreground/45 group-hover:bg-muted-foreground/80 active:bg-muted-foreground/95 transition-colors duration-150",
    ));

    let mut horizontal = ScrollbarLook::default();
    horizontal.class = Some(SharedString::from(
        "group absolute inset-x-0 bottom-0 h-4 py-[3px] px-[3px] bg-transparent hover:bg-muted-foreground/10 active:bg-muted-foreground/10 rounded-full transition-colors duration-150",
    ));
    horizontal.thumb_class = Some(SharedString::from(
        "self-end h-1 group-hover:h-full active:h-full rounded-full bg-muted-foreground/45 group-hover:bg-muted-foreground/80 active:bg-muted-foreground/95 transition-colors duration-150",
    ));

    let mut bar = ScrollbarTheme::default();
    bar.mode = ScrollbarMode::Always;
    bar.motion = motion;
    bar.min_thumb_length = px(SCROLLBAR_MIN_THUMB_PX);
    bar.vertical = Some(vertical);
    bar.horizontal = Some(horizontal);
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_scrollbar_theme_uses_always_visible_expanding_metrics() {
        let theme = desktop_scrollbar_theme();
        assert_eq!(theme.mode, ScrollbarMode::Always);
        assert_eq!(theme.min_thumb_length, px(SCROLLBAR_MIN_THUMB_PX));
        assert!(theme.vertical.is_some());
        assert!(theme.horizontal.is_some());
        let v_thumb = theme
            .vertical
            .as_ref()
            .and_then(|v| v.thumb_class.as_deref())
            .unwrap_or_default();
        assert!(v_thumb.contains("w-1"));
        assert!(v_thumb.contains("group-hover:w-full"));
    }
}
