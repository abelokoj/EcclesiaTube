//! Persistent docked & scroll-activated Sticky Mini-Player (`Small`/`Medium`/`Large`,
//! configurable corner with RTL mirroring) and detached floating aspect-locked `16:9`
//! Picture-in-Picture OS window.

use ecclesia_tube_core::{
    MiniPlayerCorner, MuteMode, PlaybackState, PlayerEngineKind, ViewingMode,
};
use ecclesia_tube_player_win::VIDEO_SURFACE_COMPONENT_NAME;
use nsh_base::{SliderValue, button, slider, theme};
use nsh_core::JsonValue;
use nsh_core::desktop::{
    ResizeEdge, TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowKind,
    WindowLevel, WindowPosition, Workspaces,
};
use nsh_core::element::desktop::{current_window, window as desktop_window};
use nsh_core::prelude::*;

use crate::app_icon::refresh_open_window_icons;
use crate::state::{AppRoute, AppStore};
use crate::ui::components::{ControlSize, format_duration, ui_icon_button};
use crate::ui::i18n::is_rtl;
use crate::ui::icons::{IconId, icon_svg};

/// Renders the docked corner Mini-Player when active outside Watch, OR the Scroll-Activated
/// Sticky Mini-Player when scrolling down into Description/Comments on the Watch page.
pub(crate) fn docked_mini_player(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    when(
        move || {
            let has_video = store.watch_video.with(Option::is_some);
            if !has_video {
                return false;
            }
            if matches!(store.viewing_mode.get(), ViewingMode::Fullscreen) {
                return false;
            }
            let on_watch = matches!(store.current_route(), AppRoute::Watch(_));
            if on_watch {
                let scroll_enabled = store
                    .settings
                    .with(|s| s.player.enhancements.scroll_mini_player.enabled);
                scroll_enabled && store.watch_scrolled_past_stage.get()
            } else {
                store.mini_player_open.get()
            }
        },
        move || {
            let rtl = is_rtl(store.locale.get());
            let (corner, size_tier) = store.settings.with(|s| {
                (
                    s.player.enhancements.scroll_mini_player.corner,
                    s.player.enhancements.scroll_mini_player.size,
                )
            });
            let (stage_w, stage_h) = size_tier.dimensions_px();
            let on_watch = matches!(store.current_route(), AppRoute::Watch(_));
            let drawer_clearance = if on_watch && store.context_drawer_open.get() {
                store.context_drawer_width_px.get() + 20.0
            } else {
                16.0
            };

            let effective_corner = if rtl {
                match corner {
                    MiniPlayerCorner::BottomRight => MiniPlayerCorner::BottomLeft,
                    MiniPlayerCorner::BottomLeft => MiniPlayerCorner::BottomRight,
                    MiniPlayerCorner::TopRight => MiniPlayerCorner::TopLeft,
                    MiniPlayerCorner::TopLeft => MiniPlayerCorner::TopRight,
                }
            } else {
                corner
            };

            let mut container = view()
                .absolute()
                .w(px(stage_w as f32))
                .rounded_xl()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .overflow_hidden();

            container = match effective_corner {
                MiniPlayerCorner::BottomRight => container.bottom_4().right(px(drawer_clearance)),
                MiniPlayerCorner::BottomLeft => container.bottom_4().left_4(),
                MiniPlayerCorner::TopRight => container.top(px(96.0)).right(px(drawer_clearance)),
                MiniPlayerCorner::TopLeft => container.top(px(96.0)).left_4(),
            };

            container
                // Pure #000000 16:9 video preview stage with thumbnail backdrop + active boost/speed chip
                .child(
                    view()
                        .w_full()
                        .h(px((stage_h as f32).min(210.0)))
                        .bg(move || {
                            theme()
                                .color("video-stage")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                        })
                        .items_center()
                        .justify_center()
                        .relative()
                        .overflow_hidden()
                        .child(dynamic(move || {
                            store
                                .watch_video
                                .with(|v| v.as_ref().and_then(|d| d.summary.thumbnail_url.clone()))
                                .map(|url| {
                                    image(url)
                                        .absolute()
                                        .inset_0()
                                        .w_full()
                                        .h_full()
                                        .object_fit(ResizeMode::Cover)
                                })
                        }))
                        // Top-left active enhancement pill (when boost or non-1x speed is active)
                        .child(dynamic(move || {
                            let rate = store.playback.with(|p| p.playback_rate);
                            let (boost_on, gain) = store.settings.with(|s| {
                                (
                                    s.player.enhancements.audio.boost_enabled,
                                    s.player.enhancements.audio.volume_boost,
                                )
                            });
                            let mut parts = Vec::new();
                            if boost_on && gain > 1.01 {
                                parts.push(format!("{gain:.1}x"));
                            }
                            if (rate - 1.0).abs() > 0.01 {
                                parts.push(format!("{rate:.2}x"));
                            }
                            (!parts.is_empty()).then(|| {
                                view()
                                    .absolute()
                                    .top_2()
                                    .left_2()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(move || {
                                        theme()
                                            .color("hud-scrim")
                                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                                            .opacity(0.84)
                                    })
                                    .child(
                                        text(parts.join(" | "))
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .tabular_nums()
                                            .text_color(move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                            }),
                                    )
                            })
                        }))
                        .child(
                            button()
                                .accessibility_label("Play or pause mini-player")
                                .on_press(move || store.toggle_play_pause())
                                .w(px(46.0))
                                .h(px(46.0))
                                .rounded_full()
                                .bg(move || {
                                    theme()
                                        .color("hud-scrim")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.86)
                                })
                                .items_center()
                                .justify_center()
                                .child(dynamic(move || {
                                    let playing = store
                                        .playback
                                        .with(|p| matches!(p.state, PlaybackState::Playing));
                                    icon_svg(
                                        if playing { IconId::Pause } else { IconId::Play },
                                        palette_fn,
                                        "hud-foreground",
                                        24.0,
                                    )
                                })),
                        )
                        .child(
                            view()
                                .absolute()
                                .bottom_2()
                                .right_2()
                                .px_2()
                                .py(px(2.0))
                                .rounded_sm()
                                .bg(move || {
                                    theme()
                                        .color("hud-scrim")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.86)
                                })
                                .child(
                                    text(move || {
                                        let pos = format_duration(
                                            store.playback_pos_secs.get().max(0.0) as u64,
                                        );
                                        let dur = format_duration(
                                            store.playback_duration_secs.get().unwrap_or(0.0)
                                                as u64,
                                        );
                                        SharedString::from(format!("{pos} / {dur}"))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                                ),
                        ),
                )
                // 3 px watched progress rail along the video/footer seam
                .child(
                    view()
                        .w_full()
                        .h(px(3.0))
                        .bg(move || {
                            theme()
                                .color("progress-track")
                                .unwrap_or_else(|| theme().muted)
                        })
                        .child(view().h_full().style_with(move |s| {
                            let pos = store.playback_pos_secs.get();
                            let dur = store.playback_duration_secs.get().unwrap_or(1.0).max(1.0);
                            let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                            s.w(relative(pct)).bg(move || {
                                theme()
                                    .color("progress-watched")
                                    .unwrap_or_else(|| theme().primary)
                            })
                        })),
                )
                // Title + channel + quick actions footer
                .child(
                    view()
                        .px(px(10.0))
                        .py_2()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    text(move || {
                                        store.watch_video.with(|v| {
                                            SharedString::from(
                                                v.as_ref()
                                                    .map(|d| d.summary.title.clone())
                                                    .unwrap_or_default(),
                                            )
                                        })
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .number_of_lines(1u32)
                                    .text_color(move || theme().popover_foreground),
                                )
                                .child(
                                    text(move || {
                                        store.watch_video.with(|v| {
                                            SharedString::from(
                                                v.as_ref()
                                                    .map(|d| d.summary.channel_name.clone())
                                                    .unwrap_or_default(),
                                            )
                                        })
                                    })
                                    .text_xs()
                                    .number_of_lines(1u32)
                                    .text_color(move || theme().muted_foreground),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(ui_icon_button(
                                    IconId::SkipBack,
                                    "Seek back 10s",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.seek_by(-10.0),
                                ))
                                .child(ui_icon_button(
                                    IconId::SkipForward,
                                    "Seek forward 10s",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.seek_by(10.0),
                                ))
                                .child(ui_icon_button(
                                    IconId::WindowMaximize,
                                    "Return to Watch video stage",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || {
                                        if matches!(store.current_route(), AppRoute::Watch(_)) {
                                            store.scroll_watch_to_top();
                                            store.mini_player_open.set(false);
                                        } else if let Some(vid) =
                                            store.watch_video.with_untracked(|v| {
                                                v.as_ref().map(|d| d.summary.id.clone())
                                            })
                                        {
                                            store.mini_player_open.set(false);
                                            store.navigate(AppRoute::Watch(vid));
                                        }
                                    },
                                ))
                                .child(ui_icon_button(
                                    IconId::PictureInPicture,
                                    "Detach floating 16:9 PiP window",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || {
                                        store.mini_player_open.set(false);
                                        store.watch_scrolled_past_stage.set(false);
                                        store.pip_window_open.set(true);
                                    },
                                ))
                                .child(ui_icon_button(
                                    IconId::CloseSmall,
                                    "Close mini-player",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || {
                                        store.mini_player_open.set(false);
                                        store.watch_scrolled_past_stage.set(false);
                                    },
                                )),
                        ),
                )
        },
    )
}

