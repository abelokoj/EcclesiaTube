//! Reusable styled UI components built over `nsh_base` and semantic theme tokens.
//!
//! Zero raw hex literals live here: every color comes from `nsh_base::theme()`.

use ecclesia_tube_core::{DistractionSettings, IconColorMode, VideoSummary};
use nsh_base::{SliderValue, button, input, progress, slider, switch, theme, tooltip};
use nsh_core::prelude::*;

use crate::ui::icons::{
    IconId, icon_svg, ui_icon, ui_icon_active, ui_icon_monochrome_state_scaled,
};
use crate::ui::motion::{ICON_PRESS_SCALE, MOTION_FAST_MS, MOTION_INSTANT_MS, PRESS_SCALE};
use crate::ui::theme::ThemePalette;

/// Visual emphasis variant for [`ui_button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    /// Principal commitment action (`primary` fill + `primary_foreground`).
    Primary,
    /// Secondary resting fill (`secondary` fill + `secondary_foreground`).
    Secondary,
    /// Clear bordered action (`border` outline + transparent fill).
    Outline,
    /// Quiet toolbar or inline action (wash on hover/press).
    Ghost,
    /// Destructive action (`destructive` fill).
    Danger,
}

/// Uniform desktop control size scale driving height, horizontal padding, text size, and icon size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSize {
    /// Compact dense control (`28 pt` text button / `30 pt` icon button, `16.5 pt` glyph).
    Xs,
    /// Standard desktop toolbar control (`32 pt` text button / `34 pt` icon button, `18.5 pt` glyph).
    Sm,
    /// Prominent desktop control (`36 pt` text button / `38 pt` icon button, `20 pt` glyph).
    Md,
    /// Primary decision / hero control (`40 pt` text button / `42 pt` icon button, `22 pt` glyph).
    Lg,
}

impl ControlSize {
    const fn height_px(self) -> f32 {
        match self {
            Self::Xs => 28.0,
            Self::Sm => 32.0,
            Self::Md => 36.0,
            Self::Lg => 40.0,
        }
    }

    const fn pad_x_px(self) -> f32 {
        match self {
            Self::Xs => 10.0,
            Self::Sm => 12.0,
            Self::Md => 14.0,
            Self::Lg => 18.0,
        }
    }

    const fn icon_px(self) -> f32 {
        match self {
            Self::Xs => 16.5,
            Self::Sm => 18.5,
            Self::Md => 20.0,
            Self::Lg => 22.0,
        }
    }
}

/// Semantic tone for [`ui_badge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    /// Neutral supporting metadata.
    Neutral,
    /// Primary brand accent.
    Primary,
    /// Broadcast live indicator.
    Live,
    /// Positive / installed / verified status.
    Success,
    /// Caution / pending status.
    Warning,
    /// Destructive / error status.
    Danger,
}

/// Explicit selection state for toggleable pill controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillState {
    /// Control is not active.
    Inactive,
    /// Control is currently selected.
    Selected,
}

/// Renders a styled `nsh_base::button()` with focus ring, hover wash, and reduced-motion-safe press scale.
pub fn ui_button(
    label: impl IntoReactive<SharedString>,
    variant: ButtonVariant,
    size: ControlSize,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let h = size.height_px();
    let px_val = size.pad_x_px();
    let bg_fn = move || match variant {
        ButtonVariant::Primary => theme().primary,
        ButtonVariant::Secondary => theme().secondary,
        ButtonVariant::Outline | ButtonVariant::Ghost => AdaptiveColor::TRANSPARENT,
        ButtonVariant::Danger => theme().destructive,
    };
    let hover_bg = move || match variant {
        ButtonVariant::Primary => theme()
            .color("primary-hover")
            .unwrap_or_else(|| theme().primary.opacity(0.9)),
        ButtonVariant::Secondary => theme()
            .color("secondary-hover")
            .unwrap_or_else(|| theme().accent),
        ButtonVariant::Outline | ButtonVariant::Ghost => theme().accent,
        ButtonVariant::Danger => theme()
            .color("destructive-hover")
            .unwrap_or_else(|| theme().destructive.opacity(0.9)),
    };
    let fg_fn = move || match variant {
        ButtonVariant::Primary => theme().primary_foreground,
        ButtonVariant::Secondary => theme().secondary_foreground,
        ButtonVariant::Outline | ButtonVariant::Ghost => theme().foreground,
        ButtonVariant::Danger => theme()
            .color("destructive-foreground")
            .unwrap_or_else(|| theme().primary_foreground),
    };
    let has_border = matches!(variant, ButtonVariant::Outline);

    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h(px(h))
        .px(px(px_val))
        .py_1()
        .rounded(move || theme().radius)
        .bg(bg_fn)
        .when(has_border, |b| {
            b.border_1().border_color(move || theme().border)
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.88).scale(PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg_fn),
        )
}

