//! Zone 1 unified custom title bar: v4 brand icon + workspace profile switcher,
//! 7-style power tab bar with custom borders/outlines, and Precision Miter 4-button
//! window caption cluster (`[v][-][[]][x]`) supporting native Windows 11 Snap Layouts.

use ecclesia_tube_core::{
    CaptionBoxStyle, CaptionColorPolicy, CaptionGeometry, TabBarStyle, WorkspaceKind,
};
use nsh_base::{button, theme, tooltip};
use nsh_core::desktop::WindowControl;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::app_icon::preview_data_uri;
use crate::state::{AppRoute, AppStore, WorkspaceTab};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, ui_badge, ui_button, ui_icon_button,
    ui_input, ui_pill_toggle, ui_separator,
};
use crate::ui::icons::{IconId, icon_svg, ui_icon};
use crate::ui::motion::MOTION_INSTANT_MS;
use crate::ui::theme::adaptive_color_from_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionRole {
    Minimize,
    Maximize,
    Close,
}

impl CaptionRole {
    const fn token_key(self) -> &'static str {
        match self {
            Self::Minimize => "caption-min",
            Self::Maximize => "caption-max",
            Self::Close => "caption-close",
        }
    }

    const fn control(self) -> WindowControl {
        match self {
            Self::Minimize => WindowControl::Minimize,
            Self::Maximize => WindowControl::Maximize,
            Self::Close => WindowControl::Close,
        }
    }

    const fn icon(self) -> IconId {
        match self {
            Self::Minimize => IconId::WindowMinimize,
            Self::Maximize => IconId::WindowMaximize,
            Self::Close => IconId::WindowClose,
        }
    }
}