/// Renders the detached floating resizable aspect-locked `16:9` Picture-in-Picture OS window.
pub(crate) fn floating_pip_window(store: AppStore) -> impl IntoElement {
    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.controls = TitleBarControls::App;
    tb.height = Some(px(28.0));

    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(tb);
    attrs.aspect_ratio = Some(Some(16.0 / 9.0));
    attrs.level = Some(WindowLevel::Floating);
    attrs.workspaces = Some(Workspaces::All);
    attrs.resizable = Some(true);
    attrs.minimizable = Some(false);
    attrs.maximizable = Some(false);
    attrs.min_size = Some(Some(size(px(280.0), px(158.0))));
    attrs.max_size = Some(Some(size(px(1920.0), px(1080.0))));

    desktop_window()
        .id("ecclesia-pip")
        .kind(WindowKind::Normal)
        .title("Ecclesia Tube - Picture-in-Picture")
        .default_size(size(px(480.0), px(270.0)))
        .default_position(WindowPosition::Center)
        .attributes(attrs)
        .open(move || store.pip_window_open.get())
        .on_open_change(move |ev| {
            store.pip_window_open.set(ev.open);
        })
        .content(move || {
            refresh_open_window_icons();
            let icon_applied = std::rc::Rc::new(std::cell::Cell::new(false));
            effect(move || {
                if !icon_applied.get() && current_window().state().is_some() {
                    icon_applied.set(true);
                    refresh_open_window_icons();
                }
            });
            floating_pip_surface(store)
        })
}