/// Renders a square icon-only `nsh_base::button()` with accessible label and Luminous Colors support.
pub fn ui_icon_button(
    icon: IconId,
    accessible_label: impl IntoReactive<SharedString>,
    size: ControlSize,
    selected: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> IconColorMode + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let glyph_px = size.icon_px();
    ui_scaled_icon_button(
        icon,
        accessible_label,
        move || glyph_px,
        selected,
        palette_fn,
        icon_mode_fn,
        on_press,
    )
}

/// Renders a square icon-only `nsh_base::button()` whose vector glyph scales dynamically with
/// user icon-size preferences while preserving generous desktop hit targets (`>= 30 px`) and
/// showing a crisp floating hover tooltip.
pub fn ui_scaled_icon_button(
    icon: IconId,
    accessible_label: impl IntoReactive<SharedString>,
    glyph_px_fn: impl Fn() -> f32 + Copy + 'static,
    selected: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> IconColorMode + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = accessible_label.into_reactive();
    let tip_reactive = label_reactive.clone();
    button()
        .accessibility_label(move || Some(label_reactive.get()))
        .selected(selected)
        .on_press(on_press)
        .tooltip(
            tooltip()
                .placement(Placement::Bottom)
                .offset(Points(6.0))
                .delay(180.0)
                .px_2()
                .py_1()
                .rounded(move || theme().radius)
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .shadow_md()
                .child(
                    text(move || tip_reactive.get())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().popover_foreground),
                ),
        )
        .w(move || Length::from(px((glyph_px_fn() + 14.0).max(30.0))))
        .h(move || Length::from(px((glyph_px_fn() + 14.0).max(30.0))))
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .bg(move || {
            if selected() {
                theme().accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.bg(move || theme().accent))
        .active(move |s| {
            if reduce_motion() {
                s.bg(move || theme().muted)
            } else {
                s.bg(move || theme().muted).scale(ICON_PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.4))
        .child(ui_icon(
            icon,
            palette_fn,
            icon_mode_fn,
            "foreground",
            glyph_px_fn,
        ))
}

/// Renders a compact `34 x 34 px` icon-only control button (`18 px` pure-vector glyph) with a
/// floating hover tooltip popup (`nsh_base::tooltip()`) and active-state primary fill, engineered
/// for single-row icon toolbars such as the Watch Player Enhancement Bar.
pub fn ui_icon_tooltip_button(
    icon: IconId,
    tooltip_label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> IconColorMode + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = tooltip_label.into_reactive();
    let tip_reactive = label_reactive.clone();
    button()
        .accessibility_label(move || Some(label_reactive.get()))
        .selected(active)
        .on_press(on_press)
        .tooltip(
            tooltip()
                .placement(Placement::Top)
                .offset(Points(6.0))
                .delay(140.0)
                .px_2()
                .py_1()
                .rounded(move || theme().radius)
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .shadow_md()
                .child(
                    text(move || tip_reactive.get())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().popover_foreground),
                ),
        )
        .w(px(34.0))
        .h(px(34.0))
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || {
            if active() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if active() {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if active() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                } else {
                    theme().accent
                }
            })
        })
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.84)
            } else {
                s.opacity(0.88).scale(ICON_PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.4))
        .child(ui_icon_active(icon, active, palette_fn, icon_mode_fn, 18.0))
}

/// Renders a borderless `rounded-full` soft secondary pill button for airy Cinema Modern
/// Watch action pills (`Share`, `Download`, `Save`) and inactive filter chips.
pub fn ui_soft_pill_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h(px(34.0))
        .px(px(14.0))
        .py(px(6.0))
        .rounded_full()
        .bg(move || theme().secondary)
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.bg(move || theme().accent))
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.84)
            } else {
                s.opacity(0.88).scale(PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().secondary_foreground),
        )
}

/// Renders a high-contrast solid `rounded-full` pill button (`foreground` ink over `background`
/// when `primary_accent` is false, or brand `primary` fill when true) for Cinema Modern
/// `Subscribe` and active filter/tab pills.
pub fn ui_solid_pill_button(
    label: impl IntoReactive<SharedString>,
    primary_accent: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let bg_fn = move || {
        if primary_accent {
            theme().primary
        } else {
            theme().foreground
        }
    };
    let fg_fn = move || {
        if primary_accent {
            theme().primary_foreground
        } else {
            theme().background
        }
    };
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h(px(34.0))
        .px(px(16.0))
        .py(px(6.0))
        .rounded_full()
        .bg(bg_fn)
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if primary_accent {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                } else {
                    theme().foreground.opacity(0.86)
                }
            })
        })
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.88).scale(PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_fn),
        )
}

