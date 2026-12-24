//! Motion token constants and reduced-motion utilities matching `DESIGN.md`.

use nsh_core::prelude::*;

/// Duration in milliseconds for hover washes, border focus, and subtle micro-feedback.
pub const MOTION_INSTANT_MS: f32 = 120.0;

/// Duration in milliseconds for button presses, switch thumbs, and glyph swaps.
pub const MOTION_FAST_MS: f32 = 180.0;

/// Duration in milliseconds for sliding selections, HUD auto-hide, and popup exits.
pub const MOTION_BASE_MS: f32 = 240.0;

/// Duration in milliseconds for dialog/palette reveals and mini-player docking.
pub const MOTION_SLOW_MS: f32 = 320.0;

/// Duration in milliseconds for initial feed wave entrances.
pub const MOTION_SLOWER_MS: f32 = 450.0;

/// Press down-scale factor for labeled buttons.
pub const PRESS_SCALE: f32 = 0.97;

/// Press down-scale factor for compact icon-only buttons.
pub const ICON_PRESS_SCALE: f32 = 0.95;

/// Subtle thumbnail hover scale inside clipped 16:9 media cards.
pub const CARD_HOVER_SCALE: f32 = 1.015;

/// User motion preference paired with the operating system reduced-motion setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionPreference {
    /// Follow the operating system accessibility setting.
    System,
    /// Always disable non-essential transitions and motion.
    Reduced,
}

/// Returns `true` when either the OS accessibility setting or the user setting requests reduced motion.
#[must_use]
pub fn effective_reduce_motion(preference: MotionPreference) -> bool {
    matches!(preference, MotionPreference::Reduced) || reduce_motion()
}