/// Renders the live Direct2D video stage, inset draggable HUD controls, `3 px` bottom progress
/// rail, and all 8 native OS `.window_resize(ResizeEdge::...)` hit strips + visible bottom-right
/// resize grip for the popped-out floating Picture-in-Picture window.
pub(crate) fn floating_pip_surface(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let engine_memo = computed(move || store.playback.with(|p| p.engine));
    let show_native_surface = computed(move || {
        store.libmpv_available.get() && !matches!(engine_memo.get(), PlayerEngineKind::External)
    });
    let playing_memo = computed(move || {
        store
            .playback
            .with(|p| matches!(p.state, PlaybackState::Playing))
    });
    let muted_memo = computed(move || store.playback.with(|p| matches!(p.mute, MuteMode::Muted)));
    let volume_memo = computed(move || store.playback.with(|p| f64::from(p.volume)));
    let rate_memo = computed(move || store.playback.with(|p| p.playback_rate));
    let pip_speed_open = signal(false);
    let clock_memo = computed(move || {
        (
            store.playback_pos_secs.get().max(0.0) as u64,
            store.playback_duration_secs.get().unwrap_or(0.0).max(0.0) as u64,
        )
    });

    view()
        .flex_1()
        .w_full()
        .h_full()
        .relative()
        .overflow_hidden()
        .bg(move || {
            theme()
                .color("video-stage")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
        })
        // Layer 1: Live pure-native Direct2D libmpv video surface (pass-through so window drag
        // and all 8 native resize borders always win hit-testing cleanly).
        .child(
            view()
                .absolute()
                .inset_0()
                .w_full()
                .h_full()
                .child(dynamic(move || {
                    if show_native_surface.get() {
                        return view()
                            .flex_1()
                            .w_full()
                            .h_full()
                            .relative()
                            .child(
                                native(VIDEO_SURFACE_COMPONENT_NAME)
                                    .prop("interactive", || JsonValue::Bool(false))
                                    .prop("wheelEnabled", || JsonValue::Bool(false))
                                    .w_full()
                                    .h_full(),
                            )
                            .child(when(
                                move || store.audio_only.get(),
                                move || {
                                    view()
                                        .absolute()
                                        .inset_0()
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            theme()
                                                .color("video-stage")
                                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                                .opacity(0.90)
                                        })
                                        .child(icon_svg(
                                            IconId::AudioOnly,
                                            palette_fn,
                                            "hud-foreground",
                                            32.0,
                                        ))
                                },
                            ))
                            .into_element();
                    }
                    view()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .relative()
                        .child(dynamic(move || {
                            store
                                .watch_video
                                .with(|v| v.as_ref().and_then(|d| d.summary.thumbnail_url.clone()))
                                .map(|url| {
                                    image(url)
                                        .absolute()
                                        .inset_0()
                                        .w_full()
                                        .h_full()
                                        .object_fit(ResizeMode::Cover)
                                })
                        }))
                        .into_element()
                })),
        )
        // Layer 2: Inset draggable HUD overlay (leaves 8 px perimeter free for OS resize edges).
        .child(
            view()
                .absolute()
                .inset(px(8.0))
                .window_drag(true)
                .justify_between()
                .p_2()
                // Top floating bar: Back-to-Tab on top-left, title chip, Close X on top-right
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            view().window_drag(false).child(
                                button()
                                    .accessibility_label("Return to Watch")
                                    .on_press(move || {
                                        store.pip_window_open.set(false);
                                        if !matches!(store.current_route(), AppRoute::Watch(_))
                                            && let Some(vid) =
                                                store.watch_video.with_untracked(|v| {
                                                    v.as_ref().map(|d| d.summary.id.clone())
                                                })
                                        {
                                            store.navigate(AppRoute::Watch(vid));
                                        }
                                        store.focus_main_window();
                                    })
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_md()
                                    .bg(move || {
                                        theme()
                                            .color("hud-scrim")
                                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                                            .opacity(0.82)
                                    })
                                    .hover(|s| {
                                        s.bg(move || {
                                            theme()
                                                .color("hud-scrim")
                                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                                .opacity(0.95)
                                        })
                                    })
                                    .items_center()
                                    .justify_center()
                                    .child(icon_svg(
                                        IconId::BackToTab,
                                        palette_fn,
                                        "hud-foreground",
                                        16.0,
                                    )),
                            ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .px_2()
                                .py(px(3.0))
                                .rounded_md()
                                .bg(move || {
                                    theme()
                                        .color("hud-scrim")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.72)
                                })
                                .child(
                                    text(move || {
                                        store.watch_video.with(|v| {
                                            SharedString::from(
                                                v.as_ref()
                                                    .map(|d| d.summary.title.clone())
                                                    .unwrap_or_else(|| {
                                                        "Picture-in-Picture".to_owned()
                                                    }),
                                            )
                                        })
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .number_of_lines(1u32)
                                    .truncate()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                                ),
                        )
                        .child(
                            view().window_drag(false).child(
                                button()
                                    .accessibility_label("Close Picture-in-Picture")
                                    .on_press(move || store.pip_window_open.set(false))
                                    .w(px(30.0))
                                    .h(px(30.0))
                                    .rounded_md()
                                    .bg(move || {
                                        theme()
                                            .color("hud-scrim")
                                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                                            .opacity(0.82)
                                    })
                                    .hover(|s| s.bg(move || theme().destructive))
                                    .items_center()
                                    .justify_center()
                                    .child(icon_svg(
                                        IconId::CloseSmall,
                                        palette_fn,
                                        "hud-foreground",
                                        16.0,
                                    )),
                            ),
                        ),
                )
                // Bottom sleek Cinema Modern PiP HUD: optional Speed popover, scrub bar, and
                // single-row controls (`cur / dur` | `-5s / Play / +5s` | Volume + Speed + Fullscreen)
                .child(
                    view()
                        .gap_1()
                        .pr(px(22.0))
                        .child(when(
                            move || pip_speed_open.get(),
                            move || {
                                view()
                                    .w_full()
                                    .flex_row()
                                    .justify_end()
                                    .window_drag(false)
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_1()
                                            .px_2()
                                            .py_1()
                                            .rounded_lg()
                                            .bg(move || {
                                                theme()
                                                    .color("hud-scrim")
                                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                                    .opacity(0.92)
                                            })
                                            .children([0.5_f32, 0.75, 1.0, 1.25, 1.5, 2.0].map(
                                                move |preset| {
                                                    let label = if (preset - 1.0).abs() < 0.01 {
                                                        "1x".to_owned()
                                                    } else if (preset - 2.0).abs() < 0.01 {
                                                        "2x".to_owned()
                                                    } else {
                                                        format!("{preset}x")
                                                    };
                                                    let is_cur = move || {
                                                        (rate_memo.get() - preset).abs() < 0.02
                                                    };
                                                    button()
                                                        .on_press(move || {
                                                            store.set_playback_rate(preset);
                                                            pip_speed_open.set(false);
                                                        })
                                                        .px_2()
                                                        .py(px(3.0))
                                                        .rounded_sm()
                                                        .bg(move || {
                                                            if is_cur() {
                                                                theme().primary
                                                            } else {
                                                                AdaptiveColor::TRANSPARENT
                                                            }
                                                        })
                                                        .hover(|s| {
                                                            s.bg(move || {
                                                                theme()
                                                                    .color("hud-foreground")
                                                                    .unwrap_or_else(|| {
                                                                        theme().primary_foreground
                                                                    })
                                                                    .opacity(0.22)
                                                            })
                                                        })
                                                        .child(
                                                            text(label)
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .tabular_nums()
                                                                .text_color(move || {
                                                                    theme()
                                                                        .color("hud-foreground")
                                                                        .unwrap_or_else(|| {
                                                                            theme()
                                                                                .primary_foreground
                                                                        })
                                                                }),
                                                        )
                                                },
                                            )),
                                    )
                            },
                        ))
                        .child(render_pip_seekbar(store))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_2()
                                .py(px(4.0))
                                .rounded_lg()
                                .bg(move || {
                                    theme()
                                        .color("hud-scrim")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.84)
                                })
                                // Left: current / duration tabular timestamp
                                .child(
                                    text(move || {
                                        let (pos_s, dur_s) = clock_memo.get();
                                        SharedString::from(format!(
                                            "{} / {}",
                                            format_duration(pos_s),
                                            format_duration(dur_s),
                                        ))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                                )
                                // Center: -5s / Play-Pause / +5s transport cluster
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .window_drag(false)
                                        .child(
                                            button()
                                                .accessibility_label("Seek backward 5 seconds")
                                                .on_press(move || store.seek_by(-5.0))
                                                .w(px(28.0))
                                                .h(px(28.0))
                                                .rounded_full()
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.18)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg(
                                                    IconId::SkipBack,
                                                    palette_fn,
                                                    "hud-foreground",
                                                    15.0,
                                                )),
                                        )
                                        .child(
                                            button()
                                                .accessibility_label("Play or pause PiP")
                                                .on_press(move || store.toggle_play_pause())
                                                .w(px(30.0))
                                                .h(px(30.0))
                                                .rounded_full()
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.22)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(dynamic(move || {
                                                    icon_svg(
                                                        if playing_memo.get() {
                                                            IconId::Pause
                                                        } else {
                                                            IconId::Play
                                                        },
                                                        palette_fn,
                                                        "hud-foreground",
                                                        18.0,
                                                    )
                                                })),
                                        )
                                        .child(
                                            button()
                                                .accessibility_label("Seek forward 5 seconds")
                                                .on_press(move || store.seek_by(5.0))
                                                .w(px(28.0))
                                                .h(px(28.0))
                                                .rounded_full()
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.18)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg(
                                                    IconId::SkipForward,
                                                    palette_fn,
                                                    "hud-foreground",
                                                    15.0,
                                                )),
                                        ),
                                )
                                // Right: Mute + inline Volume slider + Speed popover + Fullscreen
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .window_drag(false)
                                        .child(
                                            button()
                                                .accessibility_label("Toggle PiP mute")
                                                .on_press(move || store.toggle_mute())
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_full()
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.18)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(dynamic(move || {
                                                    icon_svg(
                                                        if muted_memo.get() {
                                                            IconId::VolumeMute
                                                        } else {
                                                            IconId::VolumeHigh
                                                        },
                                                        palette_fn,
                                                        "hud-foreground",
                                                        15.0,
                                                    )
                                                })),
                                        )
                                        .child(
                                            view().w(px(56.0)).child(
                                                slider()
                                                    .value(move || {
                                                        Some(SliderValue::Single(volume_memo.get()))
                                                    })
                                                    .min(0.0)
                                                    .max(1.0)
                                                    .step(0.05)
                                                    .accessibility_label("PiP volume")
                                                    .on_change(move |next: &SliderValue| {
                                                        store.set_volume(next.start() as f32);
                                                    })
                                                    .w_full()
                                                    .track_style(|s| {
                                                        s.h(px(16.0)).w_full().justify_center()
                                                    })
                                                    .indicator_style(|s| {
                                                        s.h(px(3.0)).w_full().rounded_full().bg(
                                                            move || {
                                                                theme()
                                                                    .color("hud-foreground")
                                                                    .unwrap_or_else(|| {
                                                                        theme().primary_foreground
                                                                    })
                                                                    .opacity(0.32)
                                                            },
                                                        )
                                                    })
                                                    .range_style(|s| {
                                                        s.h_full().rounded_full().bg(move || {
                                                            theme()
                                                                .color("hud-foreground")
                                                                .unwrap_or_else(|| {
                                                                    theme().primary_foreground
                                                                })
                                                        })
                                                    })
                                                    .thumb_style(|s| {
                                                        s.w(px(10.0)).h(px(10.0)).rounded_full().bg(
                                                            move || {
                                                                theme()
                                                                    .color("hud-foreground")
                                                                    .unwrap_or_else(|| {
                                                                        theme().primary_foreground
                                                                    })
                                                            },
                                                        )
                                                    }),
                                            ),
                                        )
                                        .child(
                                            button()
                                                .accessibility_label("PiP playback speed")
                                                .on_press(move || {
                                                    pip_speed_open.update(|v| *v = !*v);
                                                })
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_full()
                                                .bg(move || {
                                                    if pip_speed_open.get()
                                                        || (rate_memo.get() - 1.0).abs() > 0.02
                                                    {
                                                        theme().primary
                                                    } else {
                                                        AdaptiveColor::TRANSPARENT
                                                    }
                                                })
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.22)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg(
                                                    IconId::Speed,
                                                    palette_fn,
                                                    "hud-foreground",
                                                    15.0,
                                                )),
                                        )
                                        .child(
                                            button()
                                                .accessibility_label("Open in Fullscreen")
                                                .on_press(move || {
                                                    store.pip_window_open.set(false);
                                                    if !matches!(
                                                        store.current_route(),
                                                        AppRoute::Watch(_)
                                                    ) && let Some(vid) =
                                                        store.watch_video.with_untracked(|v| {
                                                            v.as_ref().map(|d| d.summary.id.clone())
                                                        })
                                                    {
                                                        store.navigate(AppRoute::Watch(vid));
                                                    }
                                                    store.focus_main_window();
                                                    if !store.is_fullscreen_untracked() {
                                                        store.toggle_fullscreen();
                                                    }
                                                })
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_full()
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.18)
                                                    })
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg(
                                                    IconId::Fullscreen,
                                                    palette_fn,
                                                    "hud-foreground",
                                                    14.0,
                                                )),
                                        ),
                                ),
                        ),
                ),
        )
        // Layer 4 (Topmost in hit-testing): All 8 native OS resize edges & corners + visible
        // bottom-right diagonal resize grip (returns HTTOP/HTBOTTOM/HTLEFT/HTRIGHT/HT*CORNER
        // directly to WM_NCHITTEST so Windows smoothly resizes with 16:9 aspect-ratio lock).
        .child(
            view()
                .absolute()
                .top_0()
                .left(px(16.0))
                .right(px(16.0))
                .h(px(8.0))
                .window_resize(ResizeEdge::Top)
                .cursor(Cursor::NsResize),
        )
        .child(
            view()
                .absolute()
                .bottom_0()
                .left(px(16.0))
                .right(px(26.0))
                .h(px(8.0))
                .window_resize(ResizeEdge::Bottom)
                .cursor(Cursor::NsResize),
        )
        .child(
            view()
                .absolute()
                .left_0()
                .top(px(16.0))
                .bottom(px(16.0))
                .w(px(8.0))
                .window_resize(ResizeEdge::Left)
                .cursor(Cursor::EwResize),
        )
        .child(
            view()
                .absolute()
                .right_0()
                .top(px(16.0))
                .bottom(px(26.0))
                .w(px(8.0))
                .window_resize(ResizeEdge::Right)
                .cursor(Cursor::EwResize),
        )
        .child(
            view()
                .absolute()
                .top_0()
                .left_0()
                .w(px(16.0))
                .h(px(16.0))
                .window_resize(ResizeEdge::TopLeft)
                .cursor(Cursor::NwseResize),
        )
        .child(
            view()
                .absolute()
                .top_0()
                .right_0()
                .w(px(16.0))
                .h(px(16.0))
                .window_resize(ResizeEdge::TopRight)
                .cursor(Cursor::NeswResize),
        )
        .child(
            view()
                .absolute()
                .bottom_0()
                .left_0()
                .w(px(16.0))
                .h(px(16.0))
                .window_resize(ResizeEdge::BottomLeft)
                .cursor(Cursor::NeswResize),
        )
        .child(
            view()
                .absolute()
                .bottom_0()
                .right_0()
                .w(px(26.0))
                .h(px(26.0))
                .window_resize(ResizeEdge::BottomRight)
                .cursor(Cursor::NwseResize)
                .label("Resize Picture-in-Picture window")
                .items_end()
                .justify_end()
                .p(px(5.0))
                .child(
                    view()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded_sm()
                        .bg(move || {
                            theme()
                                .color("hud-scrim")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                .opacity(0.65)
                        })
                        .items_center()
                        .justify_center()
                        .child(icon_svg(
                            IconId::ResizeCorner,
                            palette_fn,
                            "hud-foreground",
                            13.0,
                        )),
                ),
        )
}