/// Renders a slim `32 x 32 px` borderless monochrome icon-only button (`17 px` pure-vector
/// glyph) with a dark pill hover tooltip floating above it, engineered for the Cinema Modern
/// Watch control bar (`BelowPlayer` when `on_dark_surface` is false; `InsidePlayer` when true).
pub fn ui_borderless_icon_tooltip_button(
    icon: IconId,
    tooltip_label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + Copy + 'static,
    on_dark_surface: bool,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let default_glyph = if on_dark_surface { 26.7 } else { 21.5 };
    ui_borderless_icon_tooltip_button_scaled(
        icon,
        tooltip_label,
        move || default_glyph,
        active,
        on_dark_surface,
        palette_fn,
        on_press,
    )
}

/// Scaled variant of [`ui_borderless_icon_tooltip_button`] honoring a live `glyph_px_fn`
/// (e.g. Watch Player HUD controls at `26.7 px`, minimum `25.0 px`).
pub fn ui_borderless_icon_tooltip_button_scaled(
    icon: IconId,
    tooltip_label: impl IntoReactive<SharedString>,
    glyph_px_fn: impl Fn() -> f32 + Copy + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    on_dark_surface: bool,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = tooltip_label.into_reactive();
    let tip_reactive = label_reactive.clone();
    let inactive_token = if on_dark_surface {
        "hud-foreground"
    } else {
        "foreground"
    };
    let active_token = if on_dark_surface {
        "hud-foreground"
    } else {
        "primary"
    };

    button()
        .accessibility_label(move || Some(label_reactive.get()))
        .selected(active)
        .on_press(on_press)
        .tooltip(
            tooltip()
                .placement(Placement::Top)
                .offset(Points(6.0))
                .delay(120.0)
                .px_2()
                .py(px(3.0))
                .rounded_md()
                .bg(move || {
                    theme()
                        .color("hud-scrim")
                        .unwrap_or_else(|| theme().foreground)
                        .opacity(0.92)
                })
                .shadow_md()
                .child(
                    text(move || tip_reactive.get())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().background)
                        }),
                ),
        )
        .w(move || Length::from(px((glyph_px_fn() + 8.0).max(30.0))))
        .h(move || Length::from(px((glyph_px_fn() + 6.0).max(28.0))))
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(move || {
            if active() {
                if on_dark_surface {
                    theme().primary
                } else {
                    theme().primary.opacity(0.14)
                }
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if on_dark_surface {
                    if active() {
                        theme()
                            .color("primary-hover")
                            .unwrap_or_else(|| theme().primary.opacity(0.9))
                    } else {
                        theme()
                            .color("hud-foreground")
                            .unwrap_or_else(|| theme().primary_foreground)
                            .opacity(0.18)
                    }
                } else if active() {
                    theme().primary.opacity(0.22)
                } else {
                    theme().accent
                }
            })
        })
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.88).scale(ICON_PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.4))
        .child(ui_icon_monochrome_state_scaled(
            icon,
            active,
            palette_fn,
            active_token,
            inactive_token,
            glyph_px_fn,
        ))
}

/// Renders a compact circular-hover monochrome icon button engineered for the frosted dark
/// center Enhancement Pill inside the Cinema Modern Watch HUD, with tight vertical margins so
/// showing or hiding the pill causes zero vertical row shift.
pub fn ui_pill_hud_icon_button(
    icon: IconId,
    tooltip_label: impl IntoReactive<SharedString>,
    glyph_px_fn: impl Fn() -> f32 + Copy + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = tooltip_label.into_reactive();
    let tip_reactive = label_reactive.clone();

    button()
        .accessibility_label(move || Some(label_reactive.get()))
        .selected(active)
        .on_press(on_press)
        .tooltip(
            tooltip()
                .placement(Placement::Top)
                .offset(Points(6.0))
                .delay(120.0)
                .px_2()
                .py(px(3.0))
                .rounded_md()
                .bg(move || {
                    theme()
                        .color("hud-scrim")
                        .unwrap_or_else(|| theme().foreground)
                        .opacity(0.94)
                })
                .shadow_md()
                .child(
                    text(move || tip_reactive.get())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().background)
                        }),
                ),
        )
        .w(move || Length::from(px((glyph_px_fn() + 6.0).max(28.0))))
        .h(move || Length::from(px((glyph_px_fn() + 6.0).max(28.0))))
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(move || {
            if active() {
                theme().primary
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if active() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                } else {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                        .opacity(0.18)
                }
            })
        })
        .active(move |s| {
            if reduce_motion() {
                s.opacity(0.82)
            } else {
                s.opacity(0.88).scale(ICON_PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.4))
        .child(ui_icon_monochrome_state_scaled(
            icon,
            active,
            palette_fn,
            "hud-foreground",
            "hud-foreground",
            glyph_px_fn,
        ))
}

/// Renders a soft blue-tinted rounded timestamp badge (`tabular_nums`) using theme tokens
/// (`icon-blue` with `primary` fallback) for Cinema Modern chapter rows and transcript cues.
pub fn ui_timestamp_pill(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded_sm()
        .bg(move || {
            theme()
                .color("icon-blue")
                .unwrap_or_else(|| theme().primary)
                .opacity(0.14)
        })
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(move || {
                    theme()
                        .color("icon-blue")
                        .unwrap_or_else(|| theme().primary)
                }),
        )
}