/// Renders the custom `40 px` desktop title bar with Workspace switcher, 7-style tab strip,
/// and unified 4-button Precision Miter caption cluster.
pub(crate) fn title_bar(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    view()
        .w_full()
        .h(px(36.0))
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .bg(move || {
            let style = store.settings.with(|s| s.appearance.tab_bar_style);
            match style {
                TabBarStyle::IndigoTrack => theme()
                    .color("icon-indigo")
                    .map(|c| c.opacity(0.22))
                    .unwrap_or_else(|| theme().sidebar),
                _ => theme()
                    .color("tab-strip")
                    .unwrap_or_else(|| theme().sidebar),
            }
        })
        .border_b_1()
        .border_color(move || {
            theme()
                .color("tab-border")
                .unwrap_or_else(|| theme().border)
        })
        .window_drag(true)
        // Brand v4 icon + Workspace / Profile selector
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .window_drag(false)
                .child(when(
                    move || !store.settings.with(|s| s.appearance.hide_header_logo),
                    move || {
                        image(move || {
                            let style = store.settings.with(|s| s.appearance.app_icon);
                            ImageSrc::from(SharedString::from(preview_data_uri(style)))
                        })
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded_sm()
                        .object_fit(ResizeMode::Contain)
                    },
                ))
                .child(
                    button()
                        .accessibility_label("Workspace profile switcher")
                        .has_popup(true)
                        .expanded(move || Some(store.profile_menu_open.get()))
                        .on_press(move || {
                            store.profile_menu_open.update(|open| *open = !*open);
                            store.tab_list_open.set(false);
                        })
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(26.0))
                        .px_2()
                        .rounded(move || theme().radius)
                        .bg(move || theme().secondary)
                        .border_1()
                        .border_color(move || theme().border)
                        .hover(|s| s.bg(move || theme().accent))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(dynamic(move || {
                            let icon = if store.is_local_workspace() {
                                IconId::HardDrive
                            } else {
                                IconId::Globe
                            };
                            ui_icon(icon, palette_fn, icon_mode_fn, "foreground", || 13.0)
                        }))
                        .child(
                            text(move || {
                                let active_id = store.active_profile_id.get();
                                store.profiles.with(|profiles| {
                                    profiles
                                        .iter()
                                        .find(|p| p.id == active_id)
                                        .map(|p| SharedString::from(p.name.clone()))
                                        .unwrap_or_else(|| store.tr("profiles.all_channels"))
                                })
                            })
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().foreground),
                        )
                        .child(ui_icon(
                            IconId::ChevronDown,
                            palette_fn,
                            icon_mode_fn,
                            "muted-foreground",
                            || 14.0,
                        )),
                )
                .child(
                    button()
                        .accessibility_label("Switch between Online and Local Media workspaces")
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
                                    text("Switch between Online and Local Media workspaces")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().popover_foreground),
                                ),
                        )
                        .on_press(move || {
                            store.profile_menu_open.set(false);
                            store.tab_list_open.set(false);
                            store.toggle_local_online_workspace();
                        })
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(26.0))
                        .px_2()
                        .rounded(move || theme().radius)
                        .bg(move || {
                            if store.is_local_workspace() {
                                theme().primary.opacity(0.14)
                            } else {
                                theme().secondary
                            }
                        })
                        .border_1()
                        .border_color(move || {
                            if store.is_local_workspace() {
                                theme().primary
                            } else {
                                theme().border
                            }
                        })
                        .transition_colors()
                        .duration(MOTION_INSTANT_MS)
                        .hover(|s| s.bg(move || theme().accent))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(dynamic(move || {
                            let icon = if store.is_local_workspace() {
                                IconId::Globe
                            } else {
                                IconId::HardDrive
                            };
                            ui_icon(icon, palette_fn, icon_mode_fn, "foreground", || 13.0)
                        }))
                        .child(
                            text(move || {
                                if store.is_local_workspace() {
                                    "Online"
                                } else {
                                    "Local"
                                }
                            })
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().foreground),
                        ),
                ),
        )
        // 7-style Power Tab Strip
        .child(
            view()
                .flex_1()
                .h_full()
                .flex_row()
                .items_center()
                .gap_1()
                .overflow_hidden()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h_full()
                        .window_drag(false)
                        .child(each(
                            move || store.tabs.get(),
                            |tab: &WorkspaceTab| tab.id.as_str().to_owned(),
                            move |tab_sig, _| render_tab_item(store, tab_sig),
                        ))
                        .child(ui_icon_button(
                            IconId::Plus,
                            move || store.tr("tabs.new_tab"),
                            ControlSize::Xs,
                            || false,
                            palette_fn,
                            icon_mode_fn,
                            move || store.open_tab(AppRoute::Subscriptions, None, true),
                        )),
                ),
        )
        // Unified 4-button Precision Miter caption cluster: [v][-][[]][x]
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .window_drag(false)
                // [v] Tab List dropdown trigger
                .child(
                    button()
                        .accessibility_label(move || {
                            let count = store.tabs.with(Vec::len).to_string();
                            Some(store.tr_with("tabs.tab_list_title", &[("count", count.as_str())]))
                        })
                        .has_popup(true)
                        .expanded(move || Some(store.tab_list_open.get()))
                        .on_press(move || {
                            store.tab_list_open.update(|open| *open = !*open);
                            store.profile_menu_open.set(false);
                        })
                        .w(px(30.0))
                        .h(px(26.0))
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .transition_colors()
                        .duration(MOTION_INSTANT_MS)
                        .hover(|s| s.bg(move || theme().accent))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(icon_svg(
                            IconId::WindowTabDropdown,
                            palette_fn,
                            "foreground",
                            15.0,
                        )),
                )
                .child(caption_button(store, CaptionRole::Minimize))
                .child(caption_button(store, CaptionRole::Maximize))
                .child(caption_button(store, CaptionRole::Close)),
        )
}