/// Interactive click-anywhere & drag-to-scrub progress bar inside the floating PiP HUD, cleanly
/// cleared from the bottom `8 px` OS resize strip and bottom-right `26x26` corner resize grip.
fn render_pip_seekbar(store: AppStore) -> impl IntoElement {
    let bar_width = stored(0.0_f64);
    let drag_origin_x = stored(0.0_f64);
    let secs_at_x = move |x: f64| -> Option<f64> {
        let w = bar_width.get();
        if !w.is_finite() || w <= 1.0 {
            return None;
        }
        let rtl = is_rtl(store.locale.get_untracked());
        let frac = if rtl { 1.0 - (x / w) } else { x / w };
        let dur = store
            .playback_duration_secs
            .get_untracked()
            .unwrap_or(740.0)
            .max(1.0);
        Some(frac.clamp(0.0, 1.0) * dur)
    };

    view()
        .w_full()
        .h(px(14.0))
        .window_drag(false)
        .relative()
        .justify_center()
        .cursor(Cursor::Pointer)
        .label("PiP playback timeline")
        .on_layout(move |bounds: &Bounds<Points>| {
            bar_width.replace(f64::from(bounds.size.width.0));
        })
        .claim_touches(TouchClaim::on_start().ask(|req: &ClaimRequest| req.claim()))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            let x = f64::from(e.location.x.0);
            drag_origin_x.replace(x);
            if let Some(target) = secs_at_x(x) {
                store.seek_to(target);
            }
        })
        .on_responder_move(move |e: &ResponderEvent| {
            let x = drag_origin_x.get() + f64::from(e.gesture.delta.x.0);
            if let Some(target) = secs_at_x(x) {
                store.seek_to_scrub(target);
            }
        })
        .on_responder_release(move |_: &ResponderEvent| {
            store.commit_seek_history();
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            store.commit_seek_history();
        })
        .child(
            view()
                .w_full()
                .h(px(4.0))
                .rounded_full()
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    theme()
                        .color("progress-track")
                        .unwrap_or_else(|| theme().muted)
                })
                .child(view().h_full().style_with(move |s| {
                    let pos = store.playback_pos_secs.get();
                    let dur = store.playback_duration_secs.get().unwrap_or(1.0).max(1.0);
                    let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                    s.w(relative(pct)).bg(move || {
                        theme()
                            .color("progress-watched")
                            .unwrap_or_else(|| theme().primary)
                    })
                })),
        )
        .child(
            view()
                .absolute()
                .top(relative(0.5))
                .translate_x(relative(-0.5))
                .translate_y(relative(-0.5))
                .w(px(10.0))
                .h(px(10.0))
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .bg(move || theme().primary)
                .style_with(move |s| {
                    let pos = store.playback_pos_secs.get();
                    let dur = store.playback_duration_secs.get().unwrap_or(1.0).max(1.0);
                    let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                    s.left(relative(pct))
                }),
        )
}