/// Renders a high-contrast square icon-only button engineered specifically for dark `#06080d`
/// video player HUD overlays so glyphs remain crisp white (`hud-foreground`) in both Light and
/// Dark themes.
pub fn ui_hud_icon_button(
    icon: IconId,
    accessible_label: impl IntoReactive<SharedString>,
    size: ControlSize,
    selected: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let glyph_px = size.icon_px();
    ui_scaled_hud_icon_button(
        icon,
        accessible_label,
        move || glyph_px,
        selected,
        palette_fn,
        on_press,
    )
}

/// Renders a high-contrast dark-HUD icon button whose vector glyph scales reactively with user
/// icon-size preferences (`>= 34 px` hit targets on the Watch HUD).
pub fn ui_scaled_hud_icon_button(
    icon: IconId,
    accessible_label: impl IntoReactive<SharedString>,
    glyph_px_fn: impl Fn() -> f32 + Copy + 'static,
    selected: impl Fn() -> bool + Copy + 'static,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = accessible_label.into_reactive();
    button()
        .accessibility_label(move || Some(label_reactive.get()))
        .selected(selected)
        .on_press(on_press)
        .w(move || Length::from(px((glyph_px_fn() + 8.0).max(32.0))))
        .h(move || Length::from(px((glyph_px_fn() + 6.0).max(32.0))))
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .bg(move || {
            if selected() {
                theme().primary
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if selected() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                } else {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                        .opacity(0.18)
                }
            })
        })
        .active(move |s| {
            let wash = move || {
                theme()
                    .color("hud-foreground")
                    .unwrap_or_else(|| theme().primary_foreground)
                    .opacity(0.28)
            };
            if reduce_motion() {
                s.bg(wash)
            } else {
                s.bg(wash).scale(ICON_PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .disabled_style(|s| s.opacity(0.4))
        .child(ui_icon(
            icon,
            palette_fn,
            || IconColorMode::Monochrome,
            "hud-foreground",
            glyph_px_fn,
        ))
}

/// Renders a compact high-contrast text chip engineered for dark `#06080d` video player HUD
/// overlays (`hud-foreground` text over translucent white-on-scrim rest/hover or `primary`
/// when active), maintaining >= 13.7:1 AAA legibility in both Studio Light and Cinema Dark.
pub fn ui_hud_chip(
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1()
        .min_h(px(30.0))
        .px_2()
        .py(px(4.0))
        .rounded_sm()
        .border_1()
        .border_color(move || {
            if selected() {
                theme().primary
            } else {
                theme()
                    .color("hud-foreground")
                    .unwrap_or_else(|| theme().primary_foreground)
                    .opacity(0.18)
            }
        })
        .bg(move || {
            if selected() {
                theme().primary
            } else {
                theme()
                    .color("hud-foreground")
                    .unwrap_or_else(|| theme().primary_foreground)
                    .opacity(0.14)
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if selected() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                } else {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                        .opacity(0.24)
                }
            })
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(move || {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                }),
        )
}

/// Renders a selectable segmented/filter pill toggle button.
pub fn ui_pill_toggle(
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> PillState + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let is_selected = move || matches!(selected(), PillState::Selected);
    button()
        .selected(is_selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1()
        .min_h(px(28.0))
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(move || {
            if is_selected() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if is_selected() {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if is_selected() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary)
                } else {
                    theme().accent
                }
            })
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if is_selected() {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                }),
        )
}

/// Renders a themed text input built on `nsh_base::input()`.
pub fn ui_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String>,
    on_submit: impl Fn(&str) + 'static,
) -> nsh_base::Input {
    input()
        .value(move || value.get())
        .on_change(move |next: &str| value.set(next.to_owned()))
        .on_submit(on_submit)
        .placeholder(placeholder)
        .placeholder_color(|| color(theme().muted_foreground))
        .caret_color(|| color(theme().primary))
        .min_h(px(32.0))
        .px_3()
        .text_sm()
        .text_color(move || theme().foreground)
        .bg(move || theme().background)
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().input)
        .focus(|s| s.border_color(move || theme().ring))
}