fn render_tab_item(store: AppStore, tab_sig: ReadSignal<WorkspaceTab>) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    let is_active = move || {
        let id = tab_sig.with(|t| t.id.clone());
        store.active_tab_id.get() == id
    };

    view()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .style_with(move |s| {
            let style = store.settings.with(|st| st.appearance.tab_bar_style);
            let show_borders = store.settings.with(|st| st.appearance.tab_borders);
            let active = is_active();
            let pinned = tab_sig.with(|t| t.pinned);

            let base = if pinned {
                s.min_w(px(36.0)).max_w(px(48.0))
            } else {
                s.min_w(px(110.0)).max_w(px(208.0))
            };

            let styled = match style {
                TabBarStyle::Capsules => base.h(px(28.0)).rounded_full().bg(move || {
                    if active {
                        theme()
                            .color("tab-active")
                            .unwrap_or_else(|| theme().background)
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                }),
                TabBarStyle::Elevated => {
                    base.h(px(32.0)).mt(px(4.0)).rounded_t(px(6.0)).bg(move || {
                        if active {
                            theme().background
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                }
                TabBarStyle::Fluid => {
                    base.h(px(32.0))
                        .mt(px(4.0))
                        .rounded_t(px(12.0))
                        .bg(move || {
                            if active {
                                theme().background
                            } else {
                                theme().secondary.opacity(0.45)
                            }
                        })
                }
                TabBarStyle::Outlined => {
                    // Explicit 3.2 px top clearance rule for Outlined tab bar style.
                    let outlined = base.h(px(31.0)).mt(px(3.2)).rounded_t(px(6.0)).bg(move || {
                        if active {
                            theme().background
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    });
                    if active || show_borders {
                        outlined
                            .border_t_1()
                            .border_l_1()
                            .border_r_1()
                            .border_color(move || {
                                theme()
                                    .color("tab-border")
                                    .unwrap_or_else(|| theme().border)
                            })
                    } else {
                        outlined
                    }
                }
                TabBarStyle::IndigoTrack => base.h(px(28.0)).rounded_md().bg(move || {
                    if active {
                        theme().primary
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                }),
                TabBarStyle::FloatingLight => base
                    .h(px(28.0))
                    .rounded_lg()
                    .bg(move || {
                        if active {
                            theme().card
                        } else {
                            theme().muted.opacity(0.6)
                        }
                    })
                    .border_1()
                    .border_color(move || theme().border),
                TabBarStyle::FloatingDark => base
                    .h(px(28.0))
                    .rounded_lg()
                    .bg(move || {
                        if active {
                            theme().secondary
                        } else {
                            theme().background.opacity(0.55)
                        }
                    })
                    .border_1()
                    .border_color(move || if active { theme().ring } else { theme().border }),
            };

            if show_borders
                && !matches!(
                    style,
                    TabBarStyle::Outlined | TabBarStyle::FloatingLight | TabBarStyle::FloatingDark
                )
            {
                styled.border_1().border_color(move || {
                    theme()
                        .color("tab-border")
                        .unwrap_or_else(|| theme().border)
                })
            } else {
                styled
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.bg(move || theme().accent))
        // Activate tab button
        .child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap_1()
                .overflow_hidden()
                .on_press(move || {
                    let id = tab_sig.with_untracked(|t| t.id.clone());
                    store.active_tab_id.set(id);
                })
                .child(when(
                    move || tab_sig.with(|t| t.pinned),
                    move || ui_icon(IconId::Pin, palette_fn, icon_mode_fn, "primary", || 13.0),
                ))
                .child(dynamic(move || {
                    tab_sig.with(|t| t.group.clone()).map(|grp| {
                        view()
                            .px(px(4.0))
                            .py(px(1.0))
                            .rounded_sm()
                            .bg(move || theme().primary.opacity(0.22))
                            .child(text(grp).text_xs().text_color(move || theme().primary))
                    })
                }))
                .child(
                    text(move || {
                        let tab = tab_sig.get();
                        if tab.pinned {
                            SharedString::from(tab.title.chars().take(2).collect::<String>())
                        } else {
                            SharedString::from(tab.title)
                        }
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .text_color(move || {
                        let style = store.settings.with(|st| st.appearance.tab_bar_style);
                        if is_active() && matches!(style, TabBarStyle::IndigoTrack) {
                            theme().primary_foreground
                        } else if is_active() {
                            theme().foreground
                        } else {
                            theme().muted_foreground
                        }
                    }),
                ),
        )
        // Playing audio / mute toggle indicator
        .child(when(
            move || tab_sig.with(|t| t.playing_audio),
            move || {
                button()
                    .accessibility_label("Toggle tab audio mute")
                    .on_press(move || {
                        let id = tab_sig.with_untracked(|t| t.id.clone());
                        store.toggle_mute_tab(&id);
                    })
                    .flex_shrink_0()
                    .w(px(20.0))
                    .h(px(20.0))
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .hover(|s| s.bg(move || theme().muted))
                    .child(dynamic(move || {
                        let muted = tab_sig.with(|t| t.muted);
                        let icon = if muted {
                            IconId::VolumeMute
                        } else {
                            IconId::VolumeHigh
                        };
                        ui_icon(icon, palette_fn, icon_mode_fn, "foreground", || 14.0)
                    }))
            },
        ))
        // Always-visible close tab icon button on every non-pinned opened tab
        .child(when(
            move || !tab_sig.with(|t| t.pinned),
            move || {
                button()
                    .accessibility_label(move || Some(store.tr("tabs.close_tab")))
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
                                text(move || {
                                    SharedString::from(format!(
                                        "{} (Ctrl+W)",
                                        store.tr("tabs.close_tab")
                                    ))
                                })
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().popover_foreground),
                            ),
                    )
                    .on_press(move || {
                        let id = tab_sig.with_untracked(|t| t.id.clone());
                        store.close_tab(&id);
                    })
                    .flex_shrink_0()
                    .w(px(20.0))
                    .h(px(20.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .transition_colors()
                    .duration(MOTION_INSTANT_MS)
                    .hover(|s| s.bg(move || theme().muted))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                    .child(dynamic(move || {
                        let style = store.settings.with(|st| st.appearance.tab_bar_style);
                        let token = if is_active() && matches!(style, TabBarStyle::IndigoTrack) {
                            "primary-foreground"
                        } else if is_active() {
                            "foreground"
                        } else {
                            "muted-foreground"
                        };
                        icon_svg(IconId::CloseSmall, palette_fn, token, 13.0)
                    }))
            },
        ))
}

fn caption_button(store: AppStore, role: CaptionRole) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let role_color = move || {
        theme()
            .color(role.token_key())
            .unwrap_or_else(|| theme().destructive)
    };

    view()
        .window_control(role.control())
        .items_center()
        .justify_center()
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .style_with(move |s| {
            let (geom, box_style, policy) = store.settings.with(|st| {
                (
                    st.appearance.caption_geometry,
                    st.appearance.caption_box_style,
                    st.appearance.caption_color_policy,
                )
            });

            let (w_px, h_px, radius_px) = match (geom, box_style) {
                (_, CaptionBoxStyle::WideBoxed) => (40.0, 24.0, 5.0),
                (CaptionGeometry::AtelierKeycap, _) | (_, CaptionBoxStyle::CompactBoxed) => {
                    (26.0, 24.0, 5.0)
                }
                (CaptionGeometry::BoldPrecision, CaptionBoxStyle::NoBoxes) => (34.0, 26.0, 4.0),
                (CaptionGeometry::PrecisionMiter, CaptionBoxStyle::NoBoxes) => (32.0, 26.0, 4.0),
            };

            let sized = s.w(px(w_px)).h(px(h_px)).rounded(px(radius_px));
            let boxed = match box_style {
                CaptionBoxStyle::NoBoxes => sized,
                CaptionBoxStyle::CompactBoxed | CaptionBoxStyle::WideBoxed => {
                    sized.border_1().border_color(move || theme().border)
                }
            };

            match policy {
                CaptionColorPolicy::CloseHoverOnly
                | CaptionColorPolicy::ColorOnHover
                | CaptionColorPolicy::PureLinework => boxed.bg(AdaptiveColor::TRANSPARENT),
                CaptionColorPolicy::AlwaysOn => boxed.bg(role_color),
                CaptionColorPolicy::LuminousOutlined => boxed
                    .bg(AdaptiveColor::TRANSPARENT)
                    .border_1()
                    .border_color(role_color),
                CaptionColorPolicy::FrostedTinted => boxed.bg(move || role_color().opacity(0.16)),
            }
        })
        .hover(move |h| {
            h.bg(move || {
                let policy = store.settings.with(|st| st.appearance.caption_color_policy);
                match policy {
                    CaptionColorPolicy::CloseHoverOnly => {
                        if matches!(role, CaptionRole::Close) {
                            role_color()
                        } else {
                            theme().accent
                        }
                    }
                    CaptionColorPolicy::ColorOnHover | CaptionColorPolicy::AlwaysOn => role_color(),
                    CaptionColorPolicy::LuminousOutlined => role_color().opacity(0.2),
                    CaptionColorPolicy::PureLinework => theme().accent,
                    CaptionColorPolicy::FrostedTinted => role_color().opacity(0.32),
                }
            })
        })
        .child(dynamic(move || {
            let policy = store.settings.with(|st| st.appearance.caption_color_policy);
            let token_key = match policy {
                CaptionColorPolicy::PureLinework | CaptionColorPolicy::LuminousOutlined => {
                    role.token_key()
                }
                CaptionColorPolicy::AlwaysOn => match role {
                    CaptionRole::Close => "primary-foreground",
                    CaptionRole::Minimize | CaptionRole::Maximize => "foreground",
                },
                _ => "foreground",
            };
            icon_svg(role.icon(), palette_fn, token_key, 14.0)
        }))
}

/// Renders the floating title bar popovers (Workspace/Profile Switcher and Tab List `[v]` menu).
pub(crate) fn title_bar_popovers(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    view()
        // Profile / Workspace popover
        .child(when(
            move || store.profile_menu_open.get(),
            move || {
                overlay().child(
                    view()
                        .absolute()
                        .top(px(40.0))
                        .left(px(12.0))
                        .w(px(304.0))
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().popover)
                        .child(
                            view()
                                .w_full()
                                .px_3()
                                .pt_3()
                                .pb_2()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    text(move || store.tr("profiles.title"))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .number_of_lines(1u32)
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().popover_foreground),
                                )
                                .child(
                                    button()
                                        .accessibility_label("Close profile menu")
                                        .on_press(move || store.profile_menu_open.set(false))
                                        .p_1()
                                        .rounded_sm()
                                        .hover(|s| s.bg(move || theme().accent))
                                        .child(icon_svg(
                                            IconId::CloseSmall,
                                            palette_fn,
                                            "muted-foreground",
                                            15.0,
                                        )),
                                ),
                        )
                        .child(ui_separator())
                        .child(
                            scroll().w_full().max_h(px(280.0)).child(
                                view().w_full().pl_3().pr(px(16.0)).py_2().gap_1().child(each(
                                    move || store.profiles.get(),
                                    |p| p.id.as_str().to_owned(),
                                    move |prof_sig, _| {
                                        let pid = prof_sig.with_untracked(|p| p.id.clone());
                                        let is_cur =
                                            computed(move || store.active_profile_id.get() == pid);
                                        button()
                                            .on_press(move || {
                                                let id = prof_sig.with_untracked(|p| p.id.clone());
                                                store.switch_profile(id);
                                                store.profile_menu_open.set(false);
                                            })
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .w_full()
                                            .px_2()
                                            .py_2()
                                            .rounded(move || theme().radius)
                                            .bg(move || {
                                                if is_cur.get() {
                                                    theme().accent
                                                } else {
                                                    AdaptiveColor::TRANSPARENT
                                                }
                                            })
                                            .hover(|s| s.bg(move || theme().accent))
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        view().w(px(8.0)).h(px(8.0)).rounded_full().bg(
                                                            move || {
                                                                let hex = prof_sig.with(|p| {
                                                                    p.badge_color_hex.clone()
                                                                });
                                                                adaptive_color_from_hex(&hex, 1.0)
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        text(move || {
                                                            SharedString::from(prof_sig.get().name)
                                                        })
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .text_sm()
                                                        .number_of_lines(1u32)
                                                        .text_color(move || {
                                                            theme().popover_foreground
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(dynamic(move || {
                                                        if prof_sig.with(|p| p.is_local_media()) {
                                                            ui_badge("Local", BadgeTone::Success)
                                                                .into_element()
                                                        } else {
                                                            ui_badge("Online", BadgeTone::Neutral)
                                                                .into_element()
                                                        }
                                                    }))
                                                    .child(when(
                                                        move || is_cur.get(),
                                                        || ui_badge("Active", BadgeTone::Primary),
                                                    )),
                                            )
                                    },
                                )),
                            ),
                        )
                        .child(when(
                            move || {
                                !store.settings.with(|s| s.parental.lock_profile_management)
                                    || store.parental_unlocked.get()
                            },
                            move || {
                                view()
                                    .w_full()
                                    .child(ui_separator())
                                    .child(
                                        view()
                                            .w_full()
                                            .p_3()
                                            .gap_2()
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        text("New workspace")
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                theme().muted_foreground
                                                            }),
                                                    )
                                                    .child(
                                                        view()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(ui_pill_toggle(
                                                                "Online",
                                                                move || {
                                                                    if store.new_profile_kind.get()
                                                                        == WorkspaceKind::Online
                                                                    {
                                                                        PillState::Selected
                                                                    } else {
                                                                        PillState::Inactive
                                                                    }
                                                                },
                                                                move || {
                                                                    store
                                                                        .new_profile_kind
                                                                        .set(WorkspaceKind::Online);
                                                                },
                                                            ))
                                                            .child(ui_pill_toggle(
                                                                "Local",
                                                                move || {
                                                                    if store.new_profile_kind.get()
                                                                        == WorkspaceKind::LocalMedia
                                                                    {
                                                                        PillState::Selected
                                                                    } else {
                                                                        PillState::Inactive
                                                                    }
                                                                },
                                                                move || {
                                                                    store.new_profile_kind.set(
                                                                        WorkspaceKind::LocalMedia,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        ui_input(
                                                            store.new_profile_name,
                                                            "New workspace profile...".to_owned(),
                                                            move |_| {
                                                                store.create_workspace_with_kind(
                                                                    store
                                                                        .new_profile_kind
                                                                        .get_untracked(),
                                                                );
                                                            },
                                                        )
                                                        .flex_1(),
                                                    )
                                                    .child(ui_button(
                                                        "Add",
                                                        ButtonVariant::Primary,
                                                        ControlSize::Sm,
                                                        move || {
                                                            store.create_workspace_with_kind(
                                                                store
                                                                    .new_profile_kind
                                                                    .get_untracked(),
                                                            );
                                                        },
                                                    )),
                                            ),
                                    )
                            },
                        )),
                )
            },
        ))
        // Tab List [v] popover
        .child(when(
            move || store.tab_list_open.get(),
            move || {
                overlay().child(
                    view()
                        .absolute()
                        .top(px(40.0))
                        .right(px(16.0))
                        .w(px(300.0))
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().popover)
                        .child(
                            view()
                                .w_full()
                                .px_3()
                                .pt_3()
                                .pb_2()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    text(move || {
                                        let count = store.tabs.with(Vec::len).to_string();
                                        store.tr_with(
                                            "tabs.tab_list_title",
                                            &[("count", count.as_str())],
                                        )
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .number_of_lines(1u32)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().popover_foreground),
                                )
                                .child(
                                    button()
                                        .accessibility_label("Close tab list")
                                        .on_press(move || store.tab_list_open.set(false))
                                        .p_1()
                                        .rounded_sm()
                                        .hover(|s| s.bg(move || theme().accent))
                                        .child(icon_svg(
                                            IconId::CloseSmall,
                                            palette_fn,
                                            "muted-foreground",
                                            15.0,
                                        )),
                                ),
                        )
                        .child(ui_separator())
                        .child(
                            scroll().w_full().max_h(px(320.0)).child(
                                view().w_full().pl_3().pr(px(16.0)).py_2().gap_1().child(each(
                                    move || store.tabs.get(),
                                    |t: &WorkspaceTab| t.id.as_str().to_owned(),
                                    move |tab_sig, _| {
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .px_2()
                                            .py_1()
                                            .rounded(move || theme().radius)
                                            .hover(|s| s.bg(move || theme().accent))
                                            .child(
                                                button()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .on_press(move || {
                                                        let id =
                                                            tab_sig.with_untracked(|t| t.id.clone());
                                                        store.active_tab_id.set(id);
                                                        store.tab_list_open.set(false);
                                                    })
                                                    .child(
                                                        text(move || {
                                                            SharedString::from(tab_sig.get().title)
                                                        })
                                                        .w_full()
                                                        .truncate()
                                                        .text_sm()
                                                        .number_of_lines(1u32)
                                                        .text_color(move || {
                                                            theme().popover_foreground
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                button()
                                                    .on_press(move || {
                                                        let id =
                                                            tab_sig.with_untracked(|t| t.id.clone());
                                                        store.toggle_pin_tab(&id);
                                                    })
                                                    .flex_shrink_0()
                                                    .px_1()
                                                    .rounded_sm()
                                                    .hover(|s| s.bg(move || theme().muted))
                                                    .child(
                                                        text(move || {
                                                            if tab_sig.with(|t| t.pinned) {
                                                                "Unpin"
                                                            } else {
                                                                "Pin"
                                                            }
                                                        })
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                    ),
                                            )
                                            .child(when(
                                                move || !tab_sig.with(|t| t.pinned),
                                                move || {
                                                    button()
                                                        .accessibility_label(move || {
                                                            Some(store.tr("tabs.close_tab"))
                                                        })
                                                        .on_press(move || {
                                                            let id = tab_sig
                                                                .with_untracked(|t| t.id.clone());
                                                            store.close_tab(&id);
                                                        })
                                                        .flex_shrink_0()
                                                        .w(px(22.0))
                                                        .h(px(22.0))
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded_full()
                                                        .hover(|s| s.bg(move || theme().muted))
                                                        .child(icon_svg(
                                                            IconId::CloseSmall,
                                                            palette_fn,
                                                            "muted-foreground",
                                                            13.0,
                                                        ))
                                                },
                                            ))
                                    },
                                )),
                            ),
                        )
                        .child(ui_separator())
                        .child(
                            view()
                                .w_full()
                                .p_3()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    move || store.tr("tabs.duplicate_tab"),
                                    ButtonVariant::Secondary,
                                    ControlSize::Sm,
                                    move || {
                                        store.duplicate_active_tab();
                                        store.tab_list_open.set(false);
                                    },
                                ))
                                .child(ui_button(
                                    move || store.tr("tabs.reopen_closed_tab"),
                                    ButtonVariant::Outline,
                                    ControlSize::Sm,
                                    move || {
                                        store.reopen_closed_tab();
                                        store.tab_list_open.set(false);
                                    },
                                ))
                                .child(when(
                                    move || store.tabs.with(|ts| ts.len() > 1),
                                    move || {
                                        ui_button(
                                            "Close Others",
                                            ButtonVariant::Outline,
                                            ControlSize::Sm,
                                            move || {
                                                let cur = store.active_tab_id.get_untracked();
                                                store.close_other_tabs(&cur);
                                                store.tab_list_open.set(false);
                                            },
                                        )
                                    },
                                ))
                                .child(ui_button(
                                    "New Window",
                                    ButtonVariant::Ghost,
                                    ControlSize::Sm,
                                    move || {
                                        store.spawn_new_window();
                                        store.tab_list_open.set(false);
                                    },
                                )),
                        ),
                )
            },
        ))
}