/// Renders a themed continuous or stepped slider built on `nsh_base::slider()`.
pub fn ui_slider(
    value: impl Fn() -> f64 + Copy + 'static,
    min: f64,
    max: f64,
    step: f64,
    accessibility_label: impl IntoReactive<SharedString>,
    on_change: impl Fn(f64) + 'static,
) -> impl IntoElement {
    let label_reactive = accessibility_label.into_reactive();
    slider()
        .value(move || Some(SliderValue::Single(value())))
        .min(min)
        .max(max)
        .step(step)
        .accessibility_label(move || Some(label_reactive.get()))
        .on_change(move |next: &SliderValue| on_change(next.start()))
        .w_full()
        .track_style(|s| s.h(px(20.0)).w_full().justify_center())
        .indicator_style(|s| {
            s.h(px(4.0)).w_full().rounded_full().bg(move || {
                theme()
                    .color("progress-track")
                    .unwrap_or_else(|| theme().muted)
            })
        })
        .range_style(|s| s.h_full().rounded_full().bg(move || theme().primary))
        .thumb_class("focus-visible:outline-2 focus-visible:outline-ring")
        .thumb_style(|s| {
            s.w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .bg(move || theme().primary)
                .border_2()
                .border_color(move || theme().background)
        })
}

/// Renders a styled `nsh_base::switch()` with explicitly styled track and thumb parts.
pub fn ui_switch(
    checked: impl Fn() -> bool + Copy + 'static,
    label: impl IntoReactive<SharedString>,
    on_change: impl Fn(bool) + 'static,
) -> impl IntoElement {
    switch()
        .checked(checked)
        .on_change(move |next: &bool| on_change(*next))
        .flex_row()
        .items_center()
        .gap_2()
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .track_style(|s| {
            s.w(px(36.0))
                .h(px(20.0))
                .p(px(2.0))
                .rounded_full()
                .bg(move || theme().muted)
                .border_1()
                .border_color(move || theme().border)
                .checked(|c| {
                    c.bg(move || theme().primary)
                        .border_color(move || theme().primary)
                })
                .transition_colors()
                .duration(MOTION_FAST_MS)
        })
        .thumb_style(|s| {
            s.w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .bg(move || theme().primary_foreground)
                .checked(|c| c.translate_x(px(16.0)))
                .transition_transform()
                .duration(MOTION_FAST_MS)
        })
        .child(text(label).text_sm().text_color(move || theme().foreground))
}

/// Renders a compact semantic status or count badge.
pub fn ui_badge(label: impl IntoReactive<SharedString>, tone: BadgeTone) -> impl IntoElement {
    let bg_fn = move || match tone {
        BadgeTone::Neutral => theme().muted,
        BadgeTone::Primary => theme().primary,
        BadgeTone::Live => theme().color("live").unwrap_or_else(|| theme().destructive),
        BadgeTone::Success => theme().color("success").unwrap_or_else(|| theme().primary),
        BadgeTone::Warning => theme()
            .color("warning")
            .unwrap_or_else(|| theme().secondary),
        BadgeTone::Danger => theme().destructive,
    };
    let fg_fn = move || match tone {
        BadgeTone::Neutral => theme().muted_foreground,
        BadgeTone::Primary => theme().primary_foreground,
        BadgeTone::Live => theme()
            .color("live-foreground")
            .unwrap_or_else(|| theme().primary_foreground),
        BadgeTone::Success => theme()
            .color("success-foreground")
            .unwrap_or_else(|| theme().primary_foreground),
        BadgeTone::Warning => theme()
            .color("warning-foreground")
            .unwrap_or_else(|| theme().foreground),
        BadgeTone::Danger => theme()
            .color("destructive-foreground")
            .unwrap_or_else(|| theme().primary_foreground),
    };
    view().px_2().py(px(2.0)).rounded_sm().bg(bg_fn).child(
        text(label)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .tabular_nums()
            .text_color(fg_fn),
    )
}

/// Renders a themed card surface container.
pub fn ui_surface() -> View {
    view()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .p_4()
}

/// Renders a section heading with semantic `Header` accessibility role.
pub fn ui_section_header(
    title: impl IntoReactive<SharedString>,
    subtitle: Option<SharedString>,
) -> impl IntoElement {
    view()
        .gap_1()
        .child(
            text(title)
                .role(AccessibilityRole::Header)
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(subtitle.map(|sub| {
            text(sub)
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
}

/// Renders a `1 px` horizontal hairline divider.
pub fn ui_separator() -> View {
    view().h(px(1.0)).w_full().bg(move || theme().border)
}

/// Renders a styled linear progress bar wrapping `nsh_base::progress()`.
pub fn ui_progress_bar(
    percent: impl Fn() -> f32 + 'static,
    accessibility_label: impl IntoReactive<SharedString>,
) -> impl IntoElement {
    let label_reactive = accessibility_label.into_reactive();
    progress()
        .value(percent)
        .accessibility_label(move || Some(label_reactive.get()))
        .w_full()
        .track_style(|s| {
            s.h(px(5.0))
                .w_full()
                .rounded_full()
                .overflow_hidden()
                .bg(move || {
                    theme()
                        .color("progress-track")
                        .unwrap_or_else(|| theme().muted)
                })
        })
        .indicator_style(|s| {
            s.h_full().rounded_full().bg(move || {
                theme()
                    .color("progress-watched")
                    .unwrap_or_else(|| theme().primary)
            })
        })
}

/// Renders a compact monospace keyboard shortcut keycap pill.
pub fn ui_keycap(shortcut: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().muted)
        .child(
            text(shortcut)
                .text_xs()
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
}

/// Renders an informative empty-state card with pure-vector icon, title, and guidance text.
pub fn ui_empty_state(
    icon: IconId,
    title: impl IntoReactive<SharedString>,
    hint: impl IntoReactive<SharedString>,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .p_8()
        .gap_3()
        .child(
            view()
                .w(px(52.0))
                .h(px(52.0))
                .rounded_xl()
                .bg(move || theme().muted)
                .items_center()
                .justify_center()
                .child(icon_svg(icon, palette_fn, "muted-foreground", 26.0)),
        )
        .child(
            text(title)
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text(hint)
                .text_sm()
                .text_color(move || theme().muted_foreground),
        )
}

/// Formats a duration in seconds as `MM:SS` or `H:MM:SS` for `tabular_nums()` display.
#[must_use]
pub fn format_duration(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let rem = secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{rem:02}")
    } else {
        format!("{mins}:{rem:02}")
    }
}

/// Formats large view or subscriber counts into compact readable notation.
#[must_use]
pub fn format_compact_count(count: u64) -> String {
    if count >= 1_000_000_000 {
        format!("{:.1}B", count as f64 / 1_000_000_000.0)
    } else if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Calms shouted all-caps titles when Distraction-Free title calming is enabled.
#[must_use]
pub fn format_display_title(raw: &str, calm_titles: bool) -> String {
    if !calm_titles {
        return raw.to_owned();
    }
    let cleaned = raw.replace("!!!", "!").replace("!!", "!");
    let alpha_count = cleaned.chars().filter(|c| c.is_alphabetic()).count();
    let upper_count = cleaned.chars().filter(|c| c.is_uppercase()).count();
    if alpha_count >= 6 && upper_count * 10 >= alpha_count * 7 {
        let mut chars = cleaned.chars();
        match chars.next() {
            Some(first) => {
                let mut out = first.to_uppercase().to_string();
                out.push_str(&chars.as_str().to_lowercase());
                out
            }
            None => cleaned,
        }
    } else {
        cleaned
    }
}

/// Callbacks wired into [`ui_video_card`].
pub struct UiVideoCardCallbacks {
    /// Primary click: open video on Watch stage in current tab.
    pub on_watch: Box<dyn Fn()>,
    /// Middle-click or secondary button: open video in a new background tab.
    pub on_open_tab: Box<dyn Fn()>,
    /// Enqueue video into the Ephemeral Watch Queue.
    pub on_add_queue: Box<dyn Fn()>,
    /// Quick-save video into the designated bookmark playlist.
    pub on_bookmark: Box<dyn Fn()>,
    /// Navigate to the uploader channel page.
    pub on_open_channel: Box<dyn Fn()>,
    /// Optional hover callback (`true` on enter, `false` on leave) for 0 ms stream prefetching.
    pub on_hover_change: Option<Box<dyn Fn(bool)>>,
}

/// Optional rich card extras (watched progress, DeArrow title/thumbnail replacement, playlist
/// badge, uploader hiding, and three-dot context menu actions) for [`ui_video_card_rich`].
#[derive(Default)]
pub struct UiVideoCardExtras<'a> {
    /// Watched progress ratio (`0.0..=1.0`).
    pub watched_progress_ratio: f32,
    /// Optional DeArrow replacement title.
    pub dearrow_title: Option<&'a str>,
    /// Optional DeArrow replacement thumbnail URL.
    pub dearrow_thumbnail_url: Option<&'a str>,
    /// Show a compact Saved/Playlist membership badge on the thumbnail.
    pub in_playlist: bool,
    /// Hide the uploader channel name (Parental / Distraction-Free privacy).
    pub hide_uploader_name: bool,
    /// Optional reactive card width provider in logical pixels (drives live `Ctrl+=`/`Ctrl+-`/
    /// `Ctrl+Wheel` grid zoom across multi-video views).
    pub card_width_px: Option<Box<dyn Fn() -> f32>>,
    /// Insert video next in the Ephemeral Watch Queue.
    pub on_play_next: Option<Box<dyn Fn()>>,
    /// Open the multi-playlist Add-to-Playlist picker modal for this video.
    pub on_add_to_playlist: Option<Box<dyn Fn()>>,
    /// Copy clean watch URL to clipboard.
    pub on_copy_url: Option<Box<dyn Fn()>>,
    /// Mark video as watched or unwatched.
    pub on_toggle_watched: Option<Box<dyn Fn()>>,
    /// Dismiss video from feeds ("Not interested").
    pub on_dismiss: Option<Box<dyn Fn()>>,
    /// Hide this uploader channel from feeds.
    pub on_hide_channel: Option<Box<dyn Fn()>>,
}

/// Renders a responsive `16:9` media card respecting Distraction-Free settings, watched progress,
/// DeArrow title overrides, and tabular durations.
pub fn ui_video_card(
    video: &VideoSummary,
    watched_progress_ratio: f32,
    dearrow_title: Option<&str>,
    distraction: &DistractionSettings,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> IconColorMode + Copy + 'static,
    callbacks: UiVideoCardCallbacks,
) -> View {
    ui_video_card_rich(
        video,
        distraction,
        palette_fn,
        icon_mode_fn,
        callbacks,
        UiVideoCardExtras {
            watched_progress_ratio,
            dearrow_title,
            ..UiVideoCardExtras::default()
        },
    )
}

/// Renders a full-featured `16:9` media card with DeArrow title/thumbnail replacement, playlist
/// badge, uploader-name privacy toggle, hover stream prefetch, and expandable three-dot menu.
pub fn ui_video_card_rich(
    video: &VideoSummary,
    distraction: &DistractionSettings,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> IconColorMode + Copy + 'static,
    callbacks: UiVideoCardCallbacks,
    extras: UiVideoCardExtras<'_>,
) -> View {
    let raw_title = extras.dearrow_title.unwrap_or(video.title.as_str());
    let display_title =
        SharedString::from(format_display_title(raw_title, distraction.calm_titles));
    let channel_label = SharedString::from(video.channel_name.clone());
    let has_dearrow = extras.dearrow_title.is_some() || extras.dearrow_thumbnail_url.is_some();
    let in_playlist = extras.in_playlist;
    let hide_uploader = extras.hide_uploader_name;
    let duration_badge = if video.is_live {
        Some((SharedString::from("LIVE"), BadgeTone::Live))
    } else if video.is_upcoming {
        Some((SharedString::from("UPCOMING"), BadgeTone::Warning))
    } else {
        video
            .duration_secs
            .map(|d| (SharedString::from(format_duration(d)), BadgeTone::Neutral))
    };
    let views_text = if distraction.hide_view_counts {
        None
    } else {
        video
            .view_count
            .map(|v| SharedString::from(format!("{} views", format_compact_count(v))))
    };
    let clamped_progress = extras.watched_progress_ratio.clamp(0.0, 1.0);
    let thumb_url = extras
        .dearrow_thumbnail_url
        .map(str::to_owned)
        .or_else(|| video.thumbnail_url.clone());
    let blur_thumbs = distraction.blur_thumbnails;

    let on_watch = callbacks.on_watch;
    let on_open_tab = callbacks.on_open_tab;
    let on_add_queue = callbacks.on_add_queue;
    let on_bookmark = callbacks.on_bookmark;
    let on_open_channel = callbacks.on_open_channel;
    let on_hover: Option<std::rc::Rc<dyn Fn(bool)>> =
        callbacks.on_hover_change.map(std::rc::Rc::from);
    let on_hover_leave = on_hover.clone();

    let has_context_menu = extras.on_play_next.is_some()
        || extras.on_add_to_playlist.is_some()
        || extras.on_copy_url.is_some()
        || extras.on_toggle_watched.is_some()
        || extras.on_dismiss.is_some()
        || extras.on_hide_channel.is_some();
    let menu_open = signal(false);
    let cb_play_next = extras.on_play_next.map(std::rc::Rc::from);
    let cb_add_pl = extras.on_add_to_playlist.map(std::rc::Rc::from);
    let cb_copy = extras.on_copy_url.map(std::rc::Rc::from);
    let cb_watched = extras.on_toggle_watched.map(std::rc::Rc::from);
    let cb_dismiss = extras.on_dismiss.map(std::rc::Rc::from);
    let cb_hide_ch = extras.on_hide_channel.map(std::rc::Rc::from);
    let card_width_rc: Option<std::rc::Rc<dyn Fn() -> f32>> =
        extras.card_width_px.map(std::rc::Rc::from);
    let thumb_width_rc = card_width_rc.clone();

    let card_base = view();
    let card_sized = if let Some(width_fn) = card_width_rc {
        card_base.w(move || Length::from(px(width_fn())))
    } else {
        card_base.w(px(284.0))
    };

    let thumb_base = button()
        .accessibility_label(display_title.clone())
        .on_press(on_watch)
        .w_full();
    let thumb_sized = if let Some(width_fn) = thumb_width_rc {
        thumb_base.h(move || Length::from(px((width_fn() * 9.0 / 16.0).round())))
    } else {
        thumb_base.h(px(160.0))
    };

    card_sized
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .overflow_hidden()
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.border_color(move || theme().ring))
        .on_mouse_enter(move |_: &MouseEvent| {
            if let Some(ref cb) = on_hover {
                cb(true);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if let Some(ref cb) = on_hover_leave {
                cb(false);
            }
        })
        // 16:9 Pure-black video thumbnail frame
        .child(
            thumb_sized
                .bg(move || {
                    theme()
                        .color("video-stage")
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                })
                .overflow_hidden()
                .relative()
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .child(icon_svg(IconId::Play, palette_fn, "hud-muted", 32.0)),
                )
                .child(match (thumb_url, blur_thumbs) {
                    (Some(url), false) => Some(
                        image(url)
                            .absolute()
                            .inset_0()
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Cover),
                    ),
                    _ => None,
                })
                .child(duration_badge.map(|(label, tone)| {
                    let pill = match tone {
                        BadgeTone::Neutral => view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded_sm()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.90)
                            })
                            .child(
                                text(label)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                            )
                            .into_element(),
                        other => ui_badge(label, other).into_element(),
                    };
                    view().absolute().bottom_2().right_2().child(pill)
                }))
                .child(has_dearrow.then(|| {
                    view()
                        .absolute()
                        .top_2()
                        .left_2()
                        .child(ui_badge("DeArrow", BadgeTone::Primary))
                }))
                .child(in_playlist.then(|| {
                    view()
                        .absolute()
                        .top_2()
                        .right_2()
                        .child(ui_badge("Saved", BadgeTone::Success))
                }))
                .child((clamped_progress > 0.01).then(move || {
                    view()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(3.0))
                        .bg(move || {
                            theme()
                                .color("progress-track")
                                .unwrap_or_else(|| theme().muted)
                        })
                        .child(view().h_full().w(relative(clamped_progress)).bg(move || {
                            theme()
                                .color("progress-watched")
                                .unwrap_or_else(|| theme().primary)
                        }))
                })),
        )
        // Metadata + keyboard-reachable quick actions
        .child(
            view()
                .p_3()
                .gap_2()
                .child(
                    text(display_title)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .number_of_lines(2u32)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child((!hide_uploader).then(|| {
                            button()
                                .flex_1()
                                .min_w(px(0.0))
                                .items_start()
                                .on_press(on_open_channel)
                                .rounded_sm()
                                .px_1()
                                .hover(|s| s.bg(move || theme().accent))
                                .child(
                                    text(channel_label)
                                        .w_full()
                                        .truncate()
                                        .text_xs()
                                        .number_of_lines(1u32)
                                        .text_color(move || theme().muted_foreground),
                                )
                        }))
                        .child(views_text.map(|v| {
                            text(v)
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground)
                        })),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap_1()
                        .child(ui_icon_button(
                            IconId::Queue,
                            "Add to queue",
                            ControlSize::Xs,
                            || false,
                            palette_fn,
                            icon_mode_fn,
                            on_add_queue,
                        ))
                        .child(ui_icon_button(
                            IconId::Bookmark,
                            "Quick bookmark",
                            ControlSize::Xs,
                            || false,
                            palette_fn,
                            icon_mode_fn,
                            on_bookmark,
                        ))
                        .child(ui_icon_button(
                            IconId::Plus,
                            "Open in new tab",
                            ControlSize::Xs,
                            || false,
                            palette_fn,
                            icon_mode_fn,
                            on_open_tab,
                        ))
                        .child(has_context_menu.then(|| {
                            ui_icon_button(
                                IconId::More,
                                "More video actions",
                                ControlSize::Xs,
                                move || menu_open.get(),
                                palette_fn,
                                icon_mode_fn,
                                move || menu_open.update(|open| *open = !*open),
                            )
                        })),
                )
                .child(when(
                    move || has_context_menu && menu_open.get(),
                    move || {
                        let mut menu = view()
                            .p_2()
                            .gap_1()
                            .rounded_md()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover);
                        if let Some(ref cb) = cb_play_next {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Play Next in Queue", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        if let Some(ref cb) = cb_add_pl {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Add to Playlist...", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        if let Some(ref cb) = cb_copy {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Copy Clean URL", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        if let Some(ref cb) = cb_watched {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Toggle Watched", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        if let Some(ref cb) = cb_dismiss {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Not Interested", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        if let Some(ref cb) = cb_hide_ch {
                            let cb: std::rc::Rc<dyn Fn()> = std::rc::Rc::clone(cb);
                            menu = menu.child(card_menu_item("Hide Channel", move || {
                                cb();
                                menu_open.set(false);
                            }));
                        }
                        menu
                    },
                )),
        )
}

fn card_menu_item(label: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .items_start()
        .px_2()
        .py_1()
        .rounded_sm()
        .hover(|s| s.bg(move || theme().accent))
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().popover_foreground),
        )
}
